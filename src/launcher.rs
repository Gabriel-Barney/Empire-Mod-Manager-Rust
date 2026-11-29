//! Building and starting the game command for a preset.

use crate::game::{self, GameEdition};
use crate::model::{Preset, Settings};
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

    /// A PowerShell command that starts the game from its working directory.
    /// Every path and argument is a single-quoted literal, so spaces, quotes and
    /// shell punctuation are passed through unchanged.
    pub fn powershell(&self) -> String {
        let mut text = format!(
            "Set-Location -LiteralPath {}; & {}",
            powershell_literal(&self.working_directory),
            powershell_literal(&self.executable)
        );
        for arg in &self.arguments {
            text.push(' ');
            text.push_str(&powershell_literal(arg));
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

/// A PowerShell single-quoted string: only the quote itself needs escaping.
/// PowerShell also treats typographic single quotes as quotes, so they are
/// doubled the same way.
pub fn powershell_literal(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted.push('\'');
    quoted
}

/// Checking for and starting the game process.
pub trait ProcessRunner {
    fn game_running(&self) -> bool;
    fn start(&mut self, plan: &LaunchPlan) -> Result<(), String>;
}

/// The real Windows processes.
pub struct SystemProcesses;

impl ProcessRunner for SystemProcesses {
    fn game_running(&self) -> bool {
        crate::platform::process_running(game::EXECUTABLE)
    }

    fn start(&mut self, plan: &LaunchPlan) -> Result<(), String> {
        plan.command()
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("The game process could not be started: {e}"))
    }
}

pub fn build(settings: &Settings, preset: &Preset) -> Result<LaunchPlan, String> {
    if settings.game_root.trim().is_empty() {
        return Err("Choose your game installation in Folders first.".into());
    }
    let Some(edition) = GameEdition::parse(&preset.game) else {
        return Err("Unknown game edition.".into());
    };
    let working = full_path(
        &edition
            .directory(Path::new(&settings.game_root))
            .to_string_lossy(),
    );
    let executable = Path::new(&working)
        .join(game::EXECUTABLE)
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
        if !seen.insert(util::ModKey::new(&m.path)) {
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

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Records launches instead of starting processes.
    #[derive(Default)]
    pub struct Recorder {
        pub running: bool,
        pub fail: Option<String>,
        pub started: Vec<LaunchPlan>,
    }

    impl ProcessRunner for Recorder {
        fn game_running(&self) -> bool {
            self.running
        }

        fn start(&mut self, plan: &LaunchPlan) -> Result<(), String> {
            if let Some(e) = &self.fail {
                return Err(e.clone());
            }
            self.started.push(plan.clone());
            Ok(())
        }
    }

    #[test]
    fn powershell_literals() {
        assert_eq!(powershell_literal("plain"), "'plain'");
        assert_eq!(powershell_literal("it's"), "'it''s'");
        assert_eq!(powershell_literal("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
        assert_eq!(powershell_literal("$x `y` ; & | (z)"), "'$x `y` ; & | (z)'");
    }

    /// Paste the copied command into PowerShell with an inert recorder in place of
    /// the game, and check the recorder saw the same directory and arguments.
    #[test]
    fn copied_command_round_trips_through_powershell() {
        let dir = std::env::temp_dir().join(format!("emm-ps-{}", util::new_id()));
        let working = dir.join("Game's [dir] $HOME; & (x)");
        std::fs::create_dir_all(&working).unwrap();
        let output = dir.join("recorded.txt");
        let recorder = dir.join("it's a recorder.ps1");
        std::fs::write(
            &recorder,
            format!(
                "$lines = @((Get-Location).ProviderPath) + $args\n[IO.File]::WriteAllLines({}, [string[]]$lines)\n",
                powershell_literal(&output.to_string_lossy())
            ),
        )
        .unwrap();
        let arguments = vec![
            r#"MODPATH=Mods\My Mod's "best" `edition` $env:TEMP; exit"#.to_string(),
            "STEAMMOD=123456".to_string(),
            "MODPATH=..\\GameData\\Mods\\a&b|c(d)%PATH%\u{2019}".to_string(),
        ];
        let plan = LaunchPlan {
            executable: recorder.to_string_lossy().into(),
            working_directory: working.to_string_lossy().into(),
            arguments: arguments.clone(),
        };
        let script = dir.join("pasted.ps1");
        // A byte-order mark keeps Windows PowerShell 5.1 reading the script as UTF-8.
        std::fs::write(&script, format!("\u{feff}{}\n", plan.powershell())).unwrap();
        let status = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script)
            .status()
            .expect("run powershell.exe");
        assert!(status.success());
        let recorded = std::fs::read_to_string(&output).unwrap();
        let recorded: Vec<&str> = recorded.lines().collect();
        // Compare the folders, not their spellings: TEMP may be an 8.3 short path
        // (CI runners use C:\Users\RUNNER~1) while PowerShell reports the long one.
        assert_eq!(
            std::fs::canonicalize(recorded[0]).unwrap(),
            std::fs::canonicalize(&working).unwrap(),
            "{} vs {}",
            recorded[0],
            working.display()
        );
        assert_eq!(
            &recorded[1..],
            arguments.iter().map(String::as_str).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
