//! The headless preset workspace: preset CRUD, the selected preset, unsaved
//! changes, load-order edits, folder settings and launch coordination. The GUI
//! keeps rendering, focus, drag gestures, dialogs and window state.

use crate::catalog::Catalog;
use crate::launcher::{self, LaunchPlan, ProcessRunner};
use crate::model::{self, AppState, FOC, Mod, Preset, Settings};
use crate::util;
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// Inputs of the cached launch preview, compared by value.
type PreviewKey = (Settings, Option<Preset>, u64);
type Preview = Option<(PreviewKey, Option<Result<LaunchPlan, String>>)>;

pub struct Workspace {
    state: AppState,
    path: PathBuf,
    dirty: bool,
    preview: RefCell<Preview>,
}

/// Index for the persisted selection: missing, negative or out-of-range values
/// select the first preset, and no presets means no selection.
fn normalize(selected: i32, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(usize::try_from(selected).unwrap_or(0).min(count - 1))
}

/// Check that a folder action targets an existing directory.
pub fn folder_target(path: &str) -> Result<PathBuf, String> {
    let folder = PathBuf::from(path);
    if path.trim().is_empty() || !folder.exists() {
        return Err(format!("This folder no longer exists:\n{path}"));
    }
    if !folder.is_dir() {
        return Err(format!("This is not a folder:\n{path}"));
    }
    Ok(folder)
}

impl Workspace {
    pub fn load(path: PathBuf) -> Result<Self, String> {
        Ok(Self::new(model::load_state(&path)?, path))
    }

    pub fn new(mut state: AppState, path: PathBuf) -> Self {
        // The file keeps its integer shape: -1 when there is no preset.
        state.selected_preset =
            normalize(state.selected_preset, state.presets.len()).map_or(-1, |i| i as i32);
        Self {
            state,
            path,
            dirty: false,
            preview: RefCell::new(None),
        }
    }

    pub fn presets(&self) -> &[Preset] {
        &self.state.presets
    }

    pub fn settings(&self) -> &Settings {
        &self.state.settings
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Drop the unsaved marker without saving (closing without saving).
    pub fn discard_changes(&mut self) {
        self.dirty = false;
    }

    pub fn selected(&self) -> Option<usize> {
        usize::try_from(self.state.selected_preset)
            .ok()
            .filter(|i| *i < self.state.presets.len())
    }

    pub fn current(&self) -> Option<&Preset> {
        self.selected().map(|i| &self.state.presets[i])
    }

    pub fn current_mut(&mut self) -> Option<&mut Preset> {
        let index = self.selected()?;
        Some(&mut self.state.presets[index])
    }

    /// The edition the library shows: the selected preset's, or Forces of Corruption.
    pub fn game(&self) -> String {
        self.current()
            .map(|p| p.game.clone())
            .unwrap_or_else(|| FOC.into())
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.state.presets.len() {
            return false;
        }
        self.state.selected_preset = index as i32;
        true
    }

    pub fn create(&mut self) -> usize {
        let name = format!("Preset {}", self.state.presets.len() + 1);
        self.state.presets.push(Preset {
            name,
            ..Preset::default()
        });
        let index = self.state.presets.len() - 1;
        self.select(index);
        self.dirty = true;
        index
    }

    pub fn duplicate(&mut self) -> Option<usize> {
        let p = self.current()?.clone();
        self.state.presets.push(Preset {
            name: format!("{} (copy)", p.name),
            ..p
        });
        let index = self.state.presets.len() - 1;
        self.select(index);
        self.dirty = true;
        Some(index)
    }

    pub fn delete(&mut self, index: usize) -> bool {
        if index >= self.state.presets.len() {
            return false;
        }
        self.state.presets.remove(index);
        self.state.selected_preset = if self.state.presets.is_empty() { -1 } else { 0 };
        self.dirty = true;
        true
    }

    pub fn rename_current(&mut self, name: String) {
        if let Some(p) = self.current_mut() {
            p.name = name;
            self.dirty = true;
        }
    }

    pub fn set_edition(&mut self, game: &str) {
        if let Some(p) = self.current_mut().filter(|p| p.game != game) {
            p.game = game.into();
            self.dirty = true;
        }
    }

    /// Add mods for the current edition above the load order. Returns how many
    /// were added and how many belong to the other edition.
    pub fn add_to_current(&mut self, mods: &[Mod]) -> (usize, usize) {
        let Some(preset) = self.current_mut() else {
            return (0, 0);
        };
        let skipped = mods.iter().filter(|m| m.game != preset.game).count();
        let added = preset.add_compatible_to_top(mods);
        if added > 0 {
            self.dirty = true;
        }
        (added, skipped)
    }

    /// Swap a load-order entry with its neighbour. Returns its new index.
    pub fn move_entry(&mut self, index: usize, delta: isize) -> Option<usize> {
        let preset = self.current_mut()?;
        let target = index.checked_add_signed(delta)?;
        if index >= preset.mods.len() || target >= preset.mods.len() {
            return None;
        }
        preset.mods.swap(index, target);
        self.dirty = true;
        Some(target)
    }

    /// Remove a load-order entry. Returns the entry to select next, if any.
    pub fn remove_entry(&mut self, index: usize) -> Option<Option<usize>> {
        let preset = self.current_mut()?;
        if index >= preset.mods.len() {
            return None;
        }
        preset.mods.remove(index);
        let remaining = preset.mods.len();
        self.dirty = true;
        Some((remaining > 0).then(|| index.min(remaining - 1)))
    }

    /// Move one entry of preset `preset` to an insertion slot (0..=len).
    /// Returns its new index.
    pub fn reorder(&mut self, preset: usize, source: usize, slot: usize) -> Option<usize> {
        let preset = self.state.presets.get_mut(preset)?;
        let new = reorder_preset(preset, source, slot)?;
        if new != source {
            self.dirty = true;
        }
        Some(new)
    }

    /// Validate and apply the game and Workshop folders. Workshop lines are made
    /// absolute and deduplicated; the game root needs at least one edition.
    pub fn apply_folders(&mut self, game_root: &str, workshop: &str) -> Result<(), String> {
        let root = util::full_path(game_root);
        if !crate::game::valid_root(Path::new(&root)) {
            return Err(
                "Choose the game root containing corruption or GameData with StarWarsG.exe.".into(),
            );
        }
        let mut roots: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for line in workshop.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let full = util::full_path(line);
            if seen.insert(util::ModKey::new(&full)) {
                roots.push(full);
            }
        }
        self.state.settings = Settings {
            game_root: root,
            workshop_roots: roots,
        };
        self.dirty = true;
        Ok(())
    }

    /// Copy current display fields into every preset's matching entries.
    pub fn refresh_display(&mut self, catalog: &Catalog) {
        for preset in self.state.presets.iter_mut() {
            preset.refresh_display(catalog);
        }
    }

    pub fn save(&mut self) -> Result<(), String> {
        if self.state.presets.iter().any(|p| p.name.trim().is_empty()) {
            return Err("Give each preset a name before saving.".into());
        }
        model::save_state(&self.state, &self.path)
            .map_err(|e| format!("Presets could not be saved: {e}"))?;
        self.dirty = false;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The launch plan checked against the disk now.
    pub fn launch_plan(&self) -> Option<Result<LaunchPlan, String>> {
        self.current()
            .map(|p| launcher::build(&self.state.settings, p))
    }

    /// The launch plan for display, rebuilt only when the folders, the current
    /// preset or `availability` (a revision of the last disk check) change.
    pub fn launch_preview(&self, availability: u64) -> Option<Result<LaunchPlan, String>> {
        let key = (
            self.state.settings.clone(),
            self.current().cloned(),
            availability,
        );
        let mut cache = self.preview.borrow_mut();
        if let Some((cached, plan)) = cache.as_ref()
            && *cached == key
        {
            return plan.clone();
        }
        let plan = self.launch_plan();
        *cache = Some((key, plan.clone()));
        plan
    }

    /// The PowerShell command for the current preset, revalidated against the disk.
    pub fn clipboard_command(&self) -> Result<String, String> {
        let plan = self.launch_plan().ok_or("Create a preset first.")??;
        Ok(plan.powershell())
    }

    /// Validate, check for a running game, save, then start the game.
    /// Returns the launched preset's name.
    pub fn launch(&mut self, runner: &mut dyn ProcessRunner) -> Result<String, String> {
        let plan = self.launch_plan().ok_or("Create a preset first.")??;
        if runner.game_running() {
            return Err("Close the running game before launching another preset.".into());
        }
        self.save()?;
        runner.start(&plan)?;
        Ok(self.current().map(|p| p.name.clone()).unwrap_or_default())
    }
}

/// Move one preset entry to an insertion slot (0..=len). Returns its new index.
pub fn reorder_preset(preset: &mut Preset, source: usize, slot: usize) -> Option<usize> {
    if source >= preset.mods.len() {
        return None;
    }
    let mut slot = slot.min(preset.mods.len());
    let item = preset.mods.remove(source);
    if source < slot {
        slot -= 1;
    }
    preset.mods.insert(slot, item);
    Some(slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::tests::Recorder;
    use crate::model::{EAW, LOCAL, WORKSHOP};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A game root with both editions and three installed mods.
    struct Game {
        dir: Scratch,
        root: PathBuf,
        local: Mod,
        workshop: Mod,
        eaw: Mod,
    }

    fn game() -> Game {
        let dir = std::env::temp_dir().join(format!("emm-ws-{}", util::new_id()));
        let root = dir.join("Game");
        for edition in ["corruption", "GameData"] {
            std::fs::create_dir_all(root.join(edition)).unwrap();
            std::fs::write(root.join(edition).join("StarWarsG.exe"), "").unwrap();
        }
        let installed = |path: PathBuf| {
            std::fs::create_dir_all(path.join("Data")).unwrap();
            path.to_string_lossy().to_string()
        };
        let local = Mod {
            name: "Local".into(),
            path: installed(root.join("corruption").join("Mods").join("My Mod")),
            source: LOCAL.into(),
            ..Mod::default()
        };
        let workshop = Mod {
            name: "Fleet".into(),
            path: installed(dir.join("workshop").join("123")),
            source: WORKSHOP.into(),
            workshop_id: "123".into(),
            ..Mod::default()
        };
        let eaw = Mod {
            name: "Empire".into(),
            path: installed(root.join("GameData").join("Mods").join("E")),
            game: EAW.into(),
            ..Mod::default()
        };
        Game {
            dir: Scratch(dir),
            root,
            local,
            workshop,
            eaw,
        }
    }

    fn workspace(game: &Game, mods: Vec<Mod>) -> Workspace {
        let state = AppState {
            settings: Settings {
                game_root: game.root.to_string_lossy().into(),
                workshop_roots: Vec::new(),
            },
            presets: vec![Preset {
                name: "Fleet".into(),
                game: FOC.into(),
                mods,
            }],
            selected_preset: 0,
        };
        Workspace::new(state, game.dir.0.join("data").join("presets.json"))
    }

    fn no_presets() -> AppState {
        AppState {
            settings: Settings::default(),
            presets: Vec::new(),
            selected_preset: -1,
        }
    }

    #[test]
    fn selection_is_normalized_but_keeps_its_integer_shape() {
        assert_eq!(normalize(-1, 0), None);
        assert_eq!(normalize(0, 0), None);
        assert_eq!(normalize(-5, 3), Some(0));
        assert_eq!(normalize(7, 3), Some(2));
        assert_eq!(normalize(1, 3), Some(1));
        let empty = Workspace::new(
            AppState {
                selected_preset: 4,
                ..no_presets()
            },
            PathBuf::from("unused.json"),
        );
        assert_eq!(empty.state.selected_preset, -1);
        assert_eq!(empty.selected(), None);
        assert_eq!(empty.game(), FOC);
    }

    #[test]
    fn edits_save_and_close_without_a_gui() {
        let game = game();
        let mut ws = workspace(&game, vec![game.local.clone()]);
        assert!(!ws.is_dirty());
        let (added, skipped) = ws.add_to_current(&[game.workshop.clone(), game.eaw.clone()]);
        assert_eq!((added, skipped), (1, 1));
        assert_eq!(ws.current().unwrap().mods[0].name, "Fleet", "added above");
        assert_eq!(ws.move_entry(0, 1), Some(1));
        assert_eq!(ws.move_entry(1, 1), None, "past the end");
        assert_eq!(ws.reorder(0, 1, 0), Some(0));
        ws.rename_current("Renamed".into());
        ws.set_edition(EAW);
        assert_eq!(ws.game(), EAW);
        ws.set_edition(FOC);
        assert!(ws.is_dirty());
        ws.save().unwrap();
        assert!(!ws.is_dirty());
        let reloaded = Workspace::load(ws.path().to_path_buf()).unwrap();
        let names: Vec<&str> = reloaded.presets()[0]
            .mods
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(names, ["Fleet", "Local"]);
        assert_eq!(reloaded.presets()[0].name, "Renamed");
        // Removing selects the nearest remaining entry.
        assert_eq!(ws.remove_entry(1), Some(Some(0)));
        assert_eq!(ws.remove_entry(0), Some(None));
        assert_eq!(ws.remove_entry(0), None);
        let copy = ws.duplicate().unwrap();
        assert_eq!(ws.presets()[copy].name, "Renamed (copy)");
        assert!(ws.delete(copy));
        assert_eq!(ws.selected(), Some(0));
        ws.rename_current(" ".into());
        assert!(ws.save().is_err(), "presets need names");
        ws.discard_changes();
        assert!(!ws.is_dirty(), "closing without saving");
    }

    #[test]
    fn folders_are_validated_and_deduplicated() {
        let game = game();
        let mut ws = workspace(&game, Vec::new());
        assert!(ws.apply_folders(&game.dir.0.to_string_lossy(), "").is_err());
        assert!(!ws.is_dirty(), "rejected folders change nothing");
        let workshop = game.dir.0.join("workshop").to_string_lossy().to_string();
        ws.apply_folders(
            &game.root.to_string_lossy(),
            &format!("{workshop}\n\n  {}  \n", workshop.to_uppercase()),
        )
        .unwrap();
        assert_eq!(ws.settings().workshop_roots, [workshop]);
        assert!(folder_target(&game.root.to_string_lossy()).is_ok());
        let exe = game.root.join("corruption").join("StarWarsG.exe");
        assert!(
            folder_target(&exe.to_string_lossy())
                .unwrap_err()
                .contains("not a folder")
        );
        assert!(
            folder_target(&game.dir.0.join("gone").to_string_lossy())
                .unwrap_err()
                .contains("no longer exists")
        );
    }

    #[test]
    fn launch_validates_checks_saves_then_starts() {
        let game = game();
        let mut runner = Recorder::default();
        // Successful launch: saved first, arguments in load order.
        let mut ws = workspace(&game, vec![game.workshop.clone(), game.local.clone()]);
        ws.mark_dirty();
        assert_eq!(ws.launch(&mut runner).unwrap(), "Fleet");
        assert!(
            !ws.is_dirty() && ws.path().is_file(),
            "saved before starting"
        );
        assert_eq!(runner.started.len(), 1);
        assert_eq!(
            runner.started[0].arguments,
            ["STEAMMOD=123", r"MODPATH=Mods\My Mod"]
        );
        // A running game blocks the launch before anything is saved.
        let mut ws = workspace(&game, vec![game.local.clone()]);
        ws.mark_dirty();
        runner.running = true;
        assert!(
            ws.launch(&mut runner)
                .unwrap_err()
                .contains("Close the running game")
        );
        assert!(ws.is_dirty());
        runner.running = false;
        // A failed spawn is reported after the save.
        runner.fail = Some("denied".into());
        assert_eq!(ws.launch(&mut runner).unwrap_err(), "denied");
        assert!(!ws.is_dirty());
        runner.fail = None;
        let before = runner.started.len();
        let fails = |mods: Vec<Mod>, settings: Option<Settings>, runner: &mut Recorder| {
            let mut ws = workspace(&game, mods);
            if let Some(settings) = settings {
                ws.state.settings = settings;
            }
            ws.launch(runner).unwrap_err()
        };
        let mut missing = game.local.clone();
        missing.path.push_str("-gone");
        assert!(fails(vec![missing], None, &mut runner).starts_with("Missing mod"));
        assert!(
            fails(
                vec![game.local.clone(), game.local.clone()],
                None,
                &mut runner
            )
            .starts_with("Duplicate mod")
        );
        assert!(fails(vec![game.eaw.clone()], None, &mut runner).contains("belongs to EaW"));
        let no_game = Some(Settings::default());
        assert!(fails(Vec::new(), no_game, &mut runner).contains("Choose your game"));
        let wrong = Some(Settings {
            game_root: game.dir.0.to_string_lossy().into(),
            workshop_roots: Vec::new(),
        });
        assert!(fails(Vec::new(), wrong, &mut runner).contains("executable not found"));
        assert_eq!(runner.started.len(), before, "invalid presets never start");
        // An empty preset starts the unmodded game.
        let mut empty = workspace(&game, Vec::new());
        empty.launch(&mut runner).unwrap();
        assert!(runner.started.last().unwrap().arguments.is_empty());
        // A failed save stops the launch.
        let mut blocked = workspace(&game, vec![game.local.clone()]);
        blocked.path = game.dir.0.join("blocked").join("presets.json");
        // A folder where the preset file belongs makes the save fail.
        std::fs::create_dir_all(blocked.path().join("in-the-way")).unwrap();
        let count = runner.started.len();
        assert!(
            blocked
                .launch(&mut runner)
                .unwrap_err()
                .contains("could not be saved")
        );
        assert_eq!(runner.started.len(), count);
        // No preset at all.
        let mut none = Workspace::new(no_presets(), game.dir.0.join("none.json"));
        assert!(
            none.launch(&mut runner)
                .unwrap_err()
                .contains("Create a preset")
        );
    }

    #[test]
    fn preview_is_reused_until_inputs_change() {
        let game = game();
        let mut ws = workspace(&game, vec![game.local.clone()]);
        assert!(ws.launch_preview(1).unwrap().is_ok());
        // The disk changes, but painting keeps the last checked result...
        std::fs::remove_dir_all(Path::new(&game.local.path).join("Data")).unwrap();
        assert!(ws.launch_preview(1).unwrap().is_ok());
        // ...until an availability check or an edit, and actions always recheck.
        assert!(ws.launch_preview(2).unwrap().is_err());
        assert!(ws.clipboard_command().is_err());
        ws.remove_entry(0);
        assert!(ws.launch_preview(2).unwrap().is_ok());
    }

    #[test]
    fn reorder() {
        let m = |p: &str| Mod {
            path: p.into(),
            ..Mod::default()
        };
        let mut preset = Preset {
            mods: vec![m("a"), m("b"), m("c")],
            ..Preset::default()
        };
        assert_eq!(reorder_preset(&mut preset, 0, 3), Some(2));
        assert_eq!(
            preset
                .mods
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            ["b", "c", "a"]
        );
        assert_eq!(reorder_preset(&mut preset, 2, 0), Some(0));
        assert_eq!(
            preset
                .mods
                .iter()
                .map(|m| m.path.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
    }
}
