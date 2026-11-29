//! Where the portable data and reports live, and how JSON files are saved.
//!
//! Every save goes through [`write_json`]: the new text is written and flushed to a
//! unique temporary file next to the target, the previous file is copied to a
//! separately prepared backup that then replaces `<name>.bak`, and only then is the
//! temporary file renamed over the target. A failure at any step leaves the
//! previous primary in place and removes the temporary files. Saves of the same
//! file are serialised across threads and processes by a lock file opened without
//! sharing; a whole-file save from a stale writer still replaces the file (last
//! writer wins), so callers that must keep another writer's changes use
//! [`update_json`], which holds the lock across the read, merge and write.
//! Bounded retries apply only to transient Windows sharing and lock failures.

use crate::util;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The folder holding `data` and the reports. It is chosen once at startup (the
/// executable's folder, or the `EMPIRE_MOD_MANAGER_HOME` override) and passed to
/// every load and save, so tests and the self-test can point it anywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Storage {
    home: PathBuf,
}

impl Storage {
    /// The location this process was started with.
    pub fn from_environment() -> Self {
        Self::at(util::base_dir())
    }

    pub fn at(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.home.join("data")
    }

    fn data(&self, name: &str) -> PathBuf {
        self.data_dir().join(name)
    }

    /// A report or log written next to the executable (or the override).
    pub fn report(&self, name: &str) -> PathBuf {
        self.home.join(name)
    }

    pub fn presets(&self) -> PathBuf {
        self.data("presets.json")
    }
    pub fn listings(&self) -> PathBuf {
        self.data("listings.json")
    }
    pub fn organization(&self) -> PathBuf {
        self.data("organization.json")
    }
    pub fn workshop_cache(&self) -> PathBuf {
        self.data("workshop-names.json")
    }
    pub fn columns(&self) -> PathBuf {
        self.data("columns.json")
    }
    pub fn window(&self) -> PathBuf {
        self.data("window.json")
    }
    pub fn updates(&self) -> PathBuf {
        self.data("updates.json")
    }
}

/// Sharing and lock failures Windows reports while another process (often a
/// virus scanner, the indexer, or another copy of this program) has a file open.
/// Repeating the same operation shortly afterwards is safe.
pub fn transient(error: &io::Error) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    };
    error.raw_os_error().is_some_and(|code| {
        [
            ERROR_ACCESS_DENIED,
            ERROR_SHARING_VIOLATION,
            ERROR_LOCK_VIOLATION,
        ]
        .contains(&(code as u32))
    })
}

/// File operations a save performs that can fail for reasons outside the
/// program; tests substitute faults here.
trait Disk {
    fn copy(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn pause(&self);
}

struct RealDisk;

impl Disk for RealDisk {
    fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::copy(from, to)?;
        File::options().write(true).open(to)?.sync_all()
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn pause(&self) {
        std::thread::sleep(RETRY_PAUSE);
    }
}

const RETRY_PAUSE: Duration = Duration::from_millis(50);
/// Attempts for one copy or rename (about a second in total).
const RENAME_ATTEMPTS: u32 = 20;
/// Attempts to take a file's lock (about ten seconds in total).
const LOCK_ATTEMPTS: u32 = 200;

fn retry<T>(
    disk: &dyn Disk,
    attempts: u32,
    mut op: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut attempt = 1;
    loop {
        match op() {
            Err(e) if attempt < attempts && transient(&e) => {
                attempt += 1;
                disk.pause();
            }
            result => return result,
        }
    }
}

/// `<dir>/.<name>.<pid>-<n>.<suffix>`: unique per process and save.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".{name}.{}-{n}.{suffix}", std::process::id()))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut text = path.as_os_str().to_owned();
    text.push(suffix);
    PathBuf::from(text)
}

/// A temporary file removed when dropped, unless it was published.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Exclusive ownership of `<file>.lock`, deleted when released. The handle is
/// opened without sharing, so other threads and processes wait for it.
pub struct FileLock {
    _file: File,
}

impl FileLock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        Self::acquire_with(path, &RealDisk, LOCK_ATTEMPTS)
    }

    fn acquire_with(path: &Path, disk: &dyn Disk, attempts: u32) -> io::Result<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};
        let lock = with_suffix(path, ".lock");
        // A lock being deleted by its previous owner reports access denied, which
        // is retried like a sharing violation.
        let file = retry(disk, attempts, || {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&lock)
        })
        .map_err(|e| {
            if transient(&e) {
                io::Error::new(
                    e.kind(),
                    format!("{} is being saved by another process: {e}", path.display()),
                )
            } else {
                e
            }
        })?;
        Ok(Self { _file: file })
    }
}

/// Save `value` as indented JSON (see the module documentation for the steps).
pub fn write_json<T: Serialize + ?Sized>(value: &T, path: &Path) -> io::Result<()> {
    write_json_with(value, path, &RealDisk)
}

fn write_json_with<T: Serialize + ?Sized>(
    value: &T,
    path: &Path,
    disk: &dyn Disk,
) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let _lock = FileLock::acquire_with(path, disk, LOCK_ATTEMPTS)?;
    publish(text.as_bytes(), path, disk)
}

/// Read, merge and save `path` while holding its lock, so changes another
/// process saved meanwhile are seen by `merge` instead of being overwritten.
/// `merge` receives the current text (`None` when the file is missing or
/// unreadable) and returns the value to save.
pub fn update_json<T: Serialize>(
    path: &Path,
    merge: impl FnOnce(Option<String>) -> T,
) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let _lock = FileLock::acquire(path)?;
    let current = util::read_text(path).ok();
    let text = serde_json::to_string_pretty(&merge(current)).map_err(io::Error::other)?;
    publish(text.as_bytes(), path, &RealDisk)
}

/// Write `bytes` to `path`; the caller holds the file's lock.
fn publish(bytes: &[u8], path: &Path, disk: &dyn Disk) -> io::Result<()> {
    let temporary = Scratch(sibling(path, "tmp"));
    {
        let mut file = File::create(&temporary.0)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if path.exists() {
        let staged = Scratch(sibling(path, "bak.tmp"));
        retry(disk, RENAME_ATTEMPTS, || disk.copy(path, &staged.0))?;
        let backup = with_suffix(path, ".bak");
        retry(disk, RENAME_ATTEMPTS, || disk.rename(&staged.0, &backup))?;
    }
    retry(disk, RENAME_ATTEMPTS, || disk.rename(&temporary.0, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "emm-storage-{name}-{}-{}",
            std::process::id(),
            util::new_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn read(path: &Path) -> serde_json::Value {
        serde_json::from_str(&util::read_text(path).unwrap()).unwrap()
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Step {
        Backup,
        Publish,
    }

    /// Real file operations with faults injected at one step.
    struct FaultyDisk {
        step: Step,
        /// Transient lock failures before the step succeeds; `u32::MAX` never clears.
        locked: u32,
        broken: bool,
        failures: Cell<u32>,
        pauses: Cell<u32>,
        log: RefCell<Vec<String>>,
    }

    impl FaultyDisk {
        fn new(step: Step) -> Self {
            Self {
                step,
                locked: 0,
                broken: false,
                failures: Cell::new(0),
                pauses: Cell::new(0),
                log: RefCell::default(),
            }
        }

        fn fault(&self, step: Step) -> io::Result<()> {
            if step != self.step {
                return Ok(());
            }
            if self.broken {
                return Err(io::Error::other("disk full"));
            }
            if self.failures.get() < self.locked {
                self.failures.set(self.failures.get() + 1);
                return Err(io::Error::from_raw_os_error(32)); // sharing violation
            }
            Ok(())
        }
    }

    impl Disk for FaultyDisk {
        fn copy(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.log.borrow_mut().push("copy".into());
            self.fault(Step::Backup)?;
            RealDisk.copy(from, to)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            let step = if to.to_string_lossy().ends_with(".bak") {
                Step::Backup
            } else {
                Step::Publish
            };
            self.log.borrow_mut().push("rename".into());
            self.fault(step)?;
            RealDisk.rename(from, to)
        }
        fn pause(&self) {
            self.pauses.set(self.pauses.get() + 1);
        }
    }

    #[test]
    fn first_save_creates_no_backup_and_leaves_nothing_behind() {
        let dir = temp("first");
        let path = dir.join("data").join("presets.json");
        write_json(&serde_json::json!({ "A": 1 }), &path).unwrap();
        assert_eq!(read(&path)["A"], 1);
        assert_eq!(names(&dir.join("data")), ["presets.json"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn existing_backup_is_replaced_by_the_previous_primary() {
        let dir = temp("backup");
        let path = dir.join("listings.json");
        fs::write(dir.join("listings.json.bak"), "stale").unwrap();
        write_json(&1, &path).unwrap();
        write_json(&2, &path).unwrap();
        write_json(&3, &path).unwrap();
        assert_eq!(read(&path), 3);
        assert_eq!(read(&dir.join("listings.json.bak")), 2);
        assert_eq!(names(&dir), ["listings.json", "listings.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn backup_failure_keeps_the_primary_and_cleans_up() {
        let dir = temp("backup-fail");
        let path = dir.join("organization.json");
        write_json(&1, &path).unwrap();
        write_json(&2, &path).unwrap();
        let disk = FaultyDisk {
            broken: true,
            ..FaultyDisk::new(Step::Backup)
        };
        let error = write_json_with(&3, &path, &disk).unwrap_err();
        assert!(error.to_string().contains("disk full"));
        assert_eq!(read(&path), 2, "the primary is untouched");
        assert_eq!(read(&dir.join("organization.json.bak")), 1);
        assert_eq!(names(&dir), ["organization.json", "organization.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn publish_failure_keeps_the_primary_and_cleans_up() {
        let dir = temp("publish-fail");
        let path = dir.join("columns.json");
        write_json(&1, &path).unwrap();
        let disk = FaultyDisk {
            broken: true,
            ..FaultyDisk::new(Step::Publish)
        };
        assert!(write_json_with(&2, &path, &disk).is_err());
        assert_eq!(read(&path), 1, "the primary is untouched");
        assert_eq!(
            read(&dir.join("columns.json.bak")),
            1,
            "the backup is complete"
        );
        assert_eq!(names(&dir), ["columns.json", "columns.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn transient_locks_are_retried_for_a_bounded_time() {
        let dir = temp("retry");
        let path = dir.join("window.json");
        write_json(&1, &path).unwrap();
        for step in [Step::Backup, Step::Publish] {
            let disk = FaultyDisk {
                locked: 3,
                ..FaultyDisk::new(step)
            };
            let value = if step == Step::Backup { 2 } else { 3 };
            write_json_with(&value, &path, &disk).unwrap();
            assert_eq!(disk.pauses.get(), 3);
            assert_eq!(read(&path), value);
        }
        let stuck = FaultyDisk {
            locked: u32::MAX,
            ..FaultyDisk::new(Step::Publish)
        };
        let error = write_json_with(&4, &path, &stuck).unwrap_err();
        assert!(transient(&error));
        assert_eq!(stuck.pauses.get(), RENAME_ATTEMPTS - 1);
        assert_eq!(read(&path), 3);
        assert_eq!(names(&dir), ["window.json", "window.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_held_lock_makes_other_writers_wait_and_then_proceed() {
        let dir = temp("lock");
        let path = dir.join("updates.json");
        let held = FileLock::acquire(&path).unwrap();
        let disk = FaultyDisk::new(Step::Publish);
        let error = FileLock::acquire_with(&path, &disk, 3).err().unwrap();
        assert!(error.to_string().contains("another process"), "{error}");
        assert_eq!(disk.pauses.get(), 2);
        drop(held);
        write_json(&1, &path).unwrap();
        assert_eq!(names(&dir), ["updates.json"], "the lock file is removed");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_writers_never_tear_the_file() {
        let dir = temp("writers");
        let path = dir.join("presets.json");
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for n in 0..10 {
                        write_json(
                            &serde_json::json!({ "Writer": i, "N": n, "Pad": "x".repeat(4000) }),
                            &path,
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let last = read(&path);
        assert_eq!(last["N"], 9, "every save is complete");
        assert!(read(&dir.join("presets.json.bak"))["Pad"].is_string());
        assert_eq!(names(&dir), ["presets.json", "presets.json.bak"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn read_modify_write_keeps_every_writers_change() {
        let dir = temp("merge");
        let path = dir.join("workshop-names.json");
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for n in 0..5 {
                        update_json(&path, |current| {
                            let mut map: std::collections::BTreeMap<String, u32> = current
                                .and_then(|t| serde_json::from_str(&t).ok())
                                .unwrap_or_default();
                            map.insert(format!("{i}-{n}"), n);
                            map
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(read(&path).as_object().unwrap().len(), 40);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_files_with_a_bom_and_leftovers_are_read() {
        let dir = temp("legacy");
        let path = dir.join("presets.json");
        fs::write(&path, "\u{feff}{\"A\":1}").unwrap();
        // Left by the previous writer, which used one shared temporary name.
        fs::write(dir.join("presets.json.tmp"), "partial").unwrap();
        assert_eq!(read(&path)["A"], 1);
        write_json(&serde_json::json!({ "A": 2 }), &path).unwrap();
        assert_eq!(read(&dir.join("presets.json.bak"))["A"], 1);
        assert_eq!(read(&path)["A"], 2);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Legacy files written by the .NET release open, save through the
    /// application's own save paths, and reopen with the same meaning and order.
    #[test]
    fn every_data_file_round_trips_from_legacy_text() {
        use crate::model::{self, ListingOverrides, Settings};
        use crate::organization::Organization;
        use crate::prefs::{ColumnVisibility, UpdatePreferences, WindowPreferences};
        let dir = temp("round-trip");
        let storage = Storage::at(&dir);
        fs::create_dir_all(storage.data_dir()).unwrap();
        let bom = |path: PathBuf, text: &str| fs::write(path, format!("\u{feff}{text}")).unwrap();

        bom(
            storage.presets(),
            r#"{ "Settings": { "GameRoot": "C:\\Game", "WorkshopRoots": ["D:\\ws"] },
  "Presets": [ { "Name": "Fleet", "Game": "EaW", "Mods": [
      { "Name": "B", "Path": "C:\\Mods\\B", "Game": "EaW" },
      { "Name": "Gone", "Path": "C:\\Missing\\Gone", "Game": "EaW" },
      { "Name": "A", "Path": "C:\\Mods\\A", "Game": "EaW" } ] } ],
  "SelectedPreset": 0 }"#,
        );
        let state = model::load_state(&storage.presets()).unwrap();
        model::save_state(&state, &storage.presets()).unwrap();
        let again = model::parse_state(&util::read_text(&storage.presets()).unwrap(), || {
            panic!("saved settings are kept")
        })
        .unwrap();
        assert_eq!(again, state);
        let order: Vec<_> = again.presets[0]
            .mods
            .iter()
            .map(|m| m.path.as_str())
            .collect();
        assert_eq!(order, [r"C:\Mods\B", r"C:\Missing\Gone", r"C:\Mods\A"]);
        assert_eq!(again.presets[0].game, "EaW");
        assert_eq!(again.settings.workshop_roots, [r"D:\ws"]);
        assert_ne!(again.settings, Settings::default());

        bom(
            storage.listings(),
            r#"{ "C:\\Mods\\A": { "Name": "Alpha", "Version": "1.2", "ModType": "Total" } }"#,
        );
        let mut listings = ListingOverrides::load(storage.listings()).unwrap();
        listings
            .set(
                r"C:\Mods\B",
                Some(model::ListingDetails {
                    name: "Beta".into(),
                    ..Default::default()
                }),
            )
            .unwrap();
        let listings = ListingOverrides::load(storage.listings()).unwrap();
        assert_eq!(listings.get(r"c:/mods/a").unwrap().version, "1.2");
        assert_eq!(listings.get(r"C:\Mods\B").unwrap().name, "Beta");
        let saved = util::read_text(&storage.listings()).unwrap();
        assert!(
            saved.contains(r#""C:\\Mods\\A""#),
            "original path spelling is kept: {saved}"
        );

        bom(
            storage.organization(),
            r#"[ { "Id": "uncategorized", "Name": "Uncategorized", "Paths": [] },
  { "Id": "fav", "Name": "Favorites", "Paths": ["C:\\Mods\\B", "C:\\Missing\\Gone", "C:\\Mods\\A"] } ]"#,
        );
        let mut org = Organization::load(storage.organization()).unwrap();
        org.create("Later").unwrap();
        let org = Organization::load(storage.organization()).unwrap();
        let names: Vec<_> = org.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["Later", "Uncategorized", "Favorites"],
            "new ones go first"
        );
        assert_eq!(
            org.categories[2].paths,
            [r"C:\Mods\B", r"C:\Missing\Gone", r"C:\Mods\A"]
        );

        bom(
            storage.columns(),
            r#"{ "Hidden": ["Size"], "Order": ["Version", "Mod"] }"#,
        );
        let columns = ColumnVisibility::load(&storage.columns());
        assert!(columns.hidden.contains("Size"));
        write_json(&columns, &storage.columns()).unwrap();
        assert_eq!(ColumnVisibility::load(&storage.columns()), columns);

        bom(
            storage.window(),
            r#"{ "X": 10, "Y": 20, "Width": 800, "Height": 600, "Dpi": 144, "Maximized": true }"#,
        );
        let window = WindowPreferences::load(&storage.window()).unwrap();
        assert_eq!(
            (window.width, window.dpi, window.client_width),
            (800, 144, None)
        );
        write_json(&window, &storage.window()).unwrap();
        assert_eq!(WindowPreferences::load(&storage.window()), Some(window));

        bom(storage.updates(), r#"{ "CheckOnLaunch": false }"#);
        let updates = UpdatePreferences::load(&storage.updates());
        assert!(!updates.check_on_launch);
        updates.save(&storage.updates()).unwrap();
        assert_eq!(UpdatePreferences::load(&storage.updates()), updates);

        bom(
            storage.workshop_cache(),
            r#"{ "123": { "Title": "Fleet", "CheckedAt": "2026-01-01T00:00:00Z" } }"#,
        );
        let names = crate::workshop::WorkshopNames::load(storage.workshop_cache());
        let mut mods = vec![crate::model::Mod {
            workshop_id: "123".into(),
            source: crate::model::WORKSHOP.into(),
            ..Default::default()
        }];
        names.apply(&mut mods);
        assert_eq!(mods[0].name, "Fleet");

        for leftover in fs::read_dir(storage.data_dir()).unwrap() {
            let name = leftover.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.starts_with('.') && !name.ends_with(".lock"), "{name}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locations_follow_the_chosen_home() {
        let storage = Storage::at(r"D:\Portable");
        assert_eq!(
            storage.presets(),
            Path::new(r"D:\Portable\data\presets.json")
        );
        assert_eq!(
            storage.workshop_cache(),
            Path::new(r"D:\Portable\data\workshop-names.json")
        );
        assert_eq!(
            storage.report("scan-report.json"),
            Path::new(r"D:\Portable\scan-report.json")
        );
        let names: Vec<PathBuf> = [
            storage.presets(),
            storage.listings(),
            storage.organization(),
            storage.workshop_cache(),
            storage.columns(),
            storage.window(),
            storage.updates(),
        ]
        .into();
        let files: Vec<_> = names
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            files,
            [
                "presets.json",
                "listings.json",
                "organization.json",
                "workshop-names.json",
                "columns.json",
                "window.json",
                "updates.json"
            ]
        );
    }
}
