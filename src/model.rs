//! Mods, presets, folder settings and their portable JSON storage.
//!
//! The JSON layout (PascalCase property names) matches the original .NET
//! application so existing `data` folders keep working after the port.

use crate::util::{self, ModKey};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

pub use crate::game::{EAW, FOC, LOCAL, WORKSHOP};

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
    /// Some files could not be measured, so `size_bytes` is a lower bound.
    #[serde(skip)]
    pub size_partial: bool,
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
            size_partial: false,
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
        let mut known: HashSet<ModKey> = self.mods.iter().map(|m| ModKey::new(&m.path)).collect();
        let additions: Vec<Mod> = mods
            .iter()
            .filter(|m| known.insert(ModKey::new(&m.path)))
            .cloned()
            .collect();
        let count = additions.len();
        self.mods.splice(0..0, additions);
        count
    }

    /// Copy the current display fields of installed mods into this preset's
    /// entries. Unmatched entries keep their saved labels (or their override),
    /// and paths and load order never change.
    pub fn refresh_display(&mut self, catalog: &crate::catalog::Catalog) {
        for m in self.mods.iter_mut() {
            if let Some(current) = catalog.get(&m.path) {
                m.name = current.name.clone();
                m.version = current.version.clone();
                m.mod_type = current.mod_type.clone();
            } else if let Some(custom) = catalog.override_for(&m.path) {
                m.name = custom.name.clone();
                m.version = custom.version.clone();
                m.mod_type = custom.mod_type.clone();
            }
        }
    }

    /// Add only mods for this preset's edition, above the existing load order.
    /// Entries already saved for another edition are left for the user to resolve.
    pub fn add_compatible_to_top(&mut self, mods: &[Mod]) -> usize {
        let compatible: Vec<Mod> = mods
            .iter()
            .filter(|m| m.game == self.game)
            .cloned()
            .collect();
        self.add_mods_to_top(&compatible)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub game_root: String,
    pub workshop_roots: Vec<String>,
}

impl Settings {
    /// Find the game and Workshop folders on this machine through Steam.
    pub fn detect() -> Settings {
        crate::game::detect(&crate::game::SystemSteam)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct AppState {
    pub settings: Settings,
    pub presets: Vec<Preset>,
    pub selected_preset: i32,
}

/// `presets.json` as saved. A file without settings gets detected folders, but
/// only through `parse_state`, so reading never runs Steam discovery implicitly.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StoredState {
    #[serde(default)]
    settings: Option<Settings>,
    #[serde(default = "default_presets")]
    presets: Vec<Preset>,
    #[serde(default)]
    selected_preset: i32,
}

/// Read `presets.json` text; `detect` supplies folders only when none are saved.
pub fn parse_state(text: &str, detect: impl FnOnce() -> Settings) -> serde_json::Result<AppState> {
    let stored: StoredState = serde_json::from_str(text)?;
    Ok(AppState {
        settings: stored.settings.unwrap_or_else(detect),
        presets: stored.presets,
        selected_preset: stored.selected_preset,
    })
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

pub fn load_state(path: &Path) -> Result<AppState, String> {
    if !path.exists() {
        return Ok(AppState::new_detected());
    }
    let text =
        util::read_text(path).map_err(|e| format!("The preset file could not be read: {e}"))?;
    if text.trim().is_empty() || text.trim() == "null" {
        return Err("The preset file is empty.".into());
    }
    parse_state(&text, Settings::detect).map_err(|_| {
        "The preset file contains invalid data. Restore data/presets.json.bak.".to_string()
    })
}

pub fn save_state(state: &AppState, path: &Path) -> std::io::Result<()> {
    crate::storage::write_json(state, path)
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
    entries: BTreeMap<ModKey, (String, ListingDetails)>,
}

impl ListingOverrides {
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
                entries.insert(ModKey::new(&path), (path, details));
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
                updated.remove(&ModKey::new(&full));
            }
            Some(d) => {
                let clean = ListingDetails {
                    name: d.name.trim().into(),
                    version: d.version.trim().into(),
                    mod_type: d.mod_type.trim().into(),
                };
                updated.insert(ModKey::new(&full), (full, clean));
            }
        }
        // Persist before changing the live catalog; failed saves leave labels intact.
        let serialisable: BTreeMap<&String, &ListingDetails> =
            updated.values().map(|(p, d)| (p, d)).collect();
        crate::storage::write_json(&serialisable, &self.file).map_err(|e| e.to_string())?;
        self.entries = updated;
        Ok(())
    }

    pub fn get(&self, mod_path: &str) -> Option<&ListingDetails> {
        self.entries.get(&ModKey::new(mod_path)).map(|(_, d)| d)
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
        let state = parse_state(json, || panic!("saved settings are used")).unwrap();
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
    fn legacy_duplicate_entries_survive_load_and_block_new_spellings() {
        let json = r#"{ "Settings": { "GameRoot": "C:\\Game", "WorkshopRoots": [] },
  "Presets": [ { "Name": "Old", "Game": "FoC", "Mods": [
      { "Name": "A", "Path": "C:\\Mods\\A" },
      { "Name": "A again", "Path": "c:/mods/a/" } ] } ],
  "SelectedPreset": 0 }"#;
        let mut state = parse_state(json, Settings::default).unwrap();
        let preset = &mut state.presets[0];
        assert_eq!(preset.mods.len(), 2, "saved duplicates are not dropped");
        let spelled = Mod {
            path: r"C:\Mods\.\A".into(),
            name: "A".into(),
            ..Mod::default()
        };
        assert_eq!(preset.add_mods_to_top(&[spelled]), 0);
        assert_eq!(preset.mods.len(), 2);
    }

    #[test]
    fn missing_settings_are_detected_only_on_explicit_load() {
        let detected = Settings {
            game_root: r"D:\Steam\Game".into(),
            workshop_roots: vec![],
        };
        let state = parse_state(r#"{ "Presets": [] }"#, || detected.clone()).unwrap();
        assert_eq!(state.settings, detected);
        assert!(state.presets.is_empty());
        let state = parse_state("{}", Settings::default).unwrap();
        assert_eq!(state.presets.len(), 1, "a default preset is created");
        assert!(
            parse_state("{ \"Presets\": 5 }", || panic!(
                "invalid files never detect"
            ))
            .is_err()
        );
    }

    #[test]
    fn add_enforces_the_edition() {
        let m = |p: &str, game: &str| Mod {
            path: p.into(),
            name: p.into(),
            game: game.into(),
            ..Mod::default()
        };
        let mut preset = Preset {
            game: EAW.into(),
            mods: vec![m("C:\\saved-foc", FOC)],
            ..Preset::default()
        };
        let added =
            preset.add_compatible_to_top(&[m("C:\\a", EAW), m("C:\\b", FOC), m("C:\\c", EAW)]);
        assert_eq!(added, 2);
        let order: Vec<_> = preset.mods.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            order,
            ["C:\\a", "C:\\c", "C:\\saved-foc"],
            "wrong-edition entry kept"
        );
        preset.game = FOC.into();
        assert_eq!(preset.add_compatible_to_top(&[m("C:\\a", EAW)]), 0);
        assert_eq!(preset.add_compatible_to_top(&[m("C:\\b", FOC)]), 1);
        assert_eq!(preset.mods[0].path, "C:\\b");
    }
}
