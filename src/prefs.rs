//! Small per-installation preferences stored in `data`.

use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn load_or_default<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    util::read_text(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct ColumnVisibility {
    pub hidden: BTreeSet<String>,
    pub order: Vec<String>,
}

impl ColumnVisibility {
    pub fn default_path() -> PathBuf {
        util::data_path("columns.json")
    }
    pub fn load(path: &Path) -> Self {
        load_or_default(path)
    }
    /// Saved order first (ignoring unknown/duplicate names), then any new columns.
    pub fn resolve_order(&self, available: &[&str]) -> Vec<String> {
        let mut result: Vec<String> = Vec::new();
        for name in self
            .order
            .iter()
            .map(String::as_str)
            .chain(available.iter().copied())
        {
            if available.contains(&name) && !result.iter().any(|r| r == name) {
                result.push(name.to_string());
            }
        }
        result
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct WindowPreferences {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
    pub maximized: bool,
}

impl Default for WindowPreferences {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            dpi: 96,
            maximized: false,
        }
    }
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

impl WindowPreferences {
    pub fn default_path() -> PathBuf {
        util::data_path("window.json")
    }
    pub fn load(path: &Path) -> Option<Self> {
        util::read_text(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
    }
    /// Scale saved bounds to the target monitor's DPI and keep them inside its work area.
    pub fn fit(&self, work: PixelRect, minimum: (i32, i32), dpi: i32) -> PixelRect {
        let scale = dpi as f64 / self.dpi.max(96) as f64;
        let clamp = |v: f64, lo: i32, hi: i32| v.max(lo as f64).min(hi as f64) as i32;
        let width = clamp(
            self.width as f64 * scale,
            minimum.0.min(work.width()),
            work.width(),
        );
        let height = clamp(
            self.height as f64 * scale,
            minimum.1.min(work.height()),
            work.height(),
        );
        let x = self.x.max(work.left).min(work.right - width);
        let y = self.y.max(work.top).min(work.bottom - height);
        PixelRect {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct UpdatePreferences {
    pub check_on_launch: bool,
}

impl Default for UpdatePreferences {
    fn default() -> Self {
        Self {
            check_on_launch: true,
        }
    }
}

impl UpdatePreferences {
    pub fn default_path() -> PathBuf {
        util::data_path("updates.json")
    }
    pub fn load() -> Self {
        load_or_default(&Self::default_path())
    }
    pub fn save(&self) -> std::io::Result<()> {
        util::write_json(self, &Self::default_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_order() {
        let mut prefs = ColumnVisibility::default();
        assert_eq!(
            prefs.resolve_order(&["Mod", "Version", "Size"]),
            ["Mod", "Version", "Size"]
        );
        prefs.order = vec![
            "Size".into(),
            "Obsolete".into(),
            "Mod".into(),
            "Size".into(),
        ];
        assert_eq!(
            prefs.resolve_order(&["Mod", "Version", "Size"]),
            ["Size", "Mod", "Version"]
        );
    }

    #[test]
    fn window_fit() {
        let work = PixelRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let saved = WindowPreferences {
            x: 30,
            y: 40,
            width: 1200,
            height: 800,
            dpi: 96,
            maximized: false,
        };
        assert_eq!(
            saved.fit(work, (1000, 700), 96),
            PixelRect {
                left: 30,
                top: 40,
                right: 1230,
                bottom: 840
            }
        );
        let off = WindowPreferences {
            x: 5000,
            y: -300,
            ..saved.clone()
        };
        let fitted = off.fit(work, (1000, 700), 144);
        assert!(
            fitted.left >= 0 && fitted.right <= 1920 && fitted.top >= 0 && fitted.bottom <= 1040
        );
    }
}
