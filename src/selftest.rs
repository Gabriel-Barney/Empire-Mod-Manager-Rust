//! `--self-test`: end-to-end checks of scanning, presets, launch arguments and
//! custom listings against temporary fixtures. Never starts the game.

use crate::launcher;
use crate::library;
use crate::model::{self, AppState, ListingDetails, ListingOverrides, Mod, Preset, Settings};
use crate::organization::Organization;
use crate::util;
use crate::workshop::WorkshopNames;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub fn run() -> i32 {
    let mut results = Vec::new();
    let outcome = checks(&mut results);
    if let Err(e) = &outcome {
        results.push(format!("FAIL: {e}"));
    }
    let _ = fs::write(
        util::base_dir().join("self-test-results.txt"),
        results.join("\n") + "\n",
    );
    if outcome.is_ok() { 0 } else { 1 }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn checks(results: &mut Vec<String>) -> Result<(), String> {
    let mut check = |condition: bool, name: &str| -> Result<(), String> {
        if condition {
            results.push(format!("PASS: {name}"));
            Ok(())
        } else {
            Err(name.to_string())
        }
    };
    let folder: PathBuf =
        std::env::temp_dir().join(format!("EmpireModManager-selftest-{}", util::new_id()));
    let game = folder.join("Game");
    let workshop = folder.join("workshop").join("content").join("32470");
    write(&game.join("corruption").join("StarWarsG.exe"), "");
    write(&game.join("GameData").join("StarWarsG.exe"), "");
    let local = game
        .join("corruption")
        .join("Mods")
        .join("Submod with spaces");
    write(
        &local.join("Data").join("XML").join("a.xml"),
        &"x".repeat(1024),
    );
    write(&local.join("Data").join("b.txt"), &"y".repeat(1024));
    write(
        &game
            .join("GameData")
            .join("Mods")
            .join("Classic")
            .join("Data")
            .join("x.txt"),
        "x",
    );
    let main = workshop.join("123456");
    write(&main.join("Data").join("x.txt"), "x");
    write(
        &main.join("modinfo.json"),
        "{ \"name\": \"Main mod\", \"version\": \"2.0\", // comment\n \"summary\": \"Base\", }",
    );
    let broken = workshop.join("777");
    write(&broken.join("Data").join("x.txt"), "x");
    write(&broken.join("modinfo.json"), "{ not json");
    fs::create_dir_all(workshop.join("888")).unwrap(); // no Data folder
    fs::create_dir_all(workshop.join("not-an-id").join("Data")).unwrap();

    let workshop_text = workshop.to_string_lossy().to_string();
    let settings = Settings {
        game_root: game.to_string_lossy().into(),
        workshop_roots: vec![workshop_text.clone(), workshop_text.to_uppercase()],
    };
    let scan = library::scan(&settings);
    check(
        scan.mods.len() == 4,
        "Scan both games and Workshop; deduplicate roots and skip incomplete mods",
    )?;
    check(
        scan.warnings.iter().any(|w| w.contains("metadata")),
        "Malformed metadata is reported without breaking scan",
    )?;
    check(
        scan.warnings.iter().any(|w| w.contains("888")),
        "Mods without a Data folder are reported",
    )?;
    let details = library::read_file_details(&local.to_string_lossy(), &AtomicBool::new(false));
    check(
        details.size_bytes == Some(2048) && details.updated_utc.is_some(),
        "Installed size and date include nested mod files",
    )?;
    check(
        library::read_file_details(
            &folder.join("missing").to_string_lossy(),
            &AtomicBool::new(false),
        )
        .size_bytes
        .is_none(),
        "Missing file details are unavailable rather than zero",
    )?;
    let find = |mods: &[Mod], name: &str| mods.iter().find(|m| m.name == name).cloned();
    let main_mod = find(&scan.mods, "Main mod").ok_or("Read mod metadata")?;
    check(
        main_mod.version == "2.0" && main_mod.summary == "Base",
        "Read mod metadata",
    )?;
    let sub_mod = find(&scan.mods, "Submod with spaces").ok_or("Local mod found")?;

    let preset = Preset {
        name: "Test fleet".into(),
        game: model::FOC.into(),
        mods: vec![sub_mod.clone(), main_mod.clone()],
    };
    let plan = launcher::build(&settings, &preset)?;
    check(
        plan.arguments == ["MODPATH=Mods\\Submod with spaces", "STEAMMOD=123456"],
        "Preserve local submod / Workshop base order",
    )?;
    check(
        plan.working_directory == util::full_path(&game.join("corruption").to_string_lossy()),
        "Set FoC working directory",
    )?;
    check(
        plan.preview()
            .contains("\"MODPATH=Mods\\Submod with spaces\""),
        "Preview quotes arguments containing spaces",
    )?;
    check(
        launcher::build(&settings, &Preset::default())?
            .arguments
            .is_empty(),
        "Empty preset launches vanilla",
    )?;
    let classic = scan
        .mods
        .iter()
        .find(|m| m.game == model::EAW)
        .cloned()
        .ok_or("EaW mod found")?;
    let wrong = Preset {
        mods: vec![classic.clone()],
        ..Preset::default()
    };
    check(
        launcher::build(&settings, &wrong).is_err(),
        "Reject mods from the other game edition",
    )?;
    let missing = Preset {
        mods: vec![Mod {
            path: folder.join("gone").to_string_lossy().into(),
            name: "Gone".into(),
            ..Mod::default()
        }],
        ..Preset::default()
    };
    check(
        launcher::build(&settings, &missing).is_err_and(|e| e.contains("Missing mod")),
        "Missing mods block launch",
    )?;
    let duplicate = Preset {
        mods: vec![sub_mod.clone(), sub_mod.clone()],
        ..Preset::default()
    };
    check(
        launcher::build(&settings, &duplicate).is_err_and(|e| e.contains("Duplicate")),
        "Duplicate mods block launch",
    )?;
    check(
        launcher::build(&Settings::default(), &preset).is_err(),
        "Missing game folder is reported",
    )?;

    let data = folder.join("data");
    let path = data.join("presets.json");
    let mut state = AppState {
        settings: settings.clone(),
        presets: vec![preset.clone()],
        selected_preset: 0,
    };
    model::save_state(&state, &path).map_err(|e| e.to_string())?;
    state.presets[0].name = "Renamed".into();
    model::save_state(&state, &path).map_err(|e| e.to_string())?;
    let loaded = model::load_state(&path)?;
    check(
        loaded.presets[0].name == "Renamed" && loaded.presets[0].mods[0].path == sub_mod.path,
        "Persist preset name, paths, and order",
    )?;
    let backup = model::load_state(&PathBuf::from(format!("{}.bak", path.display())))?;
    check(
        backup.presets[0].name == "Test fleet",
        "Retain previous save as backup",
    )?;
    write(&data.join("corrupt.json"), "{ \"Presets\": [ null ] }");
    check(
        model::load_state(&data.join("corrupt.json")).is_err(),
        "Corrupt preset files are reported, never replaced",
    )?;

    // Workshop names from the cache override local metadata; custom listings win over both.
    write(
        &data.join("workshop-names.json"),
        r#"{"123456":{"Title":"Steam fleet title","CheckedAt":"2026-01-01T00:00:00+00:00","ReleasedAt":"2026-01-02T12:00:00+00:00","ReleaseChecked":true}}"#,
    );
    let names = WorkshopNames::load(data.join("workshop-names.json"));
    let mut library_mods = library::scan(&settings).mods;
    names.apply(&mut library_mods);
    check(
        find(&library_mods, "Steam fleet title").is_some_and(|m| m.workshop_updated_utc.is_some()),
        "Cached Workshop titles and dates apply",
    )?;
    let mut listings = ListingOverrides::load(data.join("listings.json"))?;
    listings.set(
        &main.to_string_lossy(),
        Some(ListingDetails {
            name: " My custom fleet ".into(),
            version: "".into(),
            mod_type: "Main mod".into(),
        }),
    )?;
    let mut presets = loaded.presets.clone();
    listings.refresh(&mut library_mods, &mut presets);
    check(
        find(&library_mods, "My custom fleet")
            .is_some_and(|m| m.version.is_empty() && m.mod_type == "Main mod")
            && presets[0].mods[1].name == "My custom fleet",
        "Custom listings apply to the library and existing presets",
    )?;
    let reloaded = ListingOverrides::load(data.join("listings.json"))?;
    check(
        reloaded
            .get(&main.to_string_lossy().to_uppercase())
            .is_some(),
        "Custom listings survive restart, matched case-insensitively",
    )?;
    check(
        launcher::build(&settings, &presets[0])?.arguments == plan.arguments,
        "Editing labels preserves launch arguments and order",
    )?;
    check(
        util::read_text(&main.join("modinfo.json"))
            .unwrap_or_default()
            .contains("Main mod"),
        "Custom labels leave installed metadata unchanged",
    )?;
    listings.set(&main.to_string_lossy(), None)?;
    let mut rescanned = library::scan(&settings).mods;
    listings.refresh(&mut rescanned, &mut presets);
    check(
        presets[0].mods[1].name == "Main mod" && presets[0].mods[1].version == "2.0",
        "Reset restores detected metadata in existing presets",
    )?;

    let mut org = Organization::load(data.join("organization.json"))?;
    org.remember(&rescanned);
    let first = org.categories[0].id.clone();
    org.move_mods(std::slice::from_ref(&sub_mod.path), &first, None, false)?;
    let org = Organization::load(data.join("organization.json"))?;
    check(
        org.category_of(&sub_mod.path.to_uppercase()) == first,
        "Library organization persists",
    )?;

    let _ = fs::remove_dir_all(&folder);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn self_test_passes() {
        let mut results = Vec::new();
        let outcome = super::checks(&mut results);
        assert!(outcome.is_ok(), "{outcome:?}\n{}", results.join("\n"));
    }
}
