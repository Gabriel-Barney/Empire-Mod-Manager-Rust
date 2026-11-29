//! The mod catalog: discovered mods with their effective metadata.
//!
//! A catalog entry keeps the scanned record and resolves what the user sees from,
//! in order: the mod's own `modinfo.json` (or the folder name / Workshop ID label /
//! embedded Steam title), cached Workshop title and dates for Workshop entries,
//! then the user's custom listing override for the fields it controls. Installed
//! size and date from background file scans are kept across label edits.

use crate::library::{DetailsStatus, FileDetails, ScanResult};
use crate::model::{ListingDetails, ListingOverrides, Mod};
use crate::util::{self, ModKey};
use crate::workshop::{WorkshopName, WorkshopNames};
use std::collections::HashMap;

pub struct Catalog {
    /// Discovery records, exactly as scanned.
    scanned: Vec<Mod>,
    warnings: Vec<String>,
    /// Workshop metadata for the scanned Workshop IDs, as last accepted.
    workshop: HashMap<String, WorkshopName>,
    /// Background file details by path identity.
    details: HashMap<ModKey, FileDetails>,
    listings: ListingOverrides,
    /// Resolved entries, sorted by display name.
    entries: Vec<Mod>,
    /// Lower-case search text for each entry, in entry order.
    search: Vec<String>,
    /// Whether each catalog or preset path was installed when last checked.
    available: HashMap<ModKey, bool>,
    /// Identifies the scan that background results belong to.
    generation: u64,
    /// Changes whenever any entry changes.
    revision: u64,
    /// Number of discovery results accepted.
    discoveries: u64,
}

impl Catalog {
    pub fn new(listings: ListingOverrides) -> Self {
        Self {
            scanned: Vec::new(),
            warnings: Vec::new(),
            workshop: HashMap::new(),
            details: HashMap::new(),
            listings,
            entries: Vec::new(),
            search: Vec::new(),
            available: HashMap::new(),
            generation: 0,
            revision: 0,
            discoveries: 0,
        }
    }

    /// Replace the catalog with a new discovery result. Returns the generation that
    /// background results for this scan must carry.
    pub fn replace(&mut self, scan: ScanResult, workshop: &WorkshopNames) -> u64 {
        self.generation += 1;
        self.discoveries += 1;
        self.scanned = scan.mods;
        self.warnings = scan.warnings;
        self.details.clear();
        self.workshop = self.snapshot(workshop);
        self.resolve_all();
        self.generation
    }

    pub fn entries(&self) -> &[Mod] {
        &self.entries
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Record a warning raised after discovery (such as a failed Workshop lookup).
    pub fn push_warning(&mut self, warning: String) {
        self.warnings.push(warning);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Searchable text of the entry at `index`.
    pub fn search_text(&self, index: usize) -> &str {
        &self.search[index]
    }

    /// Check on disk whether catalog entries and `others` (preset entries) are
    /// installed. Painting reads this snapshot instead of the file system.
    pub fn check_availability<'a>(&mut self, others: impl IntoIterator<Item = &'a Mod>) {
        let mut available: HashMap<ModKey, bool> = others
            .into_iter()
            .map(|m| (ModKey::new(&m.path), m.installed()))
            .collect();
        for m in &self.entries {
            available.insert(ModKey::new(&m.path), m.installed());
        }
        self.available = available;
        self.revision += 1;
    }

    /// Availability from the last check; `None` for a path that was not checked.
    pub fn is_available(&self, path: &str) -> Option<bool> {
        self.available.get(&ModKey::new(path)).copied()
    }

    #[cfg(test)]
    pub fn discoveries(&self) -> u64 {
        self.discoveries
    }

    /// Entry for a mod path, matched by path identity.
    pub fn get(&self, path: &str) -> Option<&Mod> {
        let key = ModKey::new(path);
        self.entries.iter().find(|m| ModKey::new(&m.path) == key)
    }

    pub fn override_for(&self, path: &str) -> Option<&ListingDetails> {
        self.listings.get(path)
    }

    /// Accept file details from the scan `generation`; stale or cancelled results
    /// are ignored. Returns whether anything changed.
    pub fn accept_file_details(
        &mut self,
        generation: u64,
        results: Vec<(String, FileDetails)>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let mut changed = false;
        for (path, details) in results {
            if details.status == DetailsStatus::Cancelled {
                continue;
            }
            let key = ModKey::new(&path);
            self.details.insert(key.clone(), details);
            if let Some(i) = self
                .scanned
                .iter()
                .position(|m| ModKey::new(&m.path) == key)
            {
                let resolved = self.resolve(&self.scanned[i]);
                if let Some(entry) = self
                    .entries
                    .iter_mut()
                    .find(|m| ModKey::new(&m.path) == key)
                {
                    *entry = resolved;
                    changed = true;
                }
            }
        }
        if changed {
            self.revision += 1;
        }
        changed
    }

    /// Accept refreshed Workshop metadata for the scan `generation`.
    pub fn accept_workshop(&mut self, generation: u64, workshop: &WorkshopNames) -> bool {
        if generation != self.generation {
            return false;
        }
        let snapshot = self.snapshot(workshop);
        if snapshot == self.workshop {
            return false;
        }
        self.workshop = snapshot;
        self.resolve_all();
        true
    }

    /// Persist an override (or remove it with `None`), then publish the new label.
    /// Never scans or touches mod files; a failed save changes nothing.
    pub fn set_override(
        &mut self,
        path: &str,
        details: Option<ListingDetails>,
    ) -> Result<(), String> {
        self.listings.set(path, details)?;
        let key = ModKey::new(path);
        if let Some(scanned) = self.scanned.iter().find(|m| ModKey::new(&m.path) == key) {
            let resolved = self.resolve(scanned);
            if let Some(entry) = self
                .entries
                .iter_mut()
                .find(|m| ModKey::new(&m.path) == key)
            {
                *entry = resolved;
            }
            self.sort();
        }
        self.revision += 1;
        Ok(())
    }

    fn snapshot(&self, workshop: &WorkshopNames) -> HashMap<String, WorkshopName> {
        self.scanned
            .iter()
            .filter(|m| m.is_workshop())
            .filter_map(|m| {
                workshop
                    .lookup(&m.workshop_id)
                    .map(|n| (m.workshop_id.clone(), n))
            })
            .collect()
    }

    fn resolve(&self, scanned: &Mod) -> Mod {
        let mut m = scanned.clone();
        if m.is_workshop()
            && let Some(entry) = self.workshop.get(&m.workshop_id)
        {
            m.name = entry.title.clone();
            m.workshop_updated_utc = entry.released_at;
            m.workshop_details_loaded = entry.release_checked;
        }
        if let Some(custom) = self.listings.get(&m.path) {
            m.name = custom.name.clone();
            m.version = custom.version.clone();
            m.mod_type = custom.mod_type.clone();
        }
        if let Some(details) = self.details.get(&ModKey::new(&m.path)) {
            m.size_bytes = details.size_bytes;
            m.last_updated_utc = details.updated_utc;
            m.file_details_loaded = true;
            m.size_partial = details.status == DetailsStatus::Partial;
        }
        m
    }

    fn resolve_all(&mut self) {
        self.entries = self.scanned.iter().map(|m| self.resolve(m)).collect();
        self.sort();
        self.revision += 1;
    }

    fn sort(&mut self) {
        self.entries
            .sort_by(|a, b| util::cmp_ignore_case(&a.name, &b.name));
        self.search = self
            .entries
            .iter()
            .map(|m| {
                format!(
                    "{} {} {} {} {}",
                    m.name, m.version, m.workshop_id, m.path, m.mod_type
                )
                .to_lowercase()
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FOC, LOCAL, WORKSHOP};
    use std::path::PathBuf;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        let dir = std::env::temp_dir().join(format!("emm-cat-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn scan() -> ScanResult {
        ScanResult {
            mods: vec![
                Mod {
                    name: "Workshop 123".into(),
                    path: r"C:\ws\123".into(),
                    source: WORKSHOP.into(),
                    game: FOC.into(),
                    workshop_id: "123".into(),
                    ..Mod::default()
                },
                Mod {
                    name: "Local Mod".into(),
                    path: r"C:\Game\corruption\Mods\Local".into(),
                    source: LOCAL.into(),
                    game: FOC.into(),
                    version: "1.0".into(),
                    ..Mod::default()
                },
            ],
            warnings: Vec::new(),
        }
    }

    fn workshop(dir: &std::path::Path, title: Option<&str>) -> WorkshopNames {
        let file = dir.join("workshop-names.json");
        match title {
            Some(title) => std::fs::write(
                &file,
                format!(r#"{{"123":{{"Title":"{title}","CheckedAt":"2026-01-01T00:00:00Z","ReleasedAt":"2026-01-02T00:00:00Z","ReleaseChecked":true}}}}"#),
            )
            .unwrap(),
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
        WorkshopNames::load(file)
    }

    fn catalog(dir: &std::path::Path) -> Catalog {
        Catalog::new(ListingOverrides::load(dir.join("listings.json")).unwrap())
    }

    fn names(c: &Catalog) -> Vec<&str> {
        c.entries().iter().map(|m| m.name.as_str()).collect()
    }

    #[test]
    fn cold_and_warm_workshop_metadata() {
        let dir = scratch();
        let mut cold = catalog(&dir.0);
        let generation = cold.replace(scan(), &workshop(&dir.0, None));
        assert_eq!(names(&cold), ["Local Mod", "Workshop 123"]);
        // Refresh completes: the title arrives and the entry is re-sorted.
        assert!(cold.accept_workshop(generation, &workshop(&dir.0, Some("Alpha Fleet"))));
        assert_eq!(names(&cold), ["Alpha Fleet", "Local Mod"]);
        assert!(cold.entries()[0].workshop_updated_utc.is_some());
        // A warm cache applies at scan time.
        let mut warm = catalog(&dir.0);
        warm.replace(scan(), &workshop(&dir.0, Some("Alpha Fleet")));
        assert_eq!(names(&warm), ["Alpha Fleet", "Local Mod"]);
    }

    #[test]
    fn overrides_save_and_reset_without_scanning() {
        let dir = scratch();
        let mut c = catalog(&dir.0);
        let generation = c.replace(scan(), &workshop(&dir.0, None));
        c.accept_file_details(
            generation,
            vec![(
                r"C:\Game\corruption\Mods\Local".into(),
                FileDetails {
                    size_bytes: Some(42),
                    updated_utc: None,
                    status: DetailsStatus::Complete,
                },
            )],
        );
        let custom = ListingDetails {
            name: "Zulu custom".into(),
            version: String::new(),
            mod_type: "Submod".into(),
        };
        c.set_override(r"c:\game\CORRUPTION\mods\local", Some(custom))
            .unwrap();
        assert_eq!(c.discoveries(), 1, "no discovery scan");
        let local = c.get(r"C:\Game\corruption\Mods\Local").unwrap();
        assert_eq!(
            (local.name.as_str(), local.version.as_str()),
            ("Zulu custom", "")
        );
        assert_eq!(
            local.size_bytes,
            Some(42),
            "file details survive label edits"
        );
        assert_eq!(names(&c), ["Workshop 123", "Zulu custom"]);
        // Reload the override file from disk.
        let reloaded = catalog(&dir.0);
        assert!(
            reloaded
                .override_for(r"C:\Game\corruption\Mods\Local")
                .is_some()
        );
        c.set_override(r"C:\Game\corruption\Mods\Local", None)
            .unwrap();
        let local = c.get(r"C:\Game\corruption\Mods\Local").unwrap();
        assert_eq!(
            (local.name.as_str(), local.version.as_str()),
            ("Local Mod", "1.0")
        );
        assert_eq!(c.discoveries(), 1);
    }

    #[test]
    fn failed_override_save_keeps_the_label() {
        let dir = scratch();
        let listings = dir.0.join("listings.json");
        let mut c = Catalog::new(ListingOverrides::load(listings.clone()).unwrap());
        // A folder in place of the file makes every save fail.
        std::fs::create_dir_all(listings.join("blocker")).unwrap();
        c.replace(scan(), &workshop(&dir.0, None));
        let custom = ListingDetails {
            name: "Never shown".into(),
            ..ListingDetails::default()
        };
        assert!(c.set_override(r"C:\ws\123", Some(custom)).is_err());
        assert_eq!(c.get(r"C:\ws\123").unwrap().name, "Workshop 123");
    }

    #[test]
    fn workshop_updates_keep_an_active_custom_label() {
        let dir = scratch();
        let mut c = catalog(&dir.0);
        let generation = c.replace(scan(), &workshop(&dir.0, None));
        c.set_override(
            r"C:\ws\123",
            Some(ListingDetails {
                name: "Mine".into(),
                version: "v9".into(),
                mod_type: String::new(),
            }),
        )
        .unwrap();
        c.accept_workshop(generation, &workshop(&dir.0, Some("Steam title")));
        let entry = c.get(r"C:\ws\123").unwrap();
        assert_eq!(entry.name, "Mine");
        assert!(
            entry.workshop_updated_utc.is_some(),
            "dates still come from Steam"
        );
        c.set_override(r"C:\ws\123", None).unwrap();
        assert_eq!(c.get(r"C:\ws\123").unwrap().name, "Steam title");
    }

    #[test]
    fn stale_and_cancelled_results_are_ignored() {
        let dir = scratch();
        let mut c = catalog(&dir.0);
        let old = c.replace(scan(), &workshop(&dir.0, None));
        let current = c.replace(scan(), &workshop(&dir.0, None));
        let details = |status| {
            vec![(
                r"C:\ws\123".to_string(),
                FileDetails {
                    size_bytes: Some(1),
                    updated_utc: None,
                    status,
                },
            )]
        };
        assert!(!c.accept_file_details(old, details(DetailsStatus::Complete)));
        assert!(!c.accept_workshop(old, &workshop(&dir.0, Some("Late"))));
        assert!(!c.accept_file_details(current, details(DetailsStatus::Cancelled)));
        assert!(!c.get(r"C:\ws\123").unwrap().file_details_loaded);
        assert!(c.accept_file_details(current, details(DetailsStatus::Partial)));
        let entry = c.get(r"C:\ws\123").unwrap();
        assert!(entry.file_details_loaded && entry.size_partial);
    }
}
