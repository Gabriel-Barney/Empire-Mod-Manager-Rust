//! Mods, presets, folder settings and their portable JSON storage.
//!
//! The JSON layout (PascalCase property names) matches the original .NET
//! application so existing `data` folders keep working after the port.

use crate::util::{self, path_key};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

pub const FOC: &str = "FoC";
pub const EAW: &str = "EaW";
pub const LOCAL: &str = "Local";
pub const WORKSHOP: &str = "Workshop";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Mod {
    pub name: String,
    pub path: String,
    pub source: String,
    pub game: String,
    pub workshop_id: String,
    pub version: String,
    pub mod_type: String,
    pub size_bytes: Option<i64>,
    #[serde(deserialize_with = "lenient_date")]
    pub last_updated_utc: Option<DateTime<Utc>>,
    #[serde(deserialize_with = "lenient_date")]
    pub workshop_updated_utc: Option<DateTime<Utc>>,
    pub workshop_details_loaded: bool,
    pub file_details_loaded: bool,
    pub summary: String,
}

impl Default for Mod {
    fn default() -> Self {
        Self {
            name: String::new(),
            path: String::new(),
            source: LOCAL.into(),
            game: FOC.into(),
            workshop_id: String::new(),
            version: String::new(),
            mod_type: String::new(),
            size_bytes: None,
            last_updated_utc: None,
            workshop_updated_utc: None,
            workshop_details_loaded: false,
            file_details_loaded: false,
            summary: String::new(),
        }
    }
}

impl Mod {
    pub fn installed(&self) -> bool {
        !self.path.is_empty() && Path::new(&self.path).join("Data").is_dir()
    }
    pub fn is_workshop(&self) -> bool {
        self.source == WORKSHOP
    }
}

/// Accepts .NET `DateTime`/`DateTimeOffset` text (with or without an offset) and
/// treats unreadable values as unknown instead of rejecting the whole file.
fn lenient_date<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
    let value: Option<serde_json::Value> = Option::deserialize(d)?;
    Ok(value.and_then(|v| v.as_str().and_then(parse_date)))
}

pub fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return Some(date.with_timezone(&Utc));
    }
    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
        .ok()
        .map(|naive| naive.and_utc())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Preset {
    pub name: String,
    pub game: String,
    pub mods: Vec<Mod>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            name: "New preset".into(),
            game: FOC.into(),
            mods: Vec::new(),
        }
    }
}

impl Preset {
    /// Insert mods above the existing load order, skipping duplicates and keeping
    /// the order of the inserted group.
    pub fn add_mods_to_top(&mut self, mods: &[Mod]) -> usize {
        let mut known: HashSet<String> = self.mods.iter().map(|m| m.path.to_lowercase()).collect();
        let additions: Vec<Mod> = mods
            .iter()
            .filter(|m| known.insert(m.path.to_lowercase()))
            .cloned()
            .collect();
        let count = additions.len();
        self.mods.splice(0..0, additions);
        count
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub game_root: String,
    pub workshop_roots: Vec<String>,
}

impl Settings {
    /// Find the game and Workshop folders from Steam's registry entry,
    /// `libraryfolders.vdf` and conventional `SteamLibrary` folders.
    pub fn detect() -> Settings {
        let mut libraries: Vec<String> = Vec::new();
        let add = |libraries: &mut Vec<String>, path: String| {
            if !libraries.iter().any(|l| util::eq_ignore_case(l, &path)) {
                libraries.push(path);
            }
        };
        if let Some(steam) = crate::platform::steam_path() {
            add(&mut libraries, steam.clone());
            let vdf = Path::new(&steam)
                .join("steamapps")
                .join("libraryfolders.vdf");
            if let Ok(text) = std::fs::read_to_string(vdf) {
                for path in parse_library_folders(&text) {
                    add(&mut libraries, path);
                }
            }
        }
        for drive in crate::platform::fixed_drives() {
            let candidate = format!("{drive}SteamLibrary");
            if Path::new(&candidate).is_dir() {
                add(&mut libraries, candidate);
            }
        }
        let mut settings = Settings::default();
        for library in libraries {
            let steamapps = Path::new(&library).join("steamapps");
            let game = steamapps.join("common").join("Star Wars Empire at War");
            if game.is_dir() && settings.game_root.is_empty() {
                settings.game_root = game.to_string_lossy().into();
            }
            let workshop = steamapps.join("workshop").join("content").join("32470");
            if workshop.is_dir() {
                settings
                    .workshop_roots
                    .push(workshop.to_string_lossy().into());
            }
        }
        settings
    }
}

/// Extract `"path" "..."` values from Steam's `libraryfolders.vdf`.
pub fn parse_library_folders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("\"path\"") {
        rest = &rest[index + 6..];
        let trimmed = rest.trim_start();
        if let Some(value) = trimmed.strip_prefix('"')
            && let Some(end) = value.find('"')
        {
            found.push(value[..end].replace("\\\\", "\\"));
            rest = &value[end..];
        }
    }
    found
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct AppState {
    #[serde(default = "Settings::detect")]
    pub settings: Settings,
    #[serde(default = "default_presets")]
    pub presets: Vec<Preset>,
    #[serde(default)]
    pub selected_preset: i32,
}

fn default_presets() -> Vec<Preset> {
    vec![Preset {
        name: "My Forces of Corruption preset".into(),
        ..Preset::default()
    }]
}

impl AppState {
    pub fn new_detected() -> Self {
        Self {
            settings: Settings::detect(),
            presets: default_presets(),
            selected_preset: 0,
        }
    }
}

pub fn state_path() -> PathBuf {
    util::data_path("presets.json")
}

pub fn load_state(path: &Path) -> Result<AppState, String> {
    if !path.exists() {
        return Ok(AppState::new_detected());
    }
    let text =
        util::read_text(path).map_err(|e| format!("The preset file could not be read: {e}"))?;
    if text.trim().is_empty() || text.trim() == "null" {
        return Err("The preset file is empty.".into());
    }
    serde_json::from_str(&text).map_err(|_| {
        "The preset file contains invalid data. Restore data/presets.json.bak.".to_string()
    })
}

pub fn save_state(state: &AppState, path: &Path) -> std::io::Result<()> {
    util::write_json(state, path)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct ListingDetails {
    pub name: String,
    pub version: String,
    pub mod_type: String,
}

/// User-chosen names, versions and types, keyed by the mod's installation path.
pub struct ListingOverrides {
    file: PathBuf,
    /// lower-case key -> (full path as saved, details)
    entries: BTreeMap<String, (String, ListingDetails)>,
}

impl ListingOverrides {
    pub fn default_path() -> PathBuf {
        util::data_path("listings.json")
    }

    pub fn load(file: PathBuf) -> Result<Self, String> {
        let mut entries = BTreeMap::new();
        if file.exists() {
            let text = util::read_text(&file).map_err(|e| e.to_string())?;
            let invalid = || {
                "The custom listings file contains invalid data. Restore data/listings.json.bak."
                    .to_string()
            };
            let saved: Option<BTreeMap<String, Option<ListingDetails>>> =
                serde_json::from_str(&text).map_err(|_| invalid())?;
            let saved = saved.ok_or_else(|| "The custom listings file is empty.".to_string())?;
            for (path, details) in saved {
                let details = details.ok_or_else(invalid)?;
                if details.name.trim().is_empty() {
                    return Err(invalid());
                }
                entries.insert(path_key(&path), (path, details));
            }
        }
        Ok(Self { file, entries })
    }

    pub fn set(&mut self, mod_path: &str, details: Option<ListingDetails>) -> Result<(), String> {
        if let Some(d) = &details
            && d.name.trim().is_empty()
        {
            return Err("Enter a display name.".into());
        }
        let mut updated = self.entries.clone();
        let full = util::full_path(mod_path);
        match details {
            None => {
                updated.remove(&full.to_lowercase());
            }
            Some(d) => {
                let clean = ListingDetails {
                    name: d.name.trim().into(),
                    version: d.version.trim().into(),
                    mod_type: d.mod_type.trim().into(),
                };
                updated.insert(full.to_lowercase(), (full, clean));
            }
        }
        // Persist before changing the live catalog; failed saves leave labels intact.
        let serialisable: BTreeMap<&String, &ListingDetails> =
            updated.values().map(|(p, d)| (p, d)).collect();
        util::write_json(&serialisable, &self.file).map_err(|e| e.to_string())?;
        self.entries = updated;
        Ok(())
    }

    pub fn get(&self, mod_path: &str) -> Option<&ListingDetails> {
        self.entries.get(&path_key(mod_path)).map(|(_, d)| d)
    }

    pub fn apply(&self, mods: &mut [Mod]) {
        for m in mods {
            if let Some(custom) = self.get(&m.path) {
                m.name = custom.name.clone();
                m.version = custom.version.clone();
                m.mod_type = custom.mod_type.clone();
            }
        }
    }

    /// Apply custom labels to the library and copy current details into presets.
    pub fn refresh(&self, library: &mut [Mod], presets: &mut [Preset]) {
        self.apply(library);
        let installed: std::collections::HashMap<String, &Mod> =
            library.iter().map(|m| (path_key(&m.path), m)).collect();
        for preset in presets.iter_mut() {
            for m in preset.mods.iter_mut() {
                if let Some(current) = installed.get(&path_key(&m.path)) {
                    m.name = current.name.clone();
                    m.version = current.version.clone();
                    m.mod_type = current.mod_type.clone();
                }
            }
            self.apply(&mut preset.mods);
        }
        library.sort_by(|a, b| util::cmp_ignore_case(&a.name, &b.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dotnet_preset_file() {
        let json = r#"{
  "Settings": { "GameRoot": "C:\\Game", "WorkshopRoots": ["D:\\ws"] },
  "Presets": [ { "Name": "Fleet", "Game": "EaW", "Mods": [ {
      "Name": "A", "Path": "C:\\Game\\GameData\\Mods\\A", "Source": "Local", "Game": "EaW",
      "WorkshopId": "", "Version": "1", "ModType": "", "SizeBytes": null,
      "LastUpdatedUtc": "2025-03-01T10:20:30.1234567Z",
      "WorkshopUpdatedUtc": "2026-01-02T12:00:00+00:00",
      "WorkshopDetailsLoaded": true, "FileDetailsLoaded": false, "Summary": "", "Installed": false } ] } ],
  "SelectedPreset": 0
}"#;
        let state: AppState = serde_json::from_str(json).unwrap();
        assert_eq!(state.settings.game_root, "C:\\Game");
        assert_eq!(state.presets[0].game, "EaW");
        assert!(state.presets[0].mods[0].last_updated_utc.is_some());
        assert!(state.presets[0].mods[0].workshop_updated_utc.is_some());
    }

    #[test]
    fn add_to_top_preserves_group_order() {
        let m = |p: &str| Mod {
            path: p.into(),
            name: p.into(),
            ..Mod::default()
        };
        let mut preset = Preset {
            mods: vec![m("C:\\main")],
            ..Preset::default()
        };
        assert_eq!(preset.add_mods_to_top(&[m("C:\\sub")]), 1);
        assert_eq!(preset.add_mods_to_top(&[m("C:\\MAIN"), m("c:\\sub")]), 0);
        assert_eq!(
            preset.add_mods_to_top(&[m("C:\\a"), m("C:\\b"), m("C:\\a")]),
            2
        );
        let order: Vec<_> = preset.mods.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(order, ["C:\\a", "C:\\b", "C:\\sub", "C:\\main"]);
    }

    #[test]
    fn library_folders() {
        let vdf = "\"libraryfolders\"\n{\n \"0\"\n {\n  \"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n }\n \"1\" { \"path\" \"E:\\\\SteamLibrary\" }\n}";
        assert_eq!(
            parse_library_folders(vdf),
            ["C:\\Program Files (x86)\\Steam", "E:\\SteamLibrary"]
        );
    }
}
