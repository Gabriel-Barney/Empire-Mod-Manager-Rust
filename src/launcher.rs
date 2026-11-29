//! Building and starting the game command for a preset.

use crate::model::{EAW, FOC, Preset, Settings};
use crate::util::{self, full_path};
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchPlan {
    pub executable: String,
    pub working_directory: String,
    pub arguments: Vec<String>,
}

impl LaunchPlan {
    pub fn preview(&self) -> String {
        let mut text = format!("\"{}\"", self.executable);
        for arg in &self.arguments {
            text.push(' ');
            if arg.contains(' ') {
                text.push('"');
                text.push_str(arg);
                text.push('"');
            } else {
                text.push_str(arg);
            }
        }
        text
    }

    /// Arguments are passed individually so paths with spaces stay intact.
    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(&self.arguments)
            .current_dir(&self.working_directory);
        command
    }
}

pub fn build(settings: &Settings, preset: &Preset) -> Result<LaunchPlan, String> {
    if settings.game_root.trim().is_empty() {
        return Err("Choose your game installation in Folders first.".into());
    }
    if preset.game != FOC && preset.game != EAW {
        return Err("Unknown game edition.".into());
    }
    let folder = if preset.game == FOC {
        "corruption"
    } else {
        "GameData"
    };
    let working = full_path(
        &Path::new(&settings.game_root)
            .join(folder)
            .to_string_lossy(),
    );
    let executable = Path::new(&working)
        .join("StarWarsG.exe")
        .to_string_lossy()
        .to_string();
    if !Path::new(&executable).is_file() {
        return Err(format!("Game executable not found: {executable}"));
    }
    let mut args = Vec::new();
    let mut seen = HashSet::new();
    for m in &preset.mods {
        if !m.installed() {
            return Err(format!(
                "Missing mod: {}\n{}\nRestore the mod or remove it from this preset.",
                m.name, m.path
            ));
        }
        if m.game != preset.game {
            return Err(format!(
                "{} belongs to {}, but this preset targets {}.",
                m.name, m.game, preset.game
            ));
        }
        if !seen.insert(util::path_key(&m.path)) {
            return Err(format!("Duplicate mod: {}", m.name));
        }
        if m.is_workshop() {
            if !util::is_digits(&m.workshop_id) {
                return Err("Invalid Workshop ID.".into());
            }
            args.push(format!("STEAMMOD={}", m.workshop_id));
        } else {
            args.push(format!(
                "MODPATH={}",
                util::relative_path(&working, &m.path)
            ));
        }
    }
    Ok(LaunchPlan {
        executable,
        working_directory: working,
        arguments: args,
    })
}
