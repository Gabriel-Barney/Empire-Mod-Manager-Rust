//! The game installation: editions, mod sources, the folder layout, and finding
//! the installation and Workshop folders through Steam.
//!
//! Editions and sources are stored as the original strings (`FoC`, `EaW`,
//! `Local`, `Workshop`) so existing files keep their meaning. A stored value that
//! is not one of them parses to `None` and is reported where it matters (for
//! example "Unknown game edition." when launching) instead of being rewritten.

use crate::model::Settings;
use crate::util::ModKey;
use std::path::{Path, PathBuf};

pub const FOC: &str = "FoC";
pub const EAW: &str = "EaW";
pub const LOCAL: &str = "Local";
pub const WORKSHOP: &str = "Workshop";

/// The game executable in each edition's folder.
pub const EXECUTABLE: &str = "StarWarsG.exe";
/// Steam's application ID for Star Wars: Empire at War (both editions).
pub const STEAM_APP_ID: u32 = 32470;
/// The installation folder name under `steamapps/common`.
const STEAM_FOLDER: &str = "Star Wars Empire at War";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameEdition {
    ForcesOfCorruption,
    EmpireAtWar,
}

impl GameEdition {
    pub const ALL: [GameEdition; 2] = [GameEdition::ForcesOfCorruption, GameEdition::EmpireAtWar];

    /// The stored code; anything else is unknown.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    pub fn code(self) -> &'static str {
        match self {
            GameEdition::ForcesOfCorruption => FOC,
            GameEdition::EmpireAtWar => EAW,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GameEdition::ForcesOfCorruption => "Forces of Corruption",
            GameEdition::EmpireAtWar => "Empire at War",
        }
    }

    /// The compact label used in the saved-preset list.
    pub fn short_label(self) -> &'static str {
        match self {
            GameEdition::ForcesOfCorruption => "FoC",
            GameEdition::EmpireAtWar => "Empire at War",
        }
    }

    /// The edition's folder below the game root.
    pub fn folder(self) -> &'static str {
        match self {
            GameEdition::ForcesOfCorruption => "corruption",
            GameEdition::EmpireAtWar => "GameData",
        }
    }

    pub fn directory(self, root: &Path) -> PathBuf {
        root.join(self.folder())
    }

    pub fn executable(self, root: &Path) -> PathBuf {
        self.directory(root).join(EXECUTABLE)
    }

    /// Where local mods for this edition are installed.
    pub fn mods_folder(self, root: &Path) -> PathBuf {
        self.directory(root).join("Mods")
    }

    pub fn installed(self, root: &Path) -> bool {
        self.executable(root).is_file()
    }
}

/// Label for a stored edition code, keeping unknown codes visible.
pub fn edition_label(code: &str) -> &str {
    match GameEdition::parse(code) {
        Some(edition) => edition.label(),
        None => code,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModSource {
    Local,
    Workshop,
}

impl ModSource {
    #[cfg(test)]
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            LOCAL => Some(ModSource::Local),
            WORKSHOP => Some(ModSource::Workshop),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            ModSource::Local => LOCAL,
            ModSource::Workshop => WORKSHOP,
        }
    }
}

/// Workshop items for app 32470 are Forces of Corruption mods.
pub const WORKSHOP_EDITION: GameEdition = GameEdition::ForcesOfCorruption;

/// A game root must contain at least one edition with its executable.
pub fn valid_root(root: &Path) -> bool {
    !root.as_os_str().is_empty() && GameEdition::ALL.iter().any(|e| e.installed(root))
}

/// What Steam discovery reads from the machine.
pub trait SteamInputs {
    /// Steam's installation folder from the registry.
    fn steam_path(&self) -> Option<String>;
    /// Fixed drive roots such as `C:\`.
    fn fixed_drives(&self) -> Vec<String>;
    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
}

/// The registry and drives of this machine.
pub struct SystemSteam;

impl SteamInputs for SystemSteam {
    fn steam_path(&self) -> Option<String> {
        crate::platform::steam_path()
    }
    fn fixed_drives(&self) -> Vec<String> {
        crate::platform::fixed_drives()
    }
}

/// Find the game and Workshop folders: Steam's own library first, then the
/// libraries in `libraryfolders.vdf`, then `SteamLibrary` on each fixed drive.
/// The first library with the game provides the game root; every library's
/// Workshop folder for app 32470 is used. Duplicate libraries count once.
pub fn detect(inputs: &dyn SteamInputs) -> Settings {
    let mut libraries: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut add = |path: String| {
        if !path.trim().is_empty() && seen.insert(ModKey::new(&path)) {
            libraries.push(path);
        }
    };
    if let Some(steam) = inputs.steam_path() {
        add(steam.clone());
        let vdf = Path::new(&steam)
            .join("steamapps")
            .join("libraryfolders.vdf");
        if let Some(text) = inputs.read(&vdf) {
            for path in parse_library_folders(&text) {
                add(path);
            }
        }
    }
    for drive in inputs.fixed_drives() {
        let candidate = Path::new(&drive).join("SteamLibrary");
        if candidate.is_dir() {
            add(candidate.to_string_lossy().into());
        }
    }
    let mut settings = Settings::default();
    for library in libraries {
        let steamapps = Path::new(&library).join("steamapps");
        let game = steamapps.join("common").join(STEAM_FOLDER);
        if game.is_dir() && settings.game_root.is_empty() {
            settings.game_root = game.to_string_lossy().into();
        }
        let workshop = steamapps
            .join("workshop")
            .join("content")
            .join(STEAM_APP_ID.to_string());
        if workshop.is_dir() {
            settings
                .workshop_roots
                .push(workshop.to_string_lossy().into());
        }
    }
    settings
}

/// Extract `"path" "..."` values from Steam's `libraryfolders.vdf`.
pub fn parse_library_folders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("\"path\"") {
        rest = &rest[index + 6..];
        let trimmed = rest.trim_start();
        if let Some(value) = trimmed.strip_prefix('"')
            && let Some(end) = value.find('"')
        {
            found.push(value[..end].replace("\\\\", "\\"));
            rest = &value[end..];
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util;

    #[test]
    fn editions_and_sources_keep_their_stored_codes() {
        for edition in GameEdition::ALL {
            assert_eq!(GameEdition::parse(edition.code()), Some(edition));
        }
        assert_eq!(
            GameEdition::parse("foc"),
            None,
            "codes are exact, as before"
        );
        assert_eq!(GameEdition::parse("Rebellion"), None);
        assert_eq!(edition_label(EAW), "Empire at War");
        assert_eq!(edition_label("Rebellion"), "Rebellion");
        assert_eq!(ModSource::parse(WORKSHOP), Some(ModSource::Workshop));
        assert_eq!(ModSource::parse(LOCAL).map(ModSource::code), Some(LOCAL));
        assert_eq!(ModSource::parse("Mega"), None);
        let root = Path::new(r"C:\Game");
        assert_eq!(
            GameEdition::ForcesOfCorruption.executable(root),
            Path::new(r"C:\Game\corruption\StarWarsG.exe")
        );
        assert_eq!(
            GameEdition::EmpireAtWar.mods_folder(root),
            Path::new(r"C:\Game\GameData\Mods")
        );
    }

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        let dir = std::env::temp_dir().join(format!("emm-steam-{}", util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    #[test]
    fn roots_need_an_installed_edition() {
        let dir = scratch();
        assert!(!valid_root(&dir.0));
        assert!(!valid_root(Path::new("")));
        for edition in GameEdition::ALL {
            let root = dir.0.join(edition.code());
            std::fs::create_dir_all(edition.directory(&root)).unwrap();
            assert!(!valid_root(&root), "a folder alone is not enough");
            std::fs::write(edition.executable(&root), "").unwrap();
            assert!(valid_root(&root) && edition.installed(&root));
        }
    }

    struct FakeSteam {
        steam: Option<String>,
        drives: Vec<String>,
    }

    impl SteamInputs for FakeSteam {
        fn steam_path(&self) -> Option<String> {
            self.steam.clone()
        }
        fn fixed_drives(&self) -> Vec<String> {
            self.drives.clone()
        }
    }

    fn library(path: &Path, game: bool, workshop: bool) {
        let steamapps = path.join("steamapps");
        std::fs::create_dir_all(&steamapps).unwrap();
        if game {
            std::fs::create_dir_all(steamapps.join("common").join(STEAM_FOLDER)).unwrap();
        }
        if workshop {
            std::fs::create_dir_all(steamapps.join("workshop/content/32470")).unwrap();
        }
    }

    #[test]
    fn detection_follows_library_precedence() {
        let dir = scratch();
        let steam = dir.0.join("Steam");
        let second = dir.0.join("Games Library");
        let drive = dir.0.join("D");
        library(&steam, false, true);
        library(&second, true, true);
        library(&drive.join("SteamLibrary"), true, true);
        // Steam writes its own folder and every library, escaping backslashes.
        let escape = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"32470\"\t\t\"123\"\n\t\t}}\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\"\t\t\"{}\\\\\"\n\t}}\n}}\n",
            escape(&steam),
            escape(&second),
            escape(&second).to_uppercase(),
        );
        std::fs::write(steam.join("steamapps/libraryfolders.vdf"), vdf).unwrap();
        let inputs = FakeSteam {
            steam: Some(steam.to_string_lossy().into()),
            drives: vec![format!("{}\\", drive.display())],
        };
        let found = detect(&inputs);
        assert_eq!(
            Path::new(&found.game_root),
            second.join("steamapps/common").join(STEAM_FOLDER),
            "the first library with the game wins"
        );
        let workshop: Vec<PathBuf> = found.workshop_roots.iter().map(PathBuf::from).collect();
        assert_eq!(
            workshop,
            [
                steam.join("steamapps/workshop/content/32470"),
                second.join("steamapps/workshop/content/32470"),
                drive.join("SteamLibrary/steamapps/workshop/content/32470"),
            ],
            "duplicate libraries count once"
        );
    }

    #[test]
    fn detection_tolerates_missing_and_unreadable_inputs() {
        let dir = scratch();
        let nothing = FakeSteam {
            steam: None,
            drives: Vec::new(),
        };
        assert_eq!(detect(&nothing), Settings::default());
        // Registry entry pointing at a folder whose library file is unreadable.
        let steam = dir.0.join("Steam");
        library(&steam, true, false);
        std::fs::create_dir_all(steam.join("steamapps/libraryfolders.vdf")).unwrap();
        let drive = dir.0.join("E");
        library(&drive.join("SteamLibrary"), false, true);
        let inputs = FakeSteam {
            steam: Some(steam.to_string_lossy().into()),
            drives: vec![
                format!("{}\\", drive.display()),
                format!("{}\\", dir.0.join("no-such-drive").display()),
            ],
        };
        let found = detect(&inputs);
        assert!(found.game_root.ends_with(STEAM_FOLDER));
        assert_eq!(found.workshop_roots.len(), 1);
        // Without the registry entry, drives are still searched.
        let drives_only = FakeSteam {
            steam: None,
            drives: vec![format!("{}\\", drive.display())],
        };
        let found = detect(&drives_only);
        assert_eq!(
            (found.game_root.as_str(), found.workshop_roots.len()),
            ("", 1)
        );
    }

    #[test]
    fn library_folders() {
        let vdf = "\"libraryfolders\"\n{\n \"0\"\n {\n  \"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n }\n \"1\" { \"path\" \"E:\\\\SteamLibrary\" }\n}";
        assert_eq!(
            parse_library_folders(vdf),
            ["C:\\Program Files (x86)\\Steam", "E:\\SteamLibrary"]
        );
    }
}
