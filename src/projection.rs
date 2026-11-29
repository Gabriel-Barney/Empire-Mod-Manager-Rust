//! Library table projection: typed columns, their values and ordering, and the
//! rows shown for the current catalog, categories, edition, search, sort and
//! collapse state. Layout, interaction and painting stay in the UI.

use crate::catalog::Catalog;
use crate::library;
use crate::model::Mod;
use crate::organization::Organization;
use crate::util::{ModKey, cmp_ignore_case};
use chrono::{DateTime, Utc};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::rc::Rc;

/// A library table column. The persisted name is stable across versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    Name,
    Source,
    Version,
    WorkshopId,
    Updated,
    Size,
    ModType,
}

impl Column {
    pub const COUNT: usize = 7;
    /// Default display order.
    pub const ALL: [Column; Self::COUNT] = [
        Column::Name,
        Column::Source,
        Column::Version,
        Column::WorkshopId,
        Column::Updated,
        Column::Size,
        Column::ModType,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// Name shown in the header and saved in `columns.json`.
    pub fn name(self) -> &'static str {
        match self {
            Column::Name => "Mod",
            Column::Source => "Source",
            Column::Version => "Version",
            Column::WorkshopId => "Workshop ID",
            Column::Updated => "Last updated",
            Column::Size => "Size",
            Column::ModType => "Mod type",
        }
    }

    pub fn from_name(name: &str) -> Option<Column> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    pub fn names() -> [&'static str; Self::COUNT] {
        Self::ALL.map(Column::name)
    }

    /// The name column is always shown.
    pub fn optional(self) -> bool {
        self != Column::Name
    }

    pub fn default_width(self) -> f32 {
        match self {
            Column::Name => 280.0,
            Column::Source => 90.0,
            Column::Version => 85.0,
            Column::WorkshopId => 130.0,
            Column::Updated => 125.0,
            Column::Size => 100.0,
            Column::ModType => 160.0,
        }
    }

    /// Display text for a mod in this column.
    pub fn text(self, m: &Mod) -> String {
        match self {
            Column::Name => m.name.clone(),
            Column::Source => m.source.clone(),
            Column::Version => m.version.clone(),
            Column::WorkshopId => {
                workshop_id(m).map_or_else(|| "—".into(), |_| m.workshop_id.clone())
            }
            Column::Updated => match updated(m) {
                Some(date) => date
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d")
                    .to_string(),
                None if !m.is_workshop() && !m.file_details_loaded => "Scanning…".into(),
                None => "Unavailable".into(),
            },
            Column::Size => {
                if !m.file_details_loaded {
                    return "Scanning…".into();
                }
                let size = library::size_text(m.size_bytes);
                // Some files could not be read, so the true size is at least this.
                if m.size_partial && m.size_bytes.is_some() {
                    format!("≥ {size}")
                } else {
                    size
                }
            }
            Column::ModType => mod_type_text(m).to_string(),
        }
    }

    /// Compare two mods by this column. Unknown or blank values sort last in both
    /// directions, and ties fall back to the name.
    pub fn compare(self, left: &Mod, right: &Mod, descending: bool) -> Ordering {
        let direction = |o: Ordering| if descending { o.reverse() } else { o };
        let option = |a: Option<Ordering>, a_known: bool, b_known: bool| match (a_known, b_known) {
            (false, false) => Ordering::Equal,
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (true, true) => direction(a.unwrap_or(Ordering::Equal)),
        };
        fn known<T: Ord>(a: Option<T>, b: Option<T>) -> (Option<Ordering>, bool, bool) {
            let (x, y) = (a.is_some(), b.is_some());
            (a.zip(b).map(|(a, b)| a.cmp(&b)), x, y)
        }
        let text = |a: &str, b: &str, natural: bool| {
            let ordering = if natural {
                natural_compare(a, b)
            } else {
                cmp_ignore_case(a, b)
            };
            option(Some(ordering), !a.is_empty(), !b.is_empty())
        };
        let result = match self {
            Column::Name => text(&left.name, &right.name, false),
            Column::Source => text(&left.source, &right.source, false),
            Column::Version => text(&left.version, &right.version, true),
            Column::WorkshopId => {
                let (o, a, b) = known(workshop_id(left), workshop_id(right));
                option(o, a, b)
            }
            Column::Updated => {
                let (o, a, b) = known(updated(left), updated(right));
                option(o, a, b)
            }
            Column::Size => {
                let (o, a, b) = known(size(left), size(right));
                option(o, a, b)
            }
            // Blank types sort last; the "Unspecified" label is display-only.
            Column::ModType => text(&left.mod_type, &right.mod_type, false),
        };
        result.then_with(|| cmp_ignore_case(&left.name, &right.name))
    }
}

/// Numeric Workshop ID, when the mod has one.
fn workshop_id(m: &Mod) -> Option<u64> {
    m.workshop_id.parse().ok()
}

/// Steam's update date for Workshop mods; the newest file date for local mods.
pub fn updated(m: &Mod) -> Option<DateTime<Utc>> {
    if m.is_workshop() {
        m.workshop_updated_utc
    } else if m.file_details_loaded {
        m.last_updated_utc
    } else {
        None
    }
}

fn size(m: &Mod) -> Option<i64> {
    m.size_bytes.filter(|_| m.file_details_loaded)
}

pub fn mod_type_text(m: &Mod) -> &str {
    if m.mod_type.is_empty() {
        "Unspecified"
    } else {
        &m.mod_type
    }
}

/// Compare numeric runs by value without integer conversion, so very long
/// version components still order correctly.
pub fn natural_compare(left: &str, right: &str) -> Ordering {
    let a: Vec<char> = left.chars().collect();
    let b: Vec<char> = right.chars().collect();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (mut end_a, mut end_b) = (i, j);
            while end_a < a.len() && a[end_a].is_ascii_digit() {
                end_a += 1;
            }
            while end_b < b.len() && b[end_b].is_ascii_digit() {
                end_b += 1;
            }
            while i < end_a && a[i] == '0' {
                i += 1;
            }
            while j < end_b && b[j] == '0' {
                j += 1;
            }
            let result = (end_a - i)
                .cmp(&(end_b - j))
                .then_with(|| a[i..end_a].cmp(&b[j..end_b]));
            if result != Ordering::Equal {
                return result;
            }
            i = end_a;
            j = end_b;
        } else {
            let result = a[i].to_uppercase().cmp(b[j].to_uppercase());
            if result != Ordering::Equal {
                return result;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// Stable identity of a library row, independent of its position.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Category(String),
    Mod(ModKey),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Category {
        id: String,
        name: String,
        count: usize,
        collapsed: bool,
    },
    /// Index into the catalog's entries.
    Mod(usize),
}

impl Row {
    pub fn key(&self, library: &[Mod]) -> RowKey {
        match self {
            Row::Category { id, .. } => RowKey::Category(id.clone()),
            Row::Mod(i) => RowKey::Mod(ModKey::new(&library[*i].path)),
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Projection {
    pub rows: Vec<Row>,
    /// Mods matching the edition and search, including collapsed ones.
    pub found: usize,
}

/// Everything the rows depend on. Geometry is deliberately absent.
#[derive(Clone, Debug, PartialEq)]
pub struct View<'a> {
    pub game: &'a str,
    pub search: &'a str,
    pub sort: Option<(Column, bool)>,
    /// Collapsed categories for the current mode (searching or browsing).
    pub collapsed: &'a HashSet<String>,
}

/// Build the visible rows: categories with their filtered, ordered members.
pub fn project(catalog: &Catalog, org: &Organization, view: &View) -> Projection {
    let query = view.search.trim().to_lowercase();
    let entries = catalog.entries();
    let membership = org.membership();
    let mut groups: Vec<Vec<(usize, usize)>> = vec![Vec::new(); org.categories.len()];
    let fallback = org.fallback_index();
    let mut found = 0;
    for (i, m) in entries.iter().enumerate() {
        if m.game != view.game || !catalog.search_text(i).contains(&query) {
            continue;
        }
        found += 1;
        match membership.get(&ModKey::new(&m.path)) {
            Some(&(category, position)) => groups[category].push((position, i)),
            // Unplaced mods follow the saved ones by name.
            None => groups[fallback].push((usize::MAX, i)),
        }
    }
    let mut rows = Vec::new();
    for (category, mut members) in org.categories.iter().zip(groups) {
        match view.sort {
            Some((column, descending)) => {
                members.sort_by(|a, b| column.compare(&entries[a.1], &entries[b.1], descending))
            }
            None => members.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| cmp_ignore_case(&entries[a.1].name, &entries[b.1].name))
            }),
        }
        if !query.is_empty() && members.is_empty() {
            continue;
        }
        let collapsed = view.collapsed.contains(&category.id);
        rows.push(Row::Category {
            id: category.id.clone(),
            name: category.name.clone(),
            count: members.len(),
            collapsed,
        });
        if !collapsed {
            rows.extend(members.iter().map(|&(_, i)| Row::Mod(i)));
        }
    }
    Projection { rows, found }
}

/// Inputs of the last projection, compared by value.
#[derive(Clone, Debug, PartialEq)]
struct Inputs {
    catalog: u64,
    organization: u64,
    game: String,
    search: String,
    sort: Option<(Column, bool)>,
    collapsed: Vec<String>,
}

/// Reuses the last projection until one of its inputs changes.
#[derive(Default)]
pub struct RowCache {
    inputs: Option<Inputs>,
    projection: Rc<Projection>,
    builds: u64,
}

impl RowCache {
    pub fn get(&mut self, catalog: &Catalog, org: &Organization, view: &View) -> Rc<Projection> {
        let mut collapsed: Vec<String> = view.collapsed.iter().cloned().collect();
        collapsed.sort();
        let inputs = Inputs {
            catalog: catalog.revision(),
            organization: org.revision(),
            game: view.game.to_string(),
            search: view.search.to_string(),
            sort: view.sort,
            collapsed,
        };
        if self.inputs.as_ref() != Some(&inputs) {
            self.projection = Rc::new(project(catalog, org, view));
            self.inputs = Some(inputs);
            self.builds += 1;
        }
        self.projection.clone()
    }

    #[cfg(test)]
    pub fn builds(&self) -> u64 {
        self.builds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::ScanResult;
    use crate::model::{EAW, FOC, ListingOverrides, WORKSHOP};
    use crate::organization::UNCATEGORIZED;
    use crate::util;
    use crate::workshop::WorkshopNames;

    #[test]
    fn column_schema_round_trips() {
        for column in Column::ALL {
            assert_eq!(Column::from_name(column.name()), Some(column));
            assert_eq!(Column::ALL[column.index()], column);
        }
        assert_eq!(Column::from_name("Obsolete"), None);
        assert_eq!(
            Column::names(),
            [
                "Mod",
                "Source",
                "Version",
                "Workshop ID",
                "Last updated",
                "Size",
                "Mod type"
            ]
        );
    }

    #[test]
    fn natural_versions() {
        assert_eq!(natural_compare("1.10", "1.9"), Ordering::Greater);
        assert_eq!(natural_compare("v2", "V10"), Ordering::Less);
        assert_eq!(natural_compare("1.02", "1.2"), Ordering::Equal);
        assert_eq!(
            natural_compare("99999999999999999999999", "100000000000000000000000"),
            Ordering::Less
        );
        let v = |version: &str| Mod {
            version: version.into(),
            ..Mod::default()
        };
        assert_eq!(
            Column::Version.compare(&v("1.10"), &v("1.9"), false),
            Ordering::Greater
        );
        assert_eq!(
            Column::Version.compare(&v(""), &v("1.9"), true),
            Ordering::Greater
        );
    }

    #[test]
    fn unknown_last_both_ways() {
        let known = Mod {
            name: "a".into(),
            size_bytes: Some(5),
            file_details_loaded: true,
            ..Mod::default()
        };
        let unknown = Mod {
            name: "b".into(),
            ..Mod::default()
        };
        assert_eq!(
            Column::Size.compare(&known, &unknown, false),
            Ordering::Less
        );
        assert_eq!(Column::Size.compare(&known, &unknown, true), Ordering::Less);
        let small = Mod {
            name: "c".into(),
            size_bytes: Some(1),
            file_details_loaded: true,
            ..Mod::default()
        };
        assert_eq!(
            Column::Size.compare(&known, &small, false),
            Ordering::Greater
        );
        assert_eq!(Column::Size.compare(&known, &small, true), Ordering::Less);
    }

    #[test]
    fn workshop_ids_sort_numerically() {
        let id = |id: &str| Mod {
            workshop_id: id.into(),
            source: WORKSHOP.into(),
            ..Mod::default()
        };
        assert_eq!(
            Column::WorkshopId.compare(&id("9"), &id("10"), false),
            Ordering::Less
        );
        assert_eq!(
            Column::WorkshopId.compare(&id(""), &id("10"), true),
            Ordering::Greater
        );
        assert_eq!(Column::WorkshopId.text(&id("")), "—");
        assert_eq!(Column::WorkshopId.text(&id("10")), "10");
    }

    #[test]
    fn timestamps_share_one_source_for_text_and_order() {
        let date = |s: &str| Some(s.parse::<DateTime<Utc>>().unwrap());
        let workshop = Mod {
            name: "w".into(),
            source: WORKSHOP.into(),
            workshop_updated_utc: date("2026-01-02T00:00:00Z"),
            // A file date never replaces Steam's date for Workshop mods.
            last_updated_utc: date("2030-01-01T00:00:00Z"),
            file_details_loaded: true,
            ..Mod::default()
        };
        let scanning = Mod {
            name: "l".into(),
            last_updated_utc: date("2020-01-01T00:00:00Z"),
            ..Mod::default()
        };
        let local = Mod {
            file_details_loaded: true,
            ..scanning.clone()
        };
        assert_eq!(updated(&workshop), date("2026-01-02T00:00:00Z"));
        assert_eq!(Column::Updated.text(&scanning), "Scanning…");
        assert_eq!(updated(&scanning), None);
        assert_eq!(
            Column::Updated.compare(&local, &workshop, false),
            Ordering::Less
        );
        assert_eq!(
            Column::Updated.compare(&scanning, &workshop, true),
            Ordering::Greater
        );
        let partial = Mod {
            size_bytes: Some(2048),
            size_partial: true,
            ..local.clone()
        };
        assert_eq!(Column::Size.text(&partial), "≥ 2 KiB");
    }

    #[test]
    fn blank_mod_types_sort_last() {
        let typed = |name: &str, kind: &str| Mod {
            name: name.into(),
            mod_type: kind.into(),
            ..Mod::default()
        };
        let (blank, utility, zulu) = (typed("a", ""), typed("b", "Utility"), typed("c", "Zulu"));
        for descending in [false, true] {
            assert_eq!(
                Column::ModType.compare(&utility, &blank, descending),
                Ordering::Less
            );
            assert_eq!(
                Column::ModType.compare(&zulu, &blank, descending),
                Ordering::Less
            );
        }
        // "Unspecified" would have sorted between Utility and Zulu.
        assert_eq!(
            Column::ModType.compare(&utility, &zulu, false),
            Ordering::Less
        );
        assert_eq!(
            Column::ModType.compare(&utility, &zulu, true),
            Ordering::Greater
        );
        // Ties fall back to the name.
        assert_eq!(
            Column::ModType.compare(&typed("a", ""), &typed("b", ""), true),
            Ordering::Less
        );
        assert_eq!(mod_type_text(&blank), "Unspecified");
    }

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> (Scratch, Catalog, Organization) {
        let dir = std::env::temp_dir().join(format!("emm-proj-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = |name: &str, path: &str, game: &str| Mod {
            name: name.into(),
            path: path.into(),
            game: game.into(),
            ..Mod::default()
        };
        let mut catalog = Catalog::new(ListingOverrides::load(dir.join("listings.json")).unwrap());
        catalog.replace(
            ScanResult {
                mods: vec![
                    m("Charlie", r"C:\m\c", FOC),
                    m("Alpha", r"C:\m\a", FOC),
                    m("Bravo", r"C:\m\b", FOC),
                    m("Empire only", r"C:\m\e", EAW),
                ],
                warnings: Vec::new(),
            },
            &WorkshopNames::load(dir.join("workshop-names.json")),
        );
        let org = Organization::load(dir.join("organization.json")).unwrap();
        (Scratch(dir), catalog, org)
    }

    fn names(catalog: &Catalog, projection: &Projection) -> Vec<String> {
        projection
            .rows
            .iter()
            .map(|r| match r {
                Row::Category { name, count, .. } => format!("[{name} {count}]"),
                Row::Mod(i) => catalog.entries()[*i].name.clone(),
            })
            .collect()
    }

    #[test]
    fn rows_follow_categories_search_and_collapse() {
        let (_dir, catalog, mut org) = fixture();
        let none = HashSet::new();
        let view = View {
            game: FOC,
            search: "",
            sort: None,
            collapsed: &none,
        };
        let all = project(&catalog, &org, &view);
        assert_eq!(all.found, 3, "edition filter");
        assert_eq!(
            names(&catalog, &all),
            [
                "[Main Mods 0]",
                "[Submods 0]",
                "[Utilities 0]",
                "[Uncategorized 3]",
                "Alpha",
                "Bravo",
                "Charlie"
            ]
        );
        let main = org.categories[0].id.clone();
        org.move_mods(
            &[r"C:\m\c".into(), r"C:\m\a".into()],
            &main,
            None,
            false,
            catalog.entries(),
        )
        .unwrap();
        let moved = project(&catalog, &org, &view);
        assert_eq!(
            names(&catalog, &moved)[..3],
            ["[Main Mods 2]", "Charlie", "Alpha"],
            "saved order"
        );
        // Searching hides empty categories; collapsed headers keep their count.
        let collapsed: HashSet<String> = [main.clone()].into();
        let search = View {
            search: " ALP ",
            collapsed: &collapsed,
            ..view.clone()
        };
        let found = project(&catalog, &org, &search);
        assert_eq!(found.found, 1);
        assert_eq!(names(&catalog, &found), ["[Main Mods 1]"]);
        assert!(matches!(
            found.rows[0],
            Row::Category {
                collapsed: true,
                ..
            }
        ));
        // A column sort replaces the saved order within each category.
        let sorted = View {
            sort: Some((Column::Name, false)),
            ..view.clone()
        };
        assert_eq!(
            names(&catalog, &project(&catalog, &org, &sorted))[..3],
            ["[Main Mods 2]", "Alpha", "Charlie"]
        );
        assert_eq!(
            moved.rows[1].key(catalog.entries()),
            RowKey::Mod(ModKey::new(r"C:\m\c")),
            "selection uses the stable path key"
        );
        assert!(org.categories.iter().any(|c| c.id == UNCATEGORIZED));
    }

    #[test]
    fn cache_reuses_rows_until_an_input_changes() {
        let (_dir, mut catalog, mut org) = fixture();
        let mut cache = RowCache::default();
        let mut collapsed = HashSet::new();
        let get = |cache: &mut RowCache,
                   catalog: &Catalog,
                   org: &Organization,
                   collapsed: &HashSet<String>,
                   search: &str| {
            cache.get(
                catalog,
                org,
                &View {
                    game: FOC,
                    search,
                    sort: None,
                    collapsed,
                },
            )
        };
        let first = get(&mut cache, &catalog, &org, &collapsed, "");
        let again = get(&mut cache, &catalog, &org, &collapsed, "");
        assert!(Rc::ptr_eq(&first, &again));
        assert_eq!(cache.builds(), 1, "unchanged inputs reuse the projection");
        get(&mut cache, &catalog, &org, &collapsed, "a");
        assert_eq!(cache.builds(), 2, "search");
        collapsed.insert(UNCATEGORIZED.to_string());
        get(&mut cache, &catalog, &org, &collapsed, "a");
        assert_eq!(cache.builds(), 3, "collapse");
        let main = org.categories[0].id.clone();
        org.move_mods(&[r"C:\m\b".into()], &main, None, false, catalog.entries())
            .unwrap();
        get(&mut cache, &catalog, &org, &collapsed, "a");
        assert_eq!(cache.builds(), 4, "category order");
        catalog
            .set_override(
                r"C:\m\a",
                Some(crate::model::ListingDetails {
                    name: "Aardvark".into(),
                    ..Default::default()
                }),
            )
            .unwrap();
        let renamed = get(&mut cache, &catalog, &org, &collapsed, "a");
        assert_eq!(cache.builds(), 5, "catalog revision");
        assert_eq!(renamed.found, 3);
    }

    /// The per-frame row building this module replaced: a formatted search string
    /// per mod and a category lookup per mod and category on every repaint.
    fn previous_rows(catalog: &Catalog, org: &Organization, query: &str) -> usize {
        let query = query.trim().to_lowercase();
        let found: Vec<&Mod> = catalog
            .entries()
            .iter()
            .filter(|m| {
                m.game == FOC
                    && format!(
                        "{} {} {} {} {}",
                        m.name, m.version, m.workshop_id, m.path, m.mod_type
                    )
                    .to_lowercase()
                    .contains(&query)
            })
            .collect();
        let index: std::collections::HashMap<String, usize> = catalog
            .entries()
            .iter()
            .enumerate()
            .map(|(i, m)| (m.path.to_lowercase(), i))
            .collect();
        let mut rows = 0;
        for category in &org.categories {
            let members = org.ordered_mods(&category.id, &found);
            rows += 1 + members
                .iter()
                .filter(|m| index.contains_key(&m.path.to_lowercase()))
                .count();
        }
        rows
    }

    /// `cargo test --release projection_timing -- --ignored --nocapture`
    #[test]
    #[ignore = "timing report"]
    fn projection_timing() {
        let dir = std::env::temp_dir().join(format!("emm-time-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mods: Vec<Mod> = (0..1500)
            .map(|i| Mod {
                name: format!("Mod {i:04} Fleet"),
                path: format!(r"C:\Steam\workshop\content\32470\{}", 100000 + i),
                workshop_id: (100000 + i).to_string(),
                source: WORKSHOP.into(),
                game: FOC.into(),
                version: format!("1.{i}"),
                ..Mod::default()
            })
            .collect();
        let mut catalog = Catalog::new(ListingOverrides::load(dir.join("l.json")).unwrap());
        catalog.replace(
            ScanResult {
                mods: mods.clone(),
                warnings: Vec::new(),
            },
            &WorkshopNames::load(dir.join("w.json")),
        );
        let mut org = Organization::load(dir.join("o.json")).unwrap();
        // A third of the mods placed explicitly across the named categories.
        for (n, chunk) in mods[..500].chunks(167).enumerate() {
            let id = org.categories[n].id.clone();
            let paths: Vec<String> = chunk.iter().map(|m| m.path.clone()).collect();
            org.move_mods(&paths, &id, None, false, catalog.entries())
                .unwrap();
        }
        let none = HashSet::new();
        let view = View {
            game: FOC,
            search: "",
            sort: None,
            collapsed: &none,
        };
        let runs = 50;
        let time = |f: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            for _ in 0..runs {
                f();
            }
            start.elapsed().as_secs_f64() * 1000.0 / runs as f64
        };
        let previous = time(&mut || {
            std::hint::black_box(previous_rows(&catalog, &org, ""));
        });
        let fresh = time(&mut || {
            std::hint::black_box(project(&catalog, &org, &view));
        });
        let mut cache = RowCache::default();
        let cached = time(&mut || {
            std::hint::black_box(cache.get(&catalog, &org, &view));
        });
        assert_eq!(
            previous_rows(&catalog, &org, ""),
            project(&catalog, &org, &view).rows.len()
        );
        println!(
            "1500 mods: previous per-frame rows {previous:.3} ms, projection {fresh:.3} ms, unchanged cached {cached:.4} ms"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
