//! Discovery of installed local and Workshop mods.

use crate::game::{GameEdition, ModSource, WORKSHOP_EDITION};
use crate::model::{Mod, Settings};
use crate::util::{self, ModKey, full_path};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScanResult {
    pub mods: Vec<Mod>,
    pub warnings: Vec<String>,
}

pub fn scan(settings: &Settings) -> ScanResult {
    let mut mods = Vec::new();
    let mut warnings = Vec::new();
    let mut roots: Vec<(String, ModSource, GameEdition)> = Vec::new();
    if !settings.game_root.trim().is_empty() {
        let root = Path::new(&settings.game_root);
        for edition in GameEdition::ALL {
            roots.push((
                edition.mods_folder(root).to_string_lossy().into(),
                ModSource::Local,
                edition,
            ));
        }
    }
    for workshop in &settings.workshop_roots {
        roots.push((workshop.clone(), ModSource::Workshop, WORKSHOP_EDITION));
    }
    let mut seen = HashSet::new();
    for (root, source, game) in roots {
        if !Path::new(&root).is_dir() {
            if source == ModSource::Workshop {
                warnings.push(format!("Folder unavailable: {root}"));
            }
            continue;
        }
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) => {
                warnings.push(format!("Could not scan {root}: {e}"));
                continue;
            }
        };
        let mut folders: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false) || e.path().is_dir())
            .map(|e| e.path())
            .collect();
        folders.sort();
        for folder in folders {
            let path = full_path(&folder.to_string_lossy());
            if !seen.insert(ModKey::new(&path)) {
                continue;
            }
            let id = folder
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let workshop = source == ModSource::Workshop;
            if workshop && !util::is_digits(&id) {
                continue;
            }
            if !Path::new(&path).join("Data").is_dir() {
                warnings.push(format!(
                    "Skipped {id}: no Data folder (unpacked mods must have Data directly inside their folder)."
                ));
                continue;
            }
            let fallback = if workshop {
                format!("Workshop {id}")
            } else {
                id.clone()
            };
            let mut m = Mod {
                name: fallback.clone(),
                path: path.clone(),
                source: source.code().into(),
                game: game.code().into(),
                workshop_id: if workshop { id.clone() } else { String::new() },
                ..Mod::default()
            };
            let metadata = Path::new(&path).join("modinfo.json");
            if metadata.is_file() {
                match read_metadata(&metadata) {
                    Ok(json) => {
                        if let Some(name) = read_string(&json, "name") {
                            m.name = name;
                        }
                        m.version = read_string(&json, "version").unwrap_or_default();
                        m.summary = read_string(&json, "summary").unwrap_or_default();
                        if let Some(data) = json.get("steamdata").filter(|d| d.is_object())
                            && m.name == fallback
                            && workshop
                            && let Some(title) = read_string(data, "title")
                        {
                            m.name = title;
                        }
                    }
                    Err(e) => warnings.push(format!("Could not read metadata for {id}: {e}")),
                }
            }
            mods.push(m);
        }
    }
    mods.sort_by(|a, b| util::cmp_ignore_case(&a.name, &b.name));
    ScanResult { mods, warnings }
}

fn read_metadata(path: &Path) -> Result<serde_json::Value, String> {
    let text = util::read_text(path).map_err(|e| e.to_string())?;
    let value: serde_json::Value =
        serde_json::from_str(&util::lenient_json(&text)).map_err(|e| e.to_string())?;
    if !value.is_object() {
        return Err("The metadata root must be a JSON object.".into());
    }
    Ok(value)
}

/// A non-blank string property, without surrounding whitespace.
fn read_string(json: &serde_json::Value, name: &str) -> Option<String> {
    json.get(name)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// How completely a mod folder could be measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailsStatus {
    /// Every file was measured.
    Complete,
    /// Some entries could not be read; the size is a lower bound.
    Partial,
    /// The folder itself could not be read.
    Unavailable,
    /// The scan was superseded or the application is closing.
    Cancelled,
}

/// Total installed bytes and newest modification time, skipping links/junctions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FileDetails {
    pub size_bytes: Option<i64>,
    pub updated_utc: Option<DateTime<Utc>>,
    pub status: DetailsStatus,
}

pub fn read_file_details(path: &str, cancel: &AtomicBool) -> FileDetails {
    struct Walk<'a> {
        size: i64,
        updated: Option<DateTime<Utc>>,
        skipped: bool,
        cancel: &'a AtomicBool,
    }
    struct Cancelled;
    impl Walk<'_> {
        fn file(&mut self, metadata: &std::fs::Metadata) {
            match self.size.checked_add(metadata.len() as i64) {
                Some(size) => self.size = size,
                None => self.skipped = true,
            }
            match metadata.modified() {
                Ok(modified) => {
                    let modified: DateTime<Utc> = modified.into();
                    if self.updated.is_none_or(|u| modified > u) {
                        self.updated = Some(modified);
                    }
                }
                Err(_) => self.skipped = true,
            }
        }
        /// Unreadable entries below the root are skipped and make the result partial.
        fn dir(&mut self, dir: &Path) -> Result<(), Cancelled> {
            let Ok(entries) = std::fs::read_dir(dir) else {
                self.skipped = true;
                return Ok(());
            };
            for entry in entries {
                if self.cancel.load(Ordering::Relaxed) {
                    return Err(Cancelled);
                }
                let Ok(entry) = entry else {
                    self.skipped = true;
                    continue;
                };
                // On Windows this comes from the directory listing itself (no
                // per-file open) and, like `symlink_metadata`, does not follow links.
                let Ok(metadata) = entry.metadata() else {
                    self.skipped = true;
                    continue;
                };
                if crate::platform::is_reparse_point(&metadata) {
                    continue;
                }
                if metadata.is_dir() {
                    self.dir(&entry.path())?;
                } else {
                    self.file(&metadata);
                }
            }
            Ok(())
        }
    }
    let unavailable = |status| FileDetails {
        size_bytes: None,
        updated_utc: None,
        status,
    };
    if cancel.load(Ordering::Relaxed) {
        return unavailable(DetailsStatus::Cancelled);
    }
    let root = Path::new(path);
    if std::fs::read_dir(root).is_err() {
        return unavailable(DetailsStatus::Unavailable);
    }
    let mut walk = Walk {
        size: 0,
        updated: None,
        skipped: false,
        cancel,
    };
    if walk.dir(root).is_err() {
        return unavailable(DetailsStatus::Cancelled);
    }
    let updated = walk.updated.or_else(|| {
        std::fs::metadata(root)
            .and_then(|m| m.modified())
            .ok()
            .map(DateTime::<Utc>::from)
    });
    FileDetails {
        size_bytes: Some(walk.size),
        updated_utc: updated,
        status: if walk.skipped {
            DetailsStatus::Partial
        } else {
            DetailsStatus::Complete
        },
    }
}

/// Measure each path in turn, checking `cancel` between mods.
pub fn read_all_file_details(
    paths: Vec<String>,
    cancel: &AtomicBool,
) -> Vec<(String, FileDetails)> {
    let mut results = Vec::with_capacity(paths.len());
    for path in paths {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let details = read_file_details(&path, cancel);
        results.push((path, details));
    }
    results
}

pub fn size_text(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes else {
        return "Unavailable".into();
    };
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let mut text = format!("{value:.2}");
    while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
        text.pop();
    }
    format!("{text} {}", units[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_text(Some(2048)), "2 KiB");
        assert_eq!(size_text(Some(0)), "0 B");
        assert_eq!(size_text(Some(1536)), "1.5 KiB");
        assert_eq!(size_text(Some(1_234_567)), "1.18 MiB");
        assert_eq!(size_text(None), "Unavailable");
    }

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        let dir = std::env::temp_dir().join(format!("emm-lib-{}", util::new_id()));
        std::fs::create_dir_all(dir.join("Data")).unwrap();
        Scratch(dir)
    }

    #[test]
    fn file_details_report_completeness() {
        let dir = scratch();
        std::fs::write(dir.0.join("Data").join("a.txt"), "12345").unwrap();
        let path = dir.0.to_string_lossy().to_string();
        let done = read_file_details(&path, &AtomicBool::new(false));
        assert_eq!(
            (done.size_bytes, done.status),
            (Some(5), DetailsStatus::Complete)
        );
        let cancelled = read_file_details(&path, &AtomicBool::new(true));
        assert_eq!(cancelled.status, DetailsStatus::Cancelled);
        assert_eq!(cancelled.size_bytes, None);
        let missing = read_file_details(&format!("{path}-missing"), &AtomicBool::new(false));
        assert_eq!(missing.status, DetailsStatus::Unavailable);
        // Cancellation between mods stops the batch.
        assert!(read_all_file_details(vec![path.clone()], &AtomicBool::new(true)).is_empty());
        assert_eq!(
            read_all_file_details(vec![path], &AtomicBool::new(false)).len(),
            1
        );
    }

    #[test]
    fn metadata_strings_are_trimmed() {
        let dir = scratch();
        let workshop = dir.0.join("ws");
        let item = workshop.join("42");
        std::fs::create_dir_all(item.join("Data")).unwrap();
        std::fs::write(
            item.join("modinfo.json"),
            "{ \"name\": \"  Spaced  \", \"version\": \" \", \"summary\": \" s \", }",
        )
        .unwrap();
        let settings = Settings {
            workshop_roots: vec![workshop.to_string_lossy().into()],
            ..Settings::default()
        };
        let found = scan(&settings);
        let m = &found.mods[0];
        assert_eq!(
            (m.name.as_str(), m.version.as_str(), m.summary.as_str()),
            ("Spaced", "", "s")
        );
    }
}
