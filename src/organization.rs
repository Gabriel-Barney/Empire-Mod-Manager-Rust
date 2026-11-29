//! Library categories. Purely organisational: never affects preset load order.

use crate::model::Mod;
use crate::util::{self, ModKey, eq_ignore_case};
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
        let key = ModKey::new(path);
        self.paths.iter().any(|p| ModKey::new(p) == key)
    }
}

pub struct Organization {
    file: PathBuf,
    pub categories: Vec<ModCategory>,
    /// Changes whenever categories, membership or order change.
    revision: u64,
}

impl Organization {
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
        Ok(Self {
            file,
            categories,
            revision: 0,
        })
    }

    /// Apply a change to a copy, persist it, then publish it. A failed save leaves
    /// the current organisation untouched.
    fn change(
        &mut self,
        action: impl FnOnce(&mut Vec<ModCategory>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut copy = self.categories.clone();
        action(&mut copy)?;
        crate::storage::write_json(&copy, &self.file).map_err(|e| e.to_string())?;
        self.categories = copy;
        self.revision += 1;
        Ok(())
    }

    fn index(groups: &[ModCategory], id: &str) -> Result<usize, String> {
        groups
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| "That category no longer exists.".to_string())
    }

    /// Validate a category name that `except` (the category being renamed) may keep.
    fn valid_name(&self, name: &str, except: Option<&str>) -> Result<String, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("Enter a category name.".into());
        }
        if self
            .categories
            .iter()
            .any(|c| Some(c.id.as_str()) != except && eq_ignore_case(&c.name, &name))
        {
            return Err("That category name already exists.".into());
        }
        Ok(name)
    }

    /// Create a category just before Uncategorized.
    pub fn create(&mut self, name: &str) -> Result<(), String> {
        let name = self.valid_name(name, None)?;
        self.change(|groups| {
            let at = Self::index(groups, UNCATEGORIZED)?;
            groups.insert(at, ModCategory::named(&name));
            Ok(())
        })
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), String> {
        let name = self.valid_name(name, Some(id))?;
        self.change(|groups| {
            let at = Self::index(groups, id)?;
            groups[at].name = name;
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

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Index of the fallback category, which always exists.
    pub fn fallback_index(&self) -> usize {
        self.categories
            .iter()
            .position(|c| c.id == UNCATEGORIZED)
            .unwrap_or(self.categories.len().saturating_sub(1))
    }

    /// Mod identity -> (category index, saved position) for every placed mod.
    /// The first category listing a path owns it, as in `category_of`.
    pub fn membership(&self) -> std::collections::HashMap<ModKey, (usize, usize)> {
        let mut membership = std::collections::HashMap::new();
        for (index, category) in self.categories.iter().enumerate() {
            for (position, path) in category.paths.iter().enumerate() {
                membership
                    .entry(ModKey::new(path))
                    .or_insert((index, position));
            }
        }
        membership
    }

    /// Members of a category in saved order; unknown mods follow by name.
    #[cfg(test)]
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
                    .position(|p| ModKey::new(p) == ModKey::new(&m.path))
                    .unwrap_or(usize::MAX)
            };
            position(a)
                .cmp(&position(b))
                .then_with(|| util::cmp_ignore_case(&a.name, &b.name))
        });
        members
    }

    /// Move mods into `destination`, before or after `anchor` when given.
    ///
    /// Mods that were never placed explicitly are shown in the fallback category by
    /// name and have no saved position. Dropping relative to one of them records the
    /// displayed order of untracked `library` mods up to the anchor, so the drop is
    /// reproduced after a reload while the rest keep following by name.
    pub fn move_mods(
        &mut self,
        paths: &[String],
        destination: &str,
        anchor: Option<&str>,
        after: bool,
        library: &[Mod],
    ) -> Result<(), String> {
        let mut moving: Vec<String> = Vec::new();
        let mut moving_keys = std::collections::HashSet::new();
        for p in paths {
            if moving_keys.insert(ModKey::new(p)) {
                moving.push(p.clone());
            }
        }
        let anchor_key = anchor.map(ModKey::new);
        if anchor_key.as_ref().is_some_and(|a| moving_keys.contains(a)) {
            return Ok(());
        }
        let untracked: Vec<String> = match anchor {
            Some(anchor)
                if destination == UNCATEGORIZED
                    && !self.categories.iter().any(|c| c.contains(anchor)) =>
            {
                let mut shown: Vec<&Mod> = library
                    .iter()
                    .filter(|m| !self.categories.iter().any(|c| c.contains(&m.path)))
                    .collect();
                shown.sort_by(|a, b| util::cmp_ignore_case(&a.name, &b.name));
                let end = shown
                    .iter()
                    .position(|m| Some(ModKey::new(&m.path)) == anchor_key)
                    .map_or(0, |i| i + 1);
                shown[..end]
                    .iter()
                    .filter(|m| !moving_keys.contains(&ModKey::new(&m.path)))
                    .map(|m| m.path.clone())
                    .collect()
            }
            _ => Vec::new(),
        };
        self.change(|groups| {
            let target = Self::index(groups, destination)?;
            groups[target].paths.extend(untracked);
            for group in groups.iter_mut() {
                group
                    .paths
                    .retain(|p| !moving_keys.contains(&ModKey::new(p)));
            }
            let paths = &mut groups[target].paths;
            let index = anchor_key
                .as_ref()
                .and_then(|a| paths.iter().position(|p| ModKey::new(p) == *a));
            let at = match index {
                None => paths.len(),
                Some(i) => i + usize::from(after),
            };
            paths.splice(at..at, moving.iter().cloned());
            Ok(())
        })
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

    /// Place `source` immediately before or after `target`.
    pub fn move_category(&mut self, source: &str, target: &str, after: bool) -> Result<(), String> {
        if source == target {
            return Ok(());
        }
        self.change(|groups| {
            let from = Self::index(groups, source)?;
            let group = groups.remove(from);
            let to = Self::index(groups, target)? + usize::from(after);
            groups.insert(to, group);
            Ok(())
        })
    }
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
        org.move_mods(&["C:\\a".into(), "C:\\b".into()], &main, None, false, &[])
            .unwrap();
        org.move_mods(&["C:\\c".into()], &main, Some("C:\\A"), true, &[])
            .unwrap();
        assert_eq!(org.categories[0].paths, ["C:\\a", "C:\\c", "C:\\b"]);
        org.create("Favourites").unwrap();
        assert_eq!(org.categories[3].name, "Favourites");
        assert!(org.create("favourites").is_err());
        let favourites = org.categories[3].id.clone();
        org.rename(&favourites, "FAVOURITES").unwrap();
        assert!(org.rename(&main, "Favourites").is_err());
        org.delete(&main).unwrap();
        let reloaded = Organization::load(file).unwrap();
        assert_eq!(reloaded.category_of("C:\\C"), UNCATEGORIZED);
        assert!(reloaded.categories.iter().any(|c| c.name == "FAVOURITES"));
    }

    fn named(path: &str, name: &str) -> Mod {
        Mod {
            path: path.into(),
            name: name.into(),
            ..Mod::default()
        }
    }

    fn shown(org: &Organization, library: &[Mod]) -> Vec<String> {
        let all: Vec<&Mod> = library.iter().collect();
        org.ordered_mods(UNCATEGORIZED, &all)
            .iter()
            .map(|m| m.name.clone())
            .collect()
    }

    #[test]
    fn untracked_drops_are_reproduced_after_reload() {
        let file = temp_file("organization.json");
        let mut org = Organization::load(file.clone()).unwrap();
        let library = [
            named("C:\\a", "Alpha"),
            named("C:\\b", "Bravo"),
            named("C:\\c", "Charlie"),
            named("C:\\d", "Delta"),
        ];
        // Viewing alone records nothing; names decide the fallback order.
        assert_eq!(
            shown(&org, &library),
            ["Alpha", "Bravo", "Charlie", "Delta"]
        );
        assert!(!file.exists(), "rendering never writes organization.json");
        // Drop Delta after Alpha.
        org.move_mods(
            &["C:\\d".into()],
            UNCATEGORIZED,
            Some("C:\\a"),
            true,
            &library,
        )
        .unwrap();
        assert_eq!(
            shown(&org, &library),
            ["Alpha", "Delta", "Bravo", "Charlie"]
        );
        let reloaded = Organization::load(file.clone()).unwrap();
        assert_eq!(
            shown(&reloaded, &library),
            ["Alpha", "Delta", "Bravo", "Charlie"]
        );
        // A later title change moves untouched entries but keeps the explicit order.
        let renamed = [
            named("C:\\a", "Alpha"),
            named("C:\\b", "Zulu"),
            named("C:\\c", "Able"),
            named("C:\\d", "Delta"),
        ];
        assert_eq!(
            shown(&reloaded, &renamed),
            ["Alpha", "Delta", "Able", "Zulu"]
        );
    }

    fn order(org: &Organization) -> Vec<String> {
        org.categories.iter().map(|c| c.name.clone()).collect()
    }

    #[test]
    fn category_drops_before_and_after() {
        let file = temp_file("organization.json");
        let mut org = Organization::load(file.clone()).unwrap();
        let id = |org: &Organization, name: &str| {
            org.categories
                .iter()
                .find(|c| c.name == name)
                .unwrap()
                .id
                .clone()
        };
        let (main, sub, utilities) = (
            id(&org, "Main Mods"),
            id(&org, "Submods"),
            id(&org, "Utilities"),
        );
        // After the last category.
        org.move_category(&main, UNCATEGORIZED, true).unwrap();
        assert_eq!(
            order(&org),
            ["Submods", "Utilities", "Uncategorized", "Main Mods"]
        );
        // Before the first category.
        org.move_category(&main, &sub, false).unwrap();
        assert_eq!(
            order(&org),
            ["Main Mods", "Submods", "Utilities", "Uncategorized"]
        );
        // Adjacent: after the next one, then before the previous one.
        org.move_category(&main, &sub, true).unwrap();
        assert_eq!(
            order(&org),
            ["Submods", "Main Mods", "Utilities", "Uncategorized"]
        );
        org.move_category(&utilities, &main, false).unwrap();
        assert_eq!(
            order(&org),
            ["Submods", "Utilities", "Main Mods", "Uncategorized"]
        );
        // Self drops change nothing.
        org.move_category(&main, &main, true).unwrap();
        assert_eq!(
            order(&org),
            ["Submods", "Utilities", "Main Mods", "Uncategorized"]
        );
        assert_eq!(
            order(&Organization::load(file).unwrap()),
            ["Submods", "Utilities", "Main Mods", "Uncategorized"]
        );
    }
}
