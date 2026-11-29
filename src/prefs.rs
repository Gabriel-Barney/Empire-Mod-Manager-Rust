//! Small per-installation preferences stored in `data`.

use crate::util;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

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
    /// Widths chosen by the user, keyed by column name. Absent in older files.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub widths: BTreeMap<String, f32>,
}

impl ColumnVisibility {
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

    /// Saved widths for known columns, discarding unusable values.
    pub fn valid_widths(&self, available: &[&str]) -> BTreeMap<String, f32> {
        self.widths
            .iter()
            .filter(|(name, w)| {
                available.contains(&name.as_str()) && w.is_finite() && (20.0..=2000.0).contains(*w)
            })
            .map(|(name, w)| (name.clone(), *w))
            .collect()
    }
}

/// Normal (restored) window placement in physical pixels at `dpi`.
///
/// `X`, `Y`, `Width` and `Height` are the outer bounds, as earlier versions wrote
/// them. `ClientWidth`/`ClientHeight` record the client area exactly; files without
/// them are converted on load by subtracting the window frame.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct WindowPreferences {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub dpi: i32,
    pub maximized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_height: Option<i32>,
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
            client_width: None,
            client_height: None,
        }
    }
}

/// Where to open the window: outer top-left and client size, physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub left: i32,
    pub top: i32,
    pub client_width: i32,
    pub client_height: i32,
    /// DPI of the target monitor.
    pub dpi: i32,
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
    pub fn load(path: &Path) -> Option<Self> {
        util::read_text(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
    }
    /// Saved outer bounds, used to find the monitor the window was on.
    pub fn outer_rect(&self) -> Option<PixelRect> {
        (self.width > 0 && self.height > 0).then_some(PixelRect {
            left: self.x,
            top: self.y,
            right: self.x.saturating_add(self.width),
            bottom: self.y.saturating_add(self.height),
        })
    }

    /// Saved client size at the saved DPI, converting legacy outer-only files.
    fn client_size(&self, frame_at: &impl Fn(i32) -> (i32, i32)) -> Option<(i32, i32)> {
        match (self.client_width, self.client_height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
            _ => {
                let frame = frame_at(self.saved_dpi());
                let size = (self.width - frame.0, self.height - frame.1);
                (size.0 > 0 && size.1 > 0).then_some(size)
            }
        }
    }

    fn saved_dpi(&self) -> i32 {
        self.dpi.max(96)
    }

    /// Placement on a monitor with `work` area and `dpi`: the client size is scaled
    /// from the saved DPI, then the whole window (client plus `frame_at(dpi)`) is
    /// kept inside the work area and no smaller than `minimum_client`.
    pub fn restore(
        &self,
        work: PixelRect,
        dpi: i32,
        minimum_client: (i32, i32),
        frame_at: impl Fn(i32) -> (i32, i32),
    ) -> Option<Placement> {
        self.outer_rect()?;
        if work.width() <= 0 || work.height() <= 0 || dpi <= 0 {
            return None;
        }
        let (width, height) = self.client_size(&frame_at)?;
        let scale = dpi as f64 / self.saved_dpi() as f64;
        let frame = frame_at(dpi);
        let fit = |client: i32, minimum: i32, frame: i32, available: i32| {
            let outer = (client as f64 * scale).round() as i32 + frame;
            outer.max((minimum + frame).min(available)).min(available)
        };
        let outer_width = fit(width, minimum_client.0, frame.0, work.width());
        let outer_height = fit(height, minimum_client.1, frame.1, work.height());
        let left = self.x.max(work.left).min(work.right - outer_width);
        let top = self.y.max(work.top).min(work.bottom - outer_height);
        Some(Placement {
            left,
            top,
            client_width: (outer_width - frame.0).max(1),
            client_height: (outer_height - frame.1).max(1),
            dpi,
        })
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
    pub fn load(path: &Path) -> Self {
        load_or_default(path)
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::storage::write_json(self, path)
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
    fn column_widths_round_trip() {
        // A file written before widths existed keeps its order and hidden columns.
        let old: ColumnVisibility =
            serde_json::from_str(r#"{"Hidden":["Size"],"Order":["Size","Mod"]}"#).unwrap();
        assert!(old.widths.is_empty());
        assert_eq!(old.resolve_order(&["Mod", "Size"]), ["Size", "Mod"]);
        let text = serde_json::to_string(&old).unwrap();
        assert!(
            !text.contains("Widths"),
            "unchanged files stay in the old shape"
        );
        let mut prefs = old;
        prefs.widths.insert("Size".into(), 64.0);
        prefs.widths.insert("Mod".into(), f32::NAN);
        prefs.widths.insert("Version".into(), -5.0);
        prefs.widths.insert("Obsolete".into(), 100.0);
        let valid = prefs.valid_widths(&["Mod", "Size", "Version"]);
        assert_eq!(
            valid.into_iter().collect::<Vec<_>>(),
            [("Size".to_string(), 64.0)]
        );
        prefs.widths.retain(|_, w| w.is_finite());
        let back: ColumnVisibility =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(back, prefs);
    }

    const WORK: PixelRect = PixelRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    /// Frame of a standard window: 8px borders and a 31px caption at 96 DPI.
    fn frame(dpi: i32) -> (i32, i32) {
        (16 * dpi / 96, 39 * dpi / 96)
    }

    fn saved(client: (i32, i32)) -> WindowPreferences {
        WindowPreferences {
            x: 30,
            y: 40,
            width: client.0 + 16,
            height: client.1 + 39,
            dpi: 96,
            maximized: false,
            client_width: Some(client.0),
            client_height: Some(client.1),
        }
    }

    /// What the app writes back after opening at `placement`.
    fn save_again(placement: Placement) -> WindowPreferences {
        let f = frame(placement.dpi);
        WindowPreferences {
            x: placement.left,
            y: placement.top,
            width: placement.client_width + f.0,
            height: placement.client_height + f.1,
            dpi: placement.dpi,
            maximized: false,
            client_width: Some(placement.client_width),
            client_height: Some(placement.client_height),
        }
    }

    #[test]
    fn repeated_restarts_do_not_drift() {
        let mut prefs = saved((1200, 800));
        for _ in 0..5 {
            let placement = prefs.restore(WORK, 96, (1000, 700), frame).unwrap();
            assert_eq!(
                (placement.client_width, placement.client_height),
                (1200, 800)
            );
            assert_eq!((placement.left, placement.top), (30, 40));
            prefs = save_again(placement);
        }
    }

    #[test]
    fn legacy_outer_bounds_are_converted() {
        let legacy: WindowPreferences = serde_json::from_str(
            r#"{"X":30,"Y":40,"Width":1216,"Height":839,"Dpi":96,"Maximized":true}"#,
        )
        .unwrap();
        assert_eq!(legacy.client_width, None);
        assert!(legacy.maximized, "maximization is restored separately");
        let placement = legacy.restore(WORK, 96, (1000, 700), frame).unwrap();
        assert_eq!(
            (placement.client_width, placement.client_height),
            (1200, 800)
        );
        let text = serde_json::to_string(&save_again(placement)).unwrap();
        assert!(text.contains("\"ClientWidth\":1200") && text.contains("\"Width\":1216"));
    }

    #[test]
    fn dpi_change_scales_the_client_area() {
        let placement = saved((1000, 700))
            .restore(
                PixelRect {
                    left: 0,
                    top: 0,
                    right: 2880,
                    bottom: 1560,
                },
                144,
                (1000, 700),
                frame,
            )
            .unwrap();
        assert_eq!(
            (placement.client_width, placement.client_height),
            (1500, 1050)
        );
    }

    #[test]
    fn removed_monitor_and_small_work_areas_are_clamped() {
        let off = WindowPreferences {
            x: 5000,
            y: -300,
            ..saved((1200, 800))
        };
        let p = off.restore(WORK, 96, (1000, 700), frame).unwrap();
        let f = frame(96);
        assert!(p.left >= 0 && p.left + p.client_width + f.0 <= WORK.right);
        assert!(p.top >= 0 && p.top + p.client_height + f.1 <= WORK.bottom);
        let small = PixelRect {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        let p = saved((1200, 800))
            .restore(small, 96, (1000, 700), frame)
            .unwrap();
        assert_eq!((p.client_width + f.0, p.client_height + f.1), (800, 600));
    }

    #[test]
    fn first_launch_has_no_placement() {
        let none = WindowPreferences::default();
        assert_eq!(none.restore(WORK, 96, (1000, 700), frame), None);
    }
}
