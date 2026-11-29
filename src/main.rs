//! Empire Mod Manager: a portable mod and preset manager for
//! Star Wars: Empire at War and Forces of Corruption.

#![cfg_attr(not(test), windows_subsystem = "windows")]
// Unsafe code is confined to the documented Win32 wrappers in `platform`.
#![deny(unsafe_code)]

mod catalog;
mod game;
mod launcher;
mod library;
mod model;
mod organization;
mod platform;
mod prefs;
mod projection;
mod selftest;
mod storage;
mod ui;
mod updater;
mod util;
mod workshop;
mod workspace;

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let interactive = args.is_empty();
    let storage = storage::Storage::from_environment();
    let code = match run(&args, &storage) {
        Ok(code) => code,
        Err(message) => {
            if interactive || args.first().is_some_and(|a| a == "--updated") {
                platform::message_box("Empire Mod Manager", &message, true);
            } else {
                let _ = std::fs::write(storage.report("error.log"), &message);
            }
            1
        }
    };
    std::process::exit(code);
}

fn run(args: &[String], storage: &storage::Storage) -> Result<i32, String> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if args.len() == 2 && args[0] == "--apply-update" {
        return Ok(updater::run_installer(&args[1]));
    }
    if args.len() == 2 && args[0] == "--updated" {
        updater::cleanup_after_restart(args[1].clone());
    }
    if has("--version") {
        println!("{}", updater::current_version());
        return Ok(0);
    }
    if has("--self-test") {
        return Ok(selftest::run(storage));
    }
    if has("--scan") {
        let report = library::scan(&model::Settings::detect());
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(storage.report("scan-report.json"), text).map_err(|e| e.to_string())?;
        return Ok(0);
    }
    if has("--refresh-workshop") {
        let state = model::load_state(&storage.presets())?;
        let mut report = library::scan(&state.settings);
        let names = workshop::WorkshopNames::load(storage.workshop_cache());
        let ids: Vec<String> = report
            .mods
            .iter()
            .filter(|m| m.is_workshop())
            .map(|m| m.workshop_id.clone())
            .collect();
        let warning = names.refresh(&ids);
        names.apply(&mut report.mods);
        let text = serde_json::to_string_pretty(
            &serde_json::json!({ "Mods": report.mods, "Warning": warning }),
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(storage.report("workshop-lookup-report.json"), text)
            .map_err(|e| e.to_string())?;
        return Ok(if warning.is_none() { 0 } else { 1 });
    }
    let smoke = if has("--smoke-test") {
        Some(storage.report("ui-preview.png"))
    } else {
        None
    };
    ui::run(smoke.as_deref().map(Path::to_path_buf), storage.clone())
}
