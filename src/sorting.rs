//! Library column sorting. Unknown values always sort last.

use crate::model::Mod;
use crate::util::cmp_ignore_case;
use chrono::{DateTime, Utc};
use std::cmp::Ordering;

pub const COLUMN_NAMES: [&str; 7] = [
    "Mod",
    "Source",
    "Version",
    "Workshop ID",
    "Last updated",
    "Size",
    "Mod type",
];

pub fn updated(m: &Mod) -> Option<DateTime<Utc>> {
    if m.is_workshop() {
        m.workshop_updated_utc
    } else if m.file_details_loaded {
        m.last_updated_utc
    } else {
        None
    }
}

pub fn mod_type_text(m: &Mod) -> &str {
    if m.mod_type.is_empty() {
        "Unspecified"
    } else {
        &m.mod_type
    }
}

pub fn compare(left: &Mod, right: &Mod, column: usize, descending: bool) -> Ordering {
    let direction = |o: Ordering| if descending { o.reverse() } else { o };
    fn option<T: Ord>(
        a: Option<T>,
        b: Option<T>,
        direction: impl Fn(Ordering) -> Ordering,
    ) -> Ordering {
        match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => direction(a.cmp(&b)),
        }
    }
    let text = |a: &str, b: &str, natural: bool| match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => direction(if natural {
            natural_compare(a, b)
        } else {
            cmp_ignore_case(a, b)
        }),
    };
    let result = match column {
        0 => text(&left.name, &right.name, false),
        1 => text(&left.source, &right.source, false),
        2 => text(&left.version, &right.version, true),
        3 => option(
            left.workshop_id.parse::<u64>().ok(),
            right.workshop_id.parse::<u64>().ok(),
            direction,
        ),
        4 => option(updated(left), updated(right), direction),
        5 => option(
            left.size_bytes.filter(|_| left.file_details_loaded),
            right.size_bytes.filter(|_| right.file_details_loaded),
            direction,
        ),
        6 => text(mod_type_text(left), mod_type_text(right), false),
        _ => Ordering::Equal,
    };
    result.then_with(|| cmp_ignore_case(&left.name, &right.name))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_versions() {
        assert_eq!(natural_compare("1.10", "1.9"), Ordering::Greater);
        assert_eq!(natural_compare("v2", "V10"), Ordering::Less);
        assert_eq!(natural_compare("1.02", "1.2"), Ordering::Equal);
        assert_eq!(
            natural_compare("99999999999999999999999", "100000000000000000000000"),
            Ordering::Less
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
        assert_eq!(compare(&known, &unknown, 5, false), Ordering::Less);
        assert_eq!(compare(&known, &unknown, 5, true), Ordering::Less);
        let small = Mod {
            name: "c".into(),
            size_bytes: Some(1),
            file_details_loaded: true,
            ..Mod::default()
        };
        assert_eq!(compare(&known, &small, 5, false), Ordering::Greater);
        assert_eq!(compare(&known, &small, 5, true), Ordering::Less);
    }
}
