//! Library categories. Purely organisational: never affects preset load order.

use crate::model::{Mod, Preset};
use crate::util::{self, eq_ignore_case};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const UNCATEGORIZED: &str = "uncategorized";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ModCategory {
    #[serde(default = "util::new_id")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub paths: Vec<String>,
}

impl ModCategory {
    fn named(name: &str) -> Self {
        Self {
            id: util::new_id(),
            name: name.into(),
            paths: Vec::new(),
        }
    }
    fn contains(&self, path: &str) -> bool {
        self.paths.iter().any(|p| eq_ignore_case(p, path))
    }
}

pub struct Organization {
    file: PathBuf,
    pub categories: Vec<ModCategory>,
}

impl Organization {
    pub fn default_path() -> PathBuf {
        util::data_path("organization.json")
    }

    pub fn load(file: PathBuf) -> Result<Self, String> {
        let mut categories = if file.exists() {
            let text = util::read_text(&file).map_err(|e| e.to_string())?;
            let parsed: Option<Vec<Option<ModCategory>>> =
                serde_json::from_str(&text).map_err(|_| "Invalid category file.".to_string())?;
            let parsed = parsed.ok_or_else(|| "Invalid category file.".to_string())?;
            let invalid = || "Invalid categories. Restore data/organization.json.bak.".to_string();
            let mut list = Vec::new();
            for c in parsed {
                let c = c.ok_or_else(invalid)?;
                if c.id.trim().is_empty() || c.name.trim().is_empty() {
                    return Err(invalid());
                }
                list.push(c);
            }
            let mut ids = std::collections::HashSet::new();
            if !list.iter().all(|c| ids.insert(c.id.clone())) {
                return Err(invalid());
            }
            list
        } else {
            vec![
                ModCategory::named("Main Mods"),
                ModCategory::named("Submods"),
                ModCategory::named("Utilities"),
                ModCategory {
                    id: UNCATEGORIZED.into(),
                    name: "Uncategorized".into(),
                    paths: Vec::new(),
                },
            ]
        };
        if !categories.iter().any(|c| c.id == UNCATEGORIZED) {
            categories.push(ModCategory {
                id: UNCATEGORIZED.into(),
                name: "Uncategorized".into(),
                paths: Vec::new(),
            });
        }
        Ok(Self { file, categories })
    }

    /// Apply a change to a copy, persist it, then publish it. A failed save leaves
    /// the current organisation untouched.
    fn change(
        &mut self,
        action: impl FnOnce(&mut Vec<ModCategory>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut copy = self.categories.clone();
        action(&mut copy)?;
        util::write_json(&copy, &self.file).map_err(|e| e.to_string())?;
        self.categories = copy;
        Ok(())
    }

    fn index(groups: &[ModCategory], id: &str) -> Result<usize, String> {
        groups
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| "That category no longer exists.".to_string())
    }

    /// Rename a category, or create one before Uncategorized when `id` is `None`.
    pub fn rename(&mut self, id: Option<&str>, name: &str) -> Result<(), String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Enter a category name.".into());
        }
        if self
            .categories
            .iter()
            .any(|c| Some(c.id.as_str()) != id && eq_ignore_case(&c.name, &name))
        {
            return Err("That category name already exists.".into());
        }
        self.change(|groups| {
            match id {
                None => {
                    let at = Self::index(groups, UNCATEGORIZED)?;
                    groups.insert(at, ModCategory::named(&name));
                }
                Some(id) => {
                    let at = Self::index(groups, id)?;
                    groups[at].name = name.clone();
                }
            }
            Ok(())
        })
    }

    pub fn category_of(&self, path: &str) -> &str {
        self.categories
            .iter()
            .find(|c| c.contains(path))
            .map(|c| c.id.as_str())
            .unwrap_or(UNCATEGORIZED)
    }

    /// Members of a category in saved order; unknown mods follow by name.
    pub fn ordered_mods<'a>(&self, id: &str, mods: &[&'a Mod]) -> Vec<&'a Mod> {
        let Some(category) = self.categories.iter().find(|c| c.id == id) else {
            return Vec::new();
        };
        let mut members: Vec<&Mod> = mods
            .iter()
            .copied()
            .filter(|m| self.category_of(&m.path) == id)
            .collect();
        members.sort_by(|a, b| {
            let position = |m: &Mod| {
                category
                    .paths
                    .iter()
                    .position(|p| eq_ignore_case(p, &m.path))
                    .unwrap_or(usize::MAX)
            };
            position(a)
                .cmp(&position(b))
                .then_with(|| util::cmp_ignore_case(&a.name, &b.name))
        });
        members
    }

    /// Move mods into `destination`, before or after `anchor` when given.
    pub fn move_mods(
        &mut self,
        paths: &[String],
        destination: &str,
        anchor: Option<&str>,
        after: bool,
    ) -> Result<(), String> {
        let mut moving: Vec<String> = Vec::new();
        for p in paths {
            if !moving.iter().any(|m| eq_ignore_case(m, p)) {
                moving.push(p.clone());
            }
        }
        if let Some(anchor) = anchor
            && moving.iter().any(|m| eq_ignore_case(m, anchor))
        {
            return Ok(());
        }
        self.change(|groups| {
            let target = Self::index(groups, destination)?;
            for group in groups.iter_mut() {
                group
                    .paths
                    .retain(|p| !moving.iter().any(|m| eq_ignore_case(m, p)));
            }
            let paths = &mut groups[target].paths;
            let index = anchor.and_then(|a| paths.iter().position(|p| eq_ignore_case(p, a)));
            let at = match index {
                None => paths.len(),
                Some(i) => i + usize::from(after),
            };
            paths.splice(at..at, moving.iter().cloned());
            Ok(())
        })
    }

    /// Record the current discovery order of unassigned mods before moving
    /// relative to them (kept in memory until the next save).
    pub fn remember(&mut self, mods: &[Mod]) {
        let unknown: Vec<String> = mods
            .iter()
            .filter(|m| !self.categories.iter().any(|c| c.contains(&m.path)))
            .map(|m| m.path.clone())
            .collect();
        if let Some(fallback) = self.categories.iter_mut().find(|c| c.id == UNCATEGORIZED) {
            fallback.paths.extend(unknown);
        }
    }

    pub fn delete(&mut self, id: &str) -> Result<(), String> {
        if id == UNCATEGORIZED {
            return Err("Uncategorized is the fallback category and cannot be deleted.".into());
        }
        self.change(|groups| {
            let at = Self::index(groups, id)?;
            let group = groups.remove(at);
            let fallback = Self::index(groups, UNCATEGORIZED)?;
            groups[fallback].paths.extend(group.paths);
            Ok(())
        })
    }

    /// Place `source` immediately before `target`.
    pub fn move_category(&mut self, source: &str, target: &str) -> Result<(), String> {
        if source == target {
            return Ok(());
        }
        self.change(|groups| {
            let from = Self::index(groups, source)?;
            let group = groups.remove(from);
            let to = Self::index(groups, target)?;
            groups.insert(to, group);
            Ok(())
        })
    }
}

/// Move one preset entry to an insertion slot (0..=len). Returns its new index.
pub fn reorder_preset(preset: &mut Preset, source: usize, slot: usize) -> Option<usize> {
    if source >= preset.mods.len() {
        return None;
    }
    let mut slot = slot.min(preset.mods.len());
    let item = preset.mods.remove(source);
    if source < slot {
        slot -= 1;
    }
    preset.mods.insert(slot, item);
    Some(slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("emm-org-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn move_and_delete() {
        let file = temp_file("organization.json");
        let mut org = Organization::load(file.clone()).unwrap();
        assert_eq!(org.categories.len(), 4);
        let main = org.categories[0].id.clone();
        org.move_mods(&["C:\\a".into(), "C:\\b".into()], &main, None, false)
            .unwrap();
        org.move_mods(&["C:\\c".into()], &main, Some("C:\\A"), true)
            .unwrap();
        assert_eq!(org.categories[0].paths, ["C:\\a", "C:\\c", "C:\\b"]);
        org.rename(None, "Favourites").unwrap();
        assert_eq!(org.categories[3].name, "Favourites");
        assert!(org.rename(None, "favourites").is_err());
        org.delete(&main).unwrap();
        let reloaded = Organization::load(file).unwrap();
        assert_eq!(reloaded.category_of("C:\\C"), UNCATEGORIZED);
        assert!(reloaded.categories.iter().any(|c| c.name == "Favourites"));
    }

    #[test]
    fn reorder() {
        let m = |p: &str| Mod {
            path: p.into(),
            ..Mod::default()
        };
        let mut preset = Preset {
            mods: vec![m("a"), m("b"), m("c")],
            ..Preset::default()
        };
        assert_eq!(reorder_preset(&mut preset, 0, 3), Some(2));
        assert_eq!(
            preset
                .mods
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
        assert_eq!(reorder_preset(&mut preset, 2, 0), Some(0));
        assert_eq!(
            preset
                .mods
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }
}
