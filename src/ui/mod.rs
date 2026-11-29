//! The egui desktop interface.

mod dialogs;
mod library_view;
mod panels;
mod theme;

use crate::library::{self, FileDetails};
use crate::model::{self, AppState, ListingOverrides, Mod, Preset};
use crate::organization::Organization;
use crate::prefs::{ColumnVisibility, PixelRect, UpdatePreferences, WindowPreferences};
use crate::updater::{self, PreparedUpdate, UpdateError, UpdateRelease};
use crate::util::{self, path_key};
use crate::workshop::WorkshopNames;
use dialogs::Dialog;
use library_view::Columns;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

pub const MIN_SIZE: (f32, f32) = (1150.0, 760.0);
const DEFAULT_SIZE: (f32, f32) = (1340.0, 850.0);
const TITLE: &str = "Empire Mod Manager";

pub fn run(smoke: Option<PathBuf>) -> Result<i32, String> {
    let icon = load_icon(64);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size(DEFAULT_SIZE)
        .with_min_inner_size(MIN_SIZE)
        .with_icon(Arc::new(icon));
    if smoke.is_none()
        && let Some((position, size, maximized)) = restored_placement()
    {
        viewport = viewport
            .with_position(position)
            .with_inner_size(size)
            .with_maximized(maximized);
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: smoke.is_none(),
        persist_window: false,
        ..Default::default()
    };
    let result = Arc::new(Mutex::new(Ok(0)));
    let app_result = result.clone();
    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            match App::new(cc.egui_ctx.clone(), smoke) {
                Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
                Err(message) => {
                    *app_result.lock().unwrap() = Err(message.clone());
                    Err(message.into())
                }
            }
        }),
    )
    .map_err(|e| {
        let saved = result.lock().unwrap().clone();
        saved.err().unwrap_or_else(|| e.to_string())
    })?;

    result.lock().unwrap().clone()
}

fn load_icon(size: u32) -> egui::IconData {
    let image =
        image::load_from_memory(include_bytes!("../../assets/empire-mod-manager.png")).map(|i| {
            i.resize_exact(size, size, image::imageops::FilterType::Lanczos3)
                .to_rgba8()
        });
    match image {
        Ok(image) => egui::IconData {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        },
        Err(_) => egui::IconData::default(),
    }
}

/// Saved window bounds converted to logical points for the target monitor.
fn restored_placement() -> Option<(egui::Pos2, egui::Vec2, bool)> {
    let saved = WindowPreferences::load(&WindowPreferences::default_path())?;
    if saved.width <= 0 || saved.height <= 0 {
        return None;
    }
    let rect = PixelRect {
        left: saved.x,
        top: saved.y,
        right: saved.x + saved.width,
        bottom: saved.y + saved.height,
    };
    let (work, dpi) = crate::platform::monitor_for(rect)?;
    let scale = dpi as f32 / 96.0;
    let minimum = ((MIN_SIZE.0 * scale) as i32, (MIN_SIZE.1 * scale) as i32);
    let fitted = saved.fit(work, minimum, dpi);
    Some((
        egui::pos2(fitted.left as f32 / scale, fitted.top as f32 / scale),
        egui::vec2(
            fitted.width() as f32 / scale,
            fitted.height() as f32 / scale,
        ),
        saved.maximized,
    ))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Category(String),
    Mod(String),
}

#[derive(Clone, Debug)]
pub enum Row {
    Category {
        id: String,
        name: String,
        count: usize,
        collapsed: bool,
    },
    Mod(usize),
}

impl Row {
    fn key(&self, library: &[Mod]) -> RowKey {
        match self {
            Row::Category { id, .. } => RowKey::Category(id.clone()),
            Row::Mod(i) => RowKey::Mod(path_key(&library[*i].path)),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Drag {
    Library(Vec<String>),
    Category(String),
    Preset(usize),
}

pub enum Background {
    FileDetails(u64, Vec<(String, FileDetails)>),
    Workshop(u64, Option<String>),
    UpdateCheck {
        launch: bool,
        result: Result<Option<UpdateRelease>, UpdateError>,
    },
    UpdateProgress(String),
    UpdateReady(Result<PreparedUpdate, UpdateError>),
    Screenshot(Result<String, String>),
}

pub struct App {
    ctx: egui::Context,
    state: AppState,
    listings: ListingOverrides,
    org: Organization,
    workshop: Arc<WorkshopNames>,
    library: Vec<Mod>,
    warnings: Vec<String>,
    scan_version: u64,
    online: bool,
    dirty: bool,
    status: String,
    search: String,
    collapsed: HashSet<String>,
    search_collapsed: HashSet<String>,
    selection: Vec<RowKey>,
    anchor: Option<RowKey>,
    library_focus: bool,
    order_selected: Option<usize>,
    columns: Columns,
    split: f32,
    preview_expanded: bool,
    drag: Option<Drag>,
    dialog: Option<Dialog>,
    /// Error raised this frame; shown on top of (and then returns to) the current dialog.
    pending_error: Option<(String, String)>,
    stacked: Option<Dialog>,
    tx: Sender<Background>,
    rx: Receiver<Background>,
    closing: Arc<AtomicBool>,
    icon: egui::TextureHandle,
    update_prefs: UpdatePreferences,
    available_update: Option<UpdateRelease>,
    allow_close: bool,
    normal_rect: Option<(egui::Rect, f32)>,
    maximized: bool,
    frames: u64,
    smoke: Option<smoke::Smoke>,
}

impl App {
    fn new(ctx: egui::Context, smoke_path: Option<PathBuf>) -> Result<Self, String> {
        let state = model::load_state(&model::state_path())?;
        let listings = ListingOverrides::load(ListingOverrides::default_path())?;
        let org = Organization::load(Organization::default_path())?;
        let workshop = Arc::new(WorkshopNames::load(WorkshopNames::default_path()));
        let icon_image = load_icon(128);
        let icon = ctx.load_texture(
            "app-icon",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon_image.width as usize, icon_image.height as usize],
                &icon_image.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let (tx, rx) = channel();
        let online = smoke_path.is_none();
        let mut app = Self {
            ctx,
            state,
            listings,
            org,
            workshop,
            library: Vec::new(),
            warnings: Vec::new(),
            scan_version: 0,
            online,
            dirty: false,
            status: String::new(),
            search: String::new(),
            collapsed: HashSet::new(),
            search_collapsed: HashSet::new(),
            selection: Vec::new(),
            anchor: None,
            library_focus: false,
            order_selected: None,
            columns: Columns::load(ColumnVisibility::load(&ColumnVisibility::default_path())),
            split: 52.0,
            preview_expanded: false,
            drag: None,
            dialog: None,
            pending_error: None,
            stacked: None,
            tx,
            rx,
            closing: Arc::new(AtomicBool::new(false)),
            icon,
            update_prefs: UpdatePreferences::load(),
            available_update: None,
            allow_close: false,
            normal_rect: None,
            maximized: false,
            frames: 0,
            smoke: smoke_path.map(smoke::Smoke::new),
        };
        let count = app.state.presets.len();
        app.state.selected_preset = if count == 0 {
            -1
        } else {
            app.state.selected_preset.clamp(0, count as i32 - 1)
        };
        app.scan();
        if app.online && app.update_prefs.check_on_launch {
            app.start_update_check(true);
        }
        Ok(app)
    }

    // ----- presets -------------------------------------------------------

    fn current_index(&self) -> Option<usize> {
        usize::try_from(self.state.selected_preset)
            .ok()
            .filter(|i| *i < self.state.presets.len())
    }

    fn current(&self) -> Option<&Preset> {
        self.current_index().map(|i| &self.state.presets[i])
    }

    fn current_mut(&mut self) -> Option<&mut Preset> {
        let index = self.current_index()?;
        Some(&mut self.state.presets[index])
    }

    fn current_game(&self) -> String {
        self.current()
            .map(|p| p.game.clone())
            .unwrap_or_else(|| model::FOC.into())
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.status = "Unsaved changes · Save preset, or launch to save automatically.".into();
    }

    fn select_preset(&mut self, index: usize) {
        self.state.selected_preset = index as i32;
        self.order_selected = None;
    }

    fn new_preset(&mut self) {
        let name = format!("Preset {}", self.state.presets.len() + 1);
        self.state.presets.push(Preset {
            name,
            ..Preset::default()
        });
        self.select_preset(self.state.presets.len() - 1);
        self.mark_dirty();
    }

    fn duplicate_preset(&mut self) {
        let Some(p) = self.current().cloned() else {
            return;
        };
        self.state.presets.push(Preset {
            name: format!("{} (copy)", p.name),
            ..p
        });
        self.select_preset(self.state.presets.len() - 1);
        self.mark_dirty();
    }

    fn delete_preset(&mut self, index: usize) {
        if index < self.state.presets.len() {
            self.state.presets.remove(index);
            self.state.selected_preset = if self.state.presets.is_empty() { -1 } else { 0 };
            self.order_selected = None;
            self.mark_dirty();
        }
    }

    fn save(&mut self) -> Result<(), String> {
        if self.state.presets.iter().any(|p| p.name.trim().is_empty()) {
            return Err("Give each preset a name before saving.".into());
        }
        model::save_state(&self.state, &model::state_path())
            .map_err(|e| format!("Presets could not be saved: {e}"))?;
        self.dirty = false;
        self.status = format!("Presets saved · {}", model::state_path().display());
        Ok(())
    }

    fn add_selected(&mut self) {
        let mods = self.selected_mods();
        let Some(preset) = self.current_mut() else {
            return;
        };
        if preset.add_mods_to_top(&mods) > 0 {
            self.order_selected = Some(0);
            self.mark_dirty();
        }
    }

    fn move_order(&mut self, delta: isize) {
        let Some(index) = self.order_selected else {
            return;
        };
        let Some(preset) = self.current_mut() else {
            return;
        };
        let target = index as isize + delta;
        if target < 0 || target as usize >= preset.mods.len() {
            return;
        }
        preset.mods.swap(index, target as usize);
        self.order_selected = Some(target as usize);
        self.mark_dirty();
    }

    fn remove_order(&mut self) {
        let Some(index) = self.order_selected else {
            return;
        };
        let Some(preset) = self.current_mut() else {
            return;
        };
        if index >= preset.mods.len() {
            return;
        }
        preset.mods.remove(index);
        let remaining = preset.mods.len();
        self.order_selected = if remaining == 0 {
            None
        } else {
            Some(index.min(remaining - 1))
        };
        self.mark_dirty();
    }

    fn launch_plan(&self) -> Option<Result<crate::launcher::LaunchPlan, String>> {
        self.current()
            .map(|p| crate::launcher::build(&self.state.settings, p))
    }

    fn copy_command(&mut self) {
        if let Some(plan) = self.launch_plan() {
            match plan {
                Ok(plan) => {
                    self.ctx.copy_text(plan.preview());
                    self.status = "Launch command copied.".into();
                }
                Err(e) => self.error(e),
            }
        }
    }

    fn launch(&mut self) {
        let Some(name) = self.current().map(|p| p.name.clone()) else {
            return;
        };
        let result = (|| -> Result<(), String> {
            let plan = self.launch_plan().ok_or("Create a preset first.")??;
            if crate::platform::process_running("StarWarsG.exe") {
                return Err("Close the running game before launching another preset.".into());
            }
            self.save()?;
            plan.command()
                .spawn()
                .map_err(|e| format!("The game process could not be started: {e}"))?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.status = format!(
                    "Launch requested: {name}. Steam must be running for the Steam edition."
                )
            }
            Err(e) => self.error(e),
        }
    }

    // ----- library -------------------------------------------------------

    fn scan(&mut self) {
        self.scan_version += 1;
        let result = library::scan(&self.state.settings);
        self.library = result.mods;
        self.warnings = result.warnings;
        self.workshop.apply(&mut self.library);
        self.listings
            .refresh(&mut self.library, &mut self.state.presets);
        self.status = if self.dirty {
            "Unsaved changes · Save preset, or launch to save automatically.".into()
        } else {
            String::new()
        };
        self.start_file_details();
        if self.online {
            self.start_workshop_refresh();
        }
    }

    fn start_file_details(&self) {
        let version = self.scan_version;
        let paths: Vec<String> = self.library.iter().map(|m| m.path.clone()).collect();
        let (tx, closing, ctx) = (self.tx.clone(), self.closing.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let results: Vec<(String, FileDetails)> = paths
                .into_iter()
                .map(|p| {
                    let d = library::read_file_details(&p, &closing);
                    (p, d)
                })
                .collect();
            if !closing.load(Ordering::Relaxed) {
                let _ = tx.send(Background::FileDetails(version, results));
                ctx.request_repaint();
            }
        });
    }

    fn start_workshop_refresh(&self) {
        let version = self.scan_version;
        let ids: Vec<String> = self
            .library
            .iter()
            .filter(|m| m.is_workshop())
            .map(|m| m.workshop_id.clone())
            .collect();
        let (tx, names, ctx) = (self.tx.clone(), self.workshop.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let warning = names.refresh(&ids);
            let _ = tx.send(Background::Workshop(version, warning));
            ctx.request_repaint();
        });
    }

    fn start_update_check(&self, launch: bool) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = updater::check();
            let _ = tx.send(Background::UpdateCheck { launch, result });
            ctx.request_repaint();
        });
    }

    fn start_update_download(&self, release: UpdateRelease) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let last = Mutex::new(String::new());
            let result = updater::download(&release, &move |text: String| {
                let mut last = last.lock().unwrap();
                if *last != text {
                    *last = text.clone();
                    let _ = progress_tx.send(Background::UpdateProgress(text));
                    progress_ctx.request_repaint();
                }
            });
            let _ = tx.send(Background::UpdateReady(result));
            ctx.request_repaint();
        });
    }

    fn poll_background(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Background::FileDetails(version, results) if version == self.scan_version => {
                    for (path, details) in results {
                        let key = path_key(&path);
                        for m in self.library.iter_mut().filter(|m| path_key(&m.path) == key) {
                            m.size_bytes = details.size_bytes;
                            m.last_updated_utc = details.updated_utc;
                            m.file_details_loaded = true;
                        }
                    }
                }
                Background::Workshop(version, warning) if version == self.scan_version => {
                    self.workshop.apply(&mut self.library);
                    self.listings
                        .refresh(&mut self.library, &mut self.state.presets);
                    if let Some(warning) = warning {
                        self.status = warning.clone()
                            + if self.dirty {
                                " · Unsaved preset changes"
                            } else {
                                ""
                            };
                        self.warnings.push(warning);
                    }
                }
                Background::FileDetails(..) | Background::Workshop(..) => {}
                Background::UpdateCheck { launch, result } => self.update_checked(launch, result),
                Background::UpdateProgress(text) => {
                    if let Some(Dialog::Updates(u)) = &mut self.dialog {
                        u.message = text;
                    }
                }
                Background::UpdateReady(result) => self.update_ready(result),
                Background::Screenshot(result) => {
                    if let Some(smoke) = &mut self.smoke {
                        smoke.captured(result);
                    }
                }
            }
        }
    }

    fn library_index(&self, key: &str) -> Option<usize> {
        self.library.iter().position(|m| path_key(&m.path) == key)
    }

    /// Selected library mods in display order.
    fn selected_mods(&self) -> Vec<Mod> {
        self.selection
            .iter()
            .filter_map(|k| match k {
                RowKey::Mod(path) => self.library_index(path).map(|i| self.library[i].clone()),
                RowKey::Category(_) => None,
            })
            .collect()
    }

    fn single_selected_mod(&self) -> Option<Mod> {
        match self.selection.as_slice() {
            [RowKey::Mod(path)] => self.library_index(path).map(|i| self.library[i].clone()),
            _ => None,
        }
    }

    fn first_selected_mod(&self) -> Option<Mod> {
        self.selected_mods().into_iter().next()
    }

    /// Build the visible library rows: categories with their (filtered, sorted) members.
    fn rows(&mut self) -> (Vec<Row>, usize) {
        let query = self.search.trim().to_lowercase();
        let game = self.current_game();
        let found: Vec<&Mod> = self
            .library
            .iter()
            .filter(|m| {
                m.game == game
                    && format!(
                        "{} {} {} {} {}",
                        m.name, m.version, m.workshop_id, m.path, m.mod_type
                    )
                    .to_lowercase()
                    .contains(&query)
            })
            .collect();
        let count = found.len();
        self.org.remember(&self.library);
        let index: std::collections::HashMap<String, usize> = self
            .library
            .iter()
            .enumerate()
            .map(|(i, m)| (m.path.to_lowercase(), i))
            .collect();
        let collapsed = if query.is_empty() {
            &self.collapsed
        } else {
            &self.search_collapsed
        };
        let mut rows = Vec::new();
        for category in &self.org.categories {
            let mut members = self.org.ordered_mods(&category.id, &found);
            if let Some((column, descending)) = self.columns.sort {
                members.sort_by(|a, b| crate::sorting::compare(a, b, column, descending));
            }
            if !query.is_empty() && members.is_empty() {
                continue;
            }
            let is_collapsed = collapsed.contains(&category.id);
            rows.push(Row::Category {
                id: category.id.clone(),
                name: category.name.clone(),
                count: members.len(),
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                rows.extend(
                    members
                        .iter()
                        .filter_map(|m| index.get(&m.path.to_lowercase()).map(|i| Row::Mod(*i))),
                );
            }
        }
        (rows, count)
    }

    fn toggle_category(&mut self, id: &str) {
        let set = if self.search.trim().is_empty() {
            &mut self.collapsed
        } else {
            &mut self.search_collapsed
        };
        if !set.remove(id) {
            set.insert(id.to_string());
        }
        self.selection = vec![RowKey::Category(id.to_string())];
        self.anchor = self.selection.first().cloned();
    }

    fn open_folder(&mut self) {
        if let Some(m) = self.first_selected_mod()
            && let Err(e) = crate::platform::shell_open(&m.path)
        {
            self.error(e);
        }
    }

    fn workshop_page(&mut self) {
        if let Some(m) = self.first_selected_mod().filter(|m| m.is_workshop()) {
            let url = format!(
                "https://steamcommunity.com/sharedfiles/filedetails/?id={}",
                m.workshop_id
            );
            if let Err(e) = crate::platform::shell_open(&url) {
                self.error(e);
            }
        }
    }

    fn scan_details(&mut self) {
        let text = if self.warnings.is_empty() {
            "All available folders scanned successfully.\nMods without modinfo.json appear under their folder name or Workshop ID.".to_string()
        } else {
            self.warnings.join("\n\n")
        };
        self.dialog = Some(Dialog::message("Scan details", text));
    }

    fn move_to_category(&mut self, id: &str) {
        let paths: Vec<String> = self.selected_mods().into_iter().map(|m| m.path).collect();
        match self.org.move_mods(&paths, id, None, false) {
            Ok(()) => {
                self.status = "Library organization saved. Preset load order is unchanged.".into()
            }
            Err(e) => self.error(e),
        }
    }

    fn error(&mut self, message: impl Into<String>) {
        self.pending_error = Some((TITLE.to_string(), message.into()));
    }

    // ----- updates -------------------------------------------------------

    fn update_checked(&mut self, launch: bool, result: Result<Option<UpdateRelease>, UpdateError>) {
        if launch {
            // Offline launches stay usable; the Updates dialog can retry.
            if let Ok(Some(release)) = result {
                self.available_update = Some(release.clone());
                if self.dialog.is_none() {
                    self.dialog = Some(Dialog::updates(Some(release)));
                }
            }
            return;
        }
        if let Ok(Some(release)) = &result {
            self.available_update = Some(release.clone());
        }
        if let Some(Dialog::Updates(u)) = &mut self.dialog {
            u.finish_check(result);
        }
    }

    fn update_ready(&mut self, result: Result<PreparedUpdate, UpdateError>) {
        let active = matches!(&self.dialog, Some(Dialog::Updates(u)) if u.busy);
        match result {
            Ok(prepared) if !active => updater::delete_work(&prepared.work),
            Ok(prepared) => {
                let outcome = (|| -> Result<(), String> {
                    if self.dirty {
                        self.save()?;
                    }
                    prepared.start_installer()
                })();
                match outcome {
                    Ok(()) => {
                        self.allow_close = true;
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(e) => {
                        updater::delete_work(&prepared.work);
                        if let Some(Dialog::Updates(u)) = &mut self.dialog {
                            u.busy = false;
                            u.message = "Couldn't prepare the update. Your current installation has not been changed.".into();
                            u.notes = e;
                        }
                    }
                }
            }
            Err(e) => {
                if let Some(Dialog::Updates(u)) = &mut self.dialog {
                    u.busy = false;
                    u.message = "Couldn't prepare the update. Your current installation has not been changed.".into();
                    u.notes = e.to_string();
                }
            }
        }
    }

    // ----- window --------------------------------------------------------

    fn track_window(&mut self) {
        let (outer, maximized, minimized, ppp) = self.ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect,
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
                v.native_pixels_per_point.unwrap_or(1.0),
            )
        });
        if minimized {
            return;
        }
        self.maximized = maximized;
        if let (Some(rect), false) = (outer, maximized) {
            self.normal_rect = Some((rect, ppp));
        }
    }

    fn save_window(&mut self) {
        if self.smoke.is_some() {
            return; // Smoke tests never write the user's window placement.
        }
        let Some((rect, ppp)) = self.normal_rect else {
            return;
        };
        let prefs = WindowPreferences {
            x: (rect.left() * ppp).round() as i32,
            y: (rect.top() * ppp).round() as i32,
            width: (rect.width() * ppp).round() as i32,
            height: (rect.height() * ppp).round() as i32,
            dpi: (96.0 * ppp).round() as i32,
            maximized: self.maximized,
        };
        let _ = util::write_json(&prefs, &WindowPreferences::default_path());
    }

    fn handle_close(&mut self) {
        if !self.ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.dirty && !self.allow_close {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !matches!(self.dialog, Some(Dialog::SaveBeforeClose)) {
                self.dialog = Some(Dialog::SaveBeforeClose);
            }
            return;
        }
        self.closing.store(true, Ordering::Relaxed);
        self.save_window();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frames += 1;
        if self.frames == 2 {
            crate::platform::style_title_bars();
        }
        self.poll_background();
        self.track_window();
        self.handle_close();
        self.flush_pending_error();
        self.draw(ui);
        self.show_dialog();
        self.flush_pending_error();
        if self.drag.is_some() && !ui.input(|i| i.pointer.any_down()) {
            self.drag = None;
        }
        if self.smoke.is_some() {
            self.smoke_step();
        }
    }
}

mod smoke {
    //! `--smoke-test`: render the main window and key dialogs to PNG files and exit.

    use std::path::PathBuf;

    pub struct Smoke {
        pub path: PathBuf,
        pub step: usize,
        pub wait: u32,
        pub pending: bool,
        pub results: Vec<String>,
    }

    impl Smoke {
        pub fn new(path: PathBuf) -> Self {
            Self {
                path,
                step: 0,
                wait: 0,
                pending: false,
                results: Vec::new(),
            }
        }
        pub fn captured(&mut self, result: Result<String, String>) {
            self.pending = false;
            self.results.push(match result {
                Ok(file) => format!("PASS: Rendered {file}"),
                Err(e) => format!("FAIL: {e}"),
            });
            self.step += 1;
            self.wait = 0;
        }
    }
}

impl App {
    fn smoke_step(&mut self) {
        let ctx = self.ctx.clone();
        ctx.request_repaint();
        let Some(smoke) = &mut self.smoke else { return };
        if smoke.pending {
            return;
        }
        smoke.wait += 1;
        if smoke.wait < 8 {
            return;
        }
        let shots = [
            "ui-preview.png",
            "listing-editor-preview.png",
            "folders-preview.png",
            "updates-preview.png",
            "command-expanded-preview.png",
        ];
        let step = smoke.step;
        let directory = smoke.path.parent().map(PathBuf::from).unwrap_or_default();
        if step >= shots.len() {
            let results = smoke.results.join("\n") + "\n";
            let _ = std::fs::write(directory.join("smoke-test-results.txt"), results);
            self.allow_close = true;
            self.dirty = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if smoke.wait == 8 {
            // Arrange the state for this screenshot, then capture a few frames later.
            match step {
                0 => {
                    if let Some(m) = self.library.iter().find(|m| m.game == self.current_game()) {
                        self.selection = vec![RowKey::Mod(path_key(&m.path))];
                    }
                }
                1 => {
                    let m = self.single_selected_mod().unwrap_or(Mod {
                        name: "Thrawn's Revenge".into(),
                        version: "3.5 beta".into(),
                        ..Mod::default()
                    });
                    self.dialog = Some(Dialog::listing(&m));
                }
                2 => self.dialog = Some(Dialog::folders(&self.state.settings)),
                3 => {
                    let release = UpdateRelease {
                        version: updater::Version(9, 9, 9),
                        tag: "v9.9.9".into(),
                        notes: "A newer build is available.\n\nPresets and settings are preserved during installation.".into(),
                        page: format!("{}/releases", updater::REPOSITORY_URL),
                        archive: updater::REPOSITORY_URL.into(),
                        checksum: None,
                        size: 50_000,
                        archive_hash: None,
                    };
                    self.dialog = Some(Dialog::updates(Some(release)));
                }
                _ => {
                    self.dialog = None;
                    self.preview_expanded = true;
                }
            }
            return;
        }
        if smoke.wait < 45 {
            return;
        }
        smoke.pending = true;
        let file = directory.join(shots[step]);
        let tx = self.tx.clone();
        let repaint = ctx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |image| {
                let name = file
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let pixels: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                let result =
                    image::RgbaImage::from_raw(image.size[0] as u32, image.size[1] as u32, pixels)
                        .ok_or_else(|| "Screenshot buffer has an unexpected size.".to_string())
                        .and_then(|img| img.save(&file).map_err(|e| e.to_string()))
                        .map(|_| name);
                let _ = tx.send(Background::Screenshot(result));
                repaint.request_repaint();
            }),
        ));
    }
}
