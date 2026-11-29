//! Discovery of installed local and Workshop mods.

use crate::model::{EAW, FOC, LOCAL, Mod, Settings, WORKSHOP};
use crate::util::{self, full_path};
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
    let mut roots: Vec<(String, &str, &str)> = Vec::new();
    if !settings.game_root.trim().is_empty() {
        let root = Path::new(&settings.game_root);
        roots.push((
            root.join("corruption")
                .join("Mods")
                .to_string_lossy()
                .into(),
            LOCAL,
            FOC,
        ));
        roots.push((
            root.join("GameData").join("Mods").to_string_lossy().into(),
            LOCAL,
            EAW,
        ));
    }
    for workshop in &settings.workshop_roots {
        roots.push((workshop.clone(), WORKSHOP, FOC));
    }
    let mut seen = HashSet::new();
    for (root, source, game) in roots {
        if !Path::new(&root).is_dir() {
            if source == WORKSHOP {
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
            if !seen.insert(path.to_lowercase()) {
                continue;
            }
            let id = folder
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if source == WORKSHOP && !util::is_digits(&id) {
                continue;
            }
            if !Path::new(&path).join("Data").is_dir() {
                warnings.push(format!(
                    "Skipped {id}: no Data folder (unpacked mods must have Data directly inside their folder)."
                ));
                continue;
            }
            let fallback = if source == WORKSHOP {
                format!("Workshop {id}")
            } else {
                id.clone()
            };
            let mut m = Mod {
                name: fallback.clone(),
                path: path.clone(),
                source: source.into(),
                game: game.into(),
                workshop_id: if source == WORKSHOP {
                    id.clone()
                } else {
                    String::new()
                },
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
                            && source == WORKSHOP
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

fn read_string(json: &serde_json::Value, name: &str) -> Option<String> {
    json.get(name)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

/// Total installed bytes and newest modification time, skipping links/junctions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FileDetails {
    pub size_bytes: Option<i64>,
    pub updated_utc: Option<DateTime<Utc>>,
}

pub fn read_file_details(path: &str, cancel: &AtomicBool) -> FileDetails {
    fn walk(
        dir: &Path,
        size: &mut i64,
        updated: &mut Option<DateTime<Utc>>,
        cancel: &AtomicBool,
    ) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("cancelled"));
            }
            let entry = entry?;
            let metadata = std::fs::symlink_metadata(entry.path())?;
            if crate::platform::is_reparse_point(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                walk(&entry.path(), size, updated, cancel)?;
            } else {
                *size = size
                    .checked_add(metadata.len() as i64)
                    .ok_or_else(|| std::io::Error::other("overflow"))?;
                let modified: DateTime<Utc> = metadata.modified()?.into();
                if updated.is_none_or(|u| modified > u) {
                    *updated = Some(modified);
                }
            }
        }
        Ok(())
    }
    let root = Path::new(path);
    let mut size = 0i64;
    let mut updated = None;
    match walk(root, &mut size, &mut updated, cancel) {
        Ok(()) => {
            let updated = updated.or_else(|| {
                std::fs::metadata(root)
                    .and_then(|m| m.modified())
                    .ok()
                    .map(DateTime::<Utc>::from)
            });
            FileDetails {
                size_bytes: Some(size),
                updated_utc: updated,
            }
        }
        Err(_) => FileDetails {
            size_bytes: None,
            updated_utc: None,
        },
    }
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
}
