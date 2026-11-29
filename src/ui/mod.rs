//! The egui desktop interface.

mod dialogs;
mod library_view;
mod panels;
mod theme;
mod update_flow;

use crate::catalog::Catalog;
use crate::library::{self, FileDetails};
use crate::model::{ListingOverrides, Mod, Preset};
use crate::organization::Organization;
use crate::prefs::{ColumnVisibility, UpdatePreferences, WindowPreferences};
use crate::projection::{self, Projection, RowCache};
use crate::storage::Storage;
use crate::updater::{self, PreparedUpdate, UpdateError, UpdateRelease};
use crate::util::ModKey;
use crate::workshop::WorkshopNames;
use crate::workspace::{self, Workspace};
use dialogs::Dialog;
use library_view::Columns;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use update_flow::{RequestKind, UpdateRequests};

pub const MIN_SIZE: (f32, f32) = (1150.0, 760.0);
const DEFAULT_SIZE: (f32, f32) = (1340.0, 850.0);
const TITLE: &str = "Empire Mod Manager";

pub fn run(smoke: Option<PathBuf>, storage: Storage) -> Result<i32, String> {
    let icon = load_icon(64);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size(DEFAULT_SIZE)
        .with_min_inner_size(MIN_SIZE)
        .with_icon(Arc::new(icon));
    // Smoke tests always use the default size and never read the user's placement.
    let placement = if smoke.is_none() {
        restored_placement(&storage)
    } else {
        None
    };
    if let Some((position, size, maximized)) = placement {
        viewport = viewport
            .with_position(position)
            .with_inner_size(size)
            .with_maximized(maximized);
    }
    let options = eframe::NativeOptions {
        viewport,
        // Center only when there is no usable saved placement.
        centered: smoke.is_none() && placement.is_none(),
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
            match App::new(cc.egui_ctx.clone(), smoke, app_result.clone(), storage) {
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

/// Frame and caption size around the client area at `dpi`, physical pixels.
fn window_frame(dpi: i32) -> (i32, i32) {
    crate::platform::frame_size(dpi).unwrap_or((16 * dpi / 96, 39 * dpi / 96))
}

/// Saved placement as an outer position and client size in logical points for the
/// target monitor, plus the separately restored maximized state.
fn restored_placement(storage: &Storage) -> Option<(egui::Pos2, egui::Vec2, bool)> {
    let saved = WindowPreferences::load(&storage.window())?;
    let (work, dpi) = crate::platform::monitor_for(saved.outer_rect()?)?;
    let scale = dpi as f32 / 96.0;
    let minimum = (
        (MIN_SIZE.0 * scale).round() as i32,
        (MIN_SIZE.1 * scale).round() as i32,
    );
    let p = saved.restore(work, dpi, minimum, window_frame)?;
    Some((
        egui::pos2(p.left as f32 / scale, p.top as f32 / scale),
        egui::vec2(
            p.client_width as f32 / scale,
            p.client_height as f32 / scale,
        ),
        saved.maximized,
    ))
}

pub use crate::projection::{Row, RowKey};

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
        id: u64,
        result: Result<Option<UpdateRelease>, UpdateError>,
    },
    UpdateProgress(u64, String),
    UpdateReady(u64, Result<PreparedUpdate, UpdateError>),
    Screenshot(Result<String, String>),
}

pub struct App {
    ctx: egui::Context,
    /// Where `data` and the reports live, chosen at startup.
    storage: Storage,
    /// Presets, folders, the selected preset and unsaved changes.
    workspace: Workspace,
    org: Organization,
    workshop: Arc<WorkshopNames>,
    /// Discovered mods with resolved metadata.
    catalog: Catalog,
    /// Cancels the current scan's background file-detail work.
    scan_cancel: Arc<AtomicBool>,
    /// Library rows for the last set of view inputs.
    row_cache: RowCache,
    online: bool,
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
    /// Drag auto-scroll for the library and load-order panes.
    library_scroll: panels::EdgeScroll,
    order_scroll: panels::EdgeScroll,
    /// Edition the library selection was last reconciled with.
    selection_game: String,
    dialog: Option<Dialog>,
    /// Error raised this frame; shown on top of (and then returns to) the current dialog.
    pending_error: Option<(String, String)>,
    /// Dialogs waiting under an error message, restored in order as messages close.
    stacked: Vec<Dialog>,
    tx: Sender<Background>,
    rx: Receiver<Background>,
    closing: Arc<AtomicBool>,
    icon: egui::TextureHandle,
    update_prefs: UpdatePreferences,
    available_update: Option<UpdateRelease>,
    /// Identity of the update check or download whose results are accepted.
    updates: UpdateRequests,
    allow_close: bool,
    /// Outer and client rectangles (points) of the normal window, with its pixels per point.
    normal_rect: Option<(egui::Rect, egui::Rect, f32)>,
    maximized: bool,
    frames: u64,
    smoke: Option<smoke::Smoke>,
    /// Process exit code reported by `run` (the smoke test sets it).
    outcome: Arc<Mutex<Result<i32, String>>>,
}

/// Keep only library selections that belong to `game`; categories stay selectable.
/// The range anchor is dropped when it no longer refers to a selectable row.
fn retain_for_edition(
    selection: &mut Vec<RowKey>,
    anchor: &mut Option<RowKey>,
    library: &[Mod],
    game: &str,
) {
    let keep = |key: &RowKey| match key {
        RowKey::Category(_) => true,
        RowKey::Mod(path) => library
            .iter()
            .any(|m| m.game == game && ModKey::new(&m.path) == *path),
    };
    selection.retain(keep);
    if !anchor.as_ref().is_some_and(keep) {
        *anchor = None;
    }
}

impl App {
    fn new(
        ctx: egui::Context,
        smoke_path: Option<PathBuf>,
        outcome: Arc<Mutex<Result<i32, String>>>,
        storage: Storage,
    ) -> Result<Self, String> {
        let workspace = Workspace::load(storage.presets())?;
        let listings = ListingOverrides::load(storage.listings())?;
        let org = Organization::load(storage.organization())?;
        let workshop = Arc::new(WorkshopNames::load(storage.workshop_cache()));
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
        let columns = Columns::load(
            ColumnVisibility::load(&storage.columns()),
            storage.columns(),
        );
        let update_prefs = UpdatePreferences::load(&storage.updates());
        let mut app = Self {
            ctx,
            storage,
            workspace,
            org,
            workshop,
            catalog: Catalog::new(listings),
            scan_cancel: Arc::new(AtomicBool::new(false)),
            row_cache: RowCache::default(),
            online,
            status: String::new(),
            search: String::new(),
            collapsed: HashSet::new(),
            search_collapsed: HashSet::new(),
            selection: Vec::new(),
            anchor: None,
            library_focus: false,
            order_selected: None,
            columns,
            split: 52.0,
            preview_expanded: false,
            drag: None,
            library_scroll: panels::EdgeScroll::default(),
            order_scroll: panels::EdgeScroll::default(),
            selection_game: String::new(),
            dialog: None,
            pending_error: None,
            stacked: Vec::new(),
            tx,
            rx,
            closing: Arc::new(AtomicBool::new(false)),
            icon,
            update_prefs,
            available_update: None,
            updates: UpdateRequests::default(),
            allow_close: false,
            normal_rect: None,
            maximized: false,
            frames: 0,
            smoke: smoke_path.map(smoke::Smoke::new),
            outcome,
        };
        app.scan();
        if app.online && app.update_prefs.check_on_launch {
            app.start_update_check(true);
        }
        Ok(app)
    }

    // ----- presets -------------------------------------------------------

    fn current_index(&self) -> Option<usize> {
        self.workspace.selected()
    }

    fn current(&self) -> Option<&Preset> {
        self.workspace.current()
    }

    fn current_game(&self) -> String {
        self.workspace.game()
    }

    /// Show the unsaved-changes reminder after an edit the workspace recorded.
    fn mark_dirty(&mut self) {
        self.workspace.mark_dirty();
        self.status = "Unsaved changes · Save preset, or launch to save automatically.".into();
    }

    fn after_edit(&mut self) {
        if self.workspace.is_dirty() {
            self.mark_dirty();
        }
    }

    fn select_preset(&mut self, index: usize) {
        self.workspace.select(index);
        self.order_selected = None;
    }

    fn new_preset(&mut self) {
        self.workspace.create();
        self.order_selected = None;
        self.mark_dirty();
    }

    fn duplicate_preset(&mut self) {
        if self.workspace.duplicate().is_some() {
            self.order_selected = None;
            self.mark_dirty();
        }
    }

    fn delete_preset(&mut self, index: usize) {
        if self.workspace.delete(index) {
            self.order_selected = None;
            self.mark_dirty();
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.workspace.save()?;
        self.status = format!("Presets saved · {}", self.workspace.path().display());
        Ok(())
    }

    /// The one add-to-preset action behind the button, double-click and menus.
    fn add_selected(&mut self) {
        let mods = self.selected_mods();
        let (added, skipped) = self.workspace.add_to_current(&mods);
        if added > 0 {
            self.order_selected = Some(0);
            self.mark_dirty();
        }
        if skipped > 0 {
            self.status = format!(
                "{skipped} selected mod(s) belong to the other edition and were not added."
            );
        }
    }

    /// Reconcile the library selection after the active edition changes, whether
    /// by selecting, creating or deleting a preset or by editing its edition.
    fn reconcile_selection(&mut self) {
        let game = self.current_game();
        if game == self.selection_game {
            return;
        }
        retain_for_edition(
            &mut self.selection,
            &mut self.anchor,
            self.catalog.entries(),
            &game,
        );
        self.selection_game = game;
    }

    fn move_order(&mut self, delta: isize) {
        if let Some(index) = self.order_selected
            && let Some(new) = self.workspace.move_entry(index, delta)
        {
            self.order_selected = Some(new);
            self.mark_dirty();
        }
    }

    fn remove_order(&mut self) {
        if let Some(index) = self.order_selected
            && let Some(next) = self.workspace.remove_entry(index)
        {
            self.order_selected = next;
            self.mark_dirty();
        }
    }

    /// The launch plan for display, from the last availability check.
    fn launch_preview(&self) -> Option<Result<crate::launcher::LaunchPlan, String>> {
        self.workspace.launch_preview(self.catalog.revision())
    }

    fn copy_command(&mut self) {
        match self.workspace.clipboard_command() {
            Ok(command) => {
                self.ctx.copy_text(command);
                self.status = "PowerShell launch command copied.".into();
            }
            Err(e) => self.error(e),
        }
    }

    fn launch(&mut self) {
        match self.workspace.launch(&mut crate::launcher::SystemProcesses) {
            Ok(name) => {
                self.status = format!(
                    "Launch requested: {name}. Steam must be running for the Steam edition."
                )
            }
            Err(e) => self.error(e),
        }
    }

    // ----- library -------------------------------------------------------

    fn scan(&mut self) {
        // Superseded file-detail work stops at its next check.
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.scan_cancel = Arc::new(AtomicBool::new(false));
        self.catalog
            .replace(library::scan(self.workspace.settings()), &self.workshop);
        self.refresh_presets();
        self.check_availability();
        self.status = if self.workspace.is_dirty() {
            "Unsaved changes · Save preset, or launch to save automatically.".into()
        } else {
            String::new()
        };
        self.start_file_details();
        if self.online {
            self.start_workshop_refresh();
        }
    }

    /// Snapshot which catalog and preset mods are installed, for painting.
    fn check_availability(&mut self) {
        let presets = self.workspace.presets();
        self.catalog
            .check_availability(presets.iter().flat_map(|p| p.mods.iter()));
    }

    /// Copy current display fields into every preset's matching entries.
    fn refresh_presets(&mut self) {
        self.workspace.refresh_display(&self.catalog);
    }

    fn start_file_details(&self) {
        let generation = self.catalog.generation();
        let paths: Vec<String> = self
            .catalog
            .entries()
            .iter()
            .map(|m| m.path.clone())
            .collect();
        let (tx, cancel, ctx) = (self.tx.clone(), self.scan_cancel.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let results: Vec<(String, FileDetails)> =
                library::read_all_file_details(paths, &cancel);
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Background::FileDetails(generation, results));
                ctx.request_repaint();
            }
        });
    }

    fn start_workshop_refresh(&self) {
        let generation = self.catalog.generation();
        let ids: Vec<String> = self
            .catalog
            .entries()
            .iter()
            .filter(|m| m.is_workshop())
            .map(|m| m.workshop_id.clone())
            .collect();
        let (tx, names, ctx) = (self.tx.clone(), self.workshop.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let warning = names.refresh(&ids);
            let _ = tx.send(Background::Workshop(generation, warning));
            ctx.request_repaint();
        });
    }

    fn start_update_check(&mut self, launch: bool) {
        let kind = if launch {
            RequestKind::LaunchCheck
        } else {
            RequestKind::Check
        };
        let ticket = self.updates.begin(kind);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = updater::check();
            let _ = tx.send(Background::UpdateCheck {
                id: ticket.id,
                result,
            });
            ctx.request_repaint();
        });
    }

    fn start_update_download(&mut self, release: UpdateRelease) {
        let ticket = self.updates.begin(RequestKind::Download);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx.clone();
            let last = Mutex::new(String::new());
            let id = ticket.id;
            let mut result = updater::download(
                &release,
                &move |text: String| {
                    let mut last = last.lock().unwrap();
                    if *last != text {
                        *last = text.clone();
                        let _ = progress_tx.send(Background::UpdateProgress(id, text));
                        progress_ctx.request_repaint();
                    }
                },
                &ticket.cancel,
            );
            // A download that finished after cancellation is abandoned here.
            if ticket.cancel.load(Ordering::Relaxed)
                && let Ok(prepared) = &result
            {
                updater::delete_work(&prepared.work);
                result = Err(UpdateError::Cancelled);
            }
            // The receiver is gone when the app closed; clean up our own staging.
            if let Err(std::sync::mpsc::SendError(Background::UpdateReady(_, Ok(prepared)))) =
                tx.send(Background::UpdateReady(id, result))
            {
                updater::delete_work(&prepared.work);
            }
            ctx.request_repaint();
        });
    }

    /// Updates dialog, whether shown or waiting under an error message.
    fn updates_dialog(&mut self) -> Option<&mut dialogs::UpdatesState> {
        self.dialog
            .iter_mut()
            .chain(self.stacked.iter_mut())
            .find_map(|d| match d {
                Dialog::Updates(u) => Some(u),
                _ => None,
            })
    }

    /// A dialog request is invalid once its Updates dialog was closed or replaced.
    fn reconcile_update_requests(&mut self) {
        let needs_dialog = matches!(
            self.updates.active_kind(),
            Some(RequestKind::Check | RequestKind::Download)
        );
        if needs_dialog && self.updates_dialog().is_none() {
            self.updates.cancel();
        }
    }

    fn poll_background(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Background::FileDetails(generation, results) => {
                    // Results from a superseded scan are ignored by the catalog.
                    self.catalog.accept_file_details(generation, results);
                }
                Background::Workshop(generation, warning)
                    if generation == self.catalog.generation() =>
                {
                    if self.catalog.accept_workshop(generation, &self.workshop) {
                        self.refresh_presets();
                    }
                    if let Some(warning) = warning {
                        self.status = warning.clone()
                            + if self.workspace.is_dirty() {
                                " · Unsaved preset changes"
                            } else {
                                ""
                            };
                        self.catalog.push_warning(warning);
                    }
                }
                Background::Workshop(..) => {}
                Background::UpdateCheck { id, result } => {
                    // Results of superseded checks, or of a closed dialog, are stale.
                    if let Some(kind) = self.updates.finish(id) {
                        self.update_checked(kind == RequestKind::LaunchCheck, result);
                    }
                }
                Background::UpdateProgress(id, text) => {
                    if self.updates.accepts(id)
                        && let Some(u) = self.updates_dialog()
                    {
                        u.message = text;
                    }
                }
                Background::UpdateReady(id, result) => match self.updates.finish(id) {
                    Some(_) => self.update_ready(result),
                    None => {
                        if let Ok(prepared) = result {
                            updater::delete_work(&prepared.work);
                        }
                    }
                },
                Background::Screenshot(result) => {
                    if let Some(smoke) = &mut self.smoke {
                        smoke.captured(result);
                    }
                }
            }
        }
    }

    fn library_index(&self, key: &ModKey) -> Option<usize> {
        self.catalog
            .entries()
            .iter()
            .position(|m| ModKey::new(&m.path) == *key)
    }

    /// Selected library mods in display order.
    fn selected_mods(&self) -> Vec<Mod> {
        self.selection
            .iter()
            .filter_map(|k| match k {
                RowKey::Mod(path) => self
                    .library_index(path)
                    .map(|i| self.catalog.entries()[i].clone()),
                RowKey::Category(_) => None,
            })
            .collect()
    }

    fn single_selected_mod(&self) -> Option<Mod> {
        match self.selection.as_slice() {
            [RowKey::Mod(path)] => self
                .library_index(path)
                .map(|i| self.catalog.entries()[i].clone()),
            _ => None,
        }
    }

    fn first_selected_mod(&self) -> Option<Mod> {
        self.selected_mods().into_iter().next()
    }

    /// The visible library rows, rebuilt only when one of their inputs changes.
    fn rows(&mut self) -> std::rc::Rc<Projection> {
        let game = self.current_game();
        let collapsed = if self.search.trim().is_empty() {
            &self.collapsed
        } else {
            &self.search_collapsed
        };
        let view = projection::View {
            game: &game,
            search: &self.search,
            sort: self.columns.sort,
            collapsed,
        };
        self.row_cache.get(&self.catalog, &self.org, &view)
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
        let Some(m) = self.first_selected_mod() else {
            return;
        };
        let result = workspace::folder_target(&m.path)
            .and_then(|folder| crate::platform::shell_open(&folder.to_string_lossy()));
        if let Err(e) = result {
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
        let warnings = self.catalog.warnings();
        let text = if warnings.is_empty() {
            "All available folders scanned successfully.\nMods without modinfo.json appear under their folder name or Workshop ID.".to_string()
        } else {
            warnings.join("\n\n")
        };
        self.dialog = Some(Dialog::message("Scan details", text));
    }

    fn move_to_category(&mut self, id: &str) {
        let paths: Vec<String> = self.selected_mods().into_iter().map(|m| m.path).collect();
        match self
            .org
            .move_mods(&paths, id, None, false, self.catalog.entries())
        {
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

    /// Completion of the active download. Only this path may save presets, start the
    /// installer or close the app.
    fn update_ready(&mut self, result: Result<PreparedUpdate, UpdateError>) {
        let failure = match result {
            Ok(prepared) if self.updates_dialog().is_none() => {
                updater::delete_work(&prepared.work);
                return;
            }
            Ok(prepared) => {
                let dirty = self.workspace.is_dirty();
                let outcome = update_flow::hand_off(
                    &prepared,
                    || if dirty { self.save() } else { Ok(()) },
                    PreparedUpdate::start_installer,
                    updater::delete_work,
                );
                match outcome {
                    Ok(()) => {
                        self.allow_close = true;
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        return;
                    }
                    Err(e) => e,
                }
            }
            Err(UpdateError::Cancelled) => return,
            Err(e) => e.to_string(),
        };
        if let Some(u) = self.updates_dialog() {
            u.busy = false;
            u.message =
                "Couldn't prepare the update. Your current installation has not been changed."
                    .into();
            u.notes = failure;
        }
    }

    // ----- window --------------------------------------------------------

    fn track_window(&mut self) {
        let (outer, inner, maximized, minimized, ppp) = self.ctx.input(|i| {
            let v = i.viewport();
            (
                v.outer_rect,
                v.inner_rect,
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
                v.native_pixels_per_point.unwrap_or(1.0),
            )
        });
        if minimized {
            return;
        }
        self.maximized = maximized;
        if let (Some(outer), Some(inner), false) = (outer, inner, maximized) {
            self.normal_rect = Some((outer, inner, ppp));
        }
    }

    fn save_window(&mut self) {
        if self.smoke.is_some() {
            return; // Smoke tests never write the user's window placement.
        }
        let path = self.storage.window();
        let prefs = match self.normal_rect {
            Some((outer, inner, ppp)) => {
                let px = |v: f32| (v * ppp).round() as i32;
                WindowPreferences {
                    x: px(outer.left()),
                    y: px(outer.top()),
                    width: px(outer.width()),
                    height: px(outer.height()),
                    dpi: (96.0 * ppp).round() as i32,
                    maximized: self.maximized,
                    client_width: Some(px(inner.width())),
                    client_height: Some(px(inner.height())),
                }
            }
            // Opened maximized and never restored: keep the saved normal bounds.
            None => match WindowPreferences::load(&path) {
                Some(previous) => WindowPreferences {
                    maximized: self.maximized,
                    ..previous
                },
                None => return,
            },
        };
        let _ = crate::storage::write_json(&prefs, &path);
    }

    fn handle_close(&mut self) {
        if !self.ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.workspace.is_dirty() && !self.allow_close {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !matches!(self.dialog, Some(Dialog::SaveBeforeClose)) {
                self.dialog = Some(Dialog::SaveBeforeClose);
            }
            return;
        }
        self.closing.store(true, Ordering::Relaxed);
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.save_window();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_changes_reconcile_selection() {
        let m = |path: &str, game: &str| Mod {
            path: path.into(),
            game: game.into(),
            ..Mod::default()
        };
        let library = [
            m("C:\\foc", crate::model::FOC),
            m("C:\\eaw", crate::model::EAW),
        ];
        let foc = RowKey::Mod(ModKey::new("C:\\foc"));
        let eaw = RowKey::Mod(ModKey::new("C:\\eaw"));
        let heading = RowKey::Category("uncategorized".into());
        // FoC -> EaW drops the FoC mod and its anchor.
        let mut selection = vec![foc.clone(), heading.clone(), eaw.clone()];
        let mut anchor = Some(foc.clone());
        retain_for_edition(&mut selection, &mut anchor, &library, crate::model::EAW);
        assert_eq!(selection, [heading.clone(), eaw.clone()]);
        assert_eq!(anchor, None);
        // EaW -> FoC keeps a category anchor.
        let mut anchor = Some(heading.clone());
        retain_for_edition(&mut selection, &mut anchor, &library, crate::model::FOC);
        assert_eq!(selection, std::slice::from_ref(&heading));
        assert_eq!(anchor, Some(heading));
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
        self.reconcile_selection();
        self.draw(ui);
        self.show_dialog();
        self.flush_pending_error();
        self.reconcile_update_requests();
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
    use std::time::{Duration, Instant};

    /// How long one screenshot may take before it is recorded as failed.
    pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(20);

    pub struct Smoke {
        pub path: PathBuf,
        pub step: usize,
        pub wait: u32,
        /// When the pending screenshot was requested.
        pub pending: Option<Instant>,
        pub results: Vec<String>,
    }

    impl Smoke {
        pub fn new(path: PathBuf) -> Self {
            Self {
                path,
                step: 0,
                wait: 0,
                pending: None,
                results: Vec::new(),
            }
        }
        pub fn captured(&mut self, result: Result<String, String>) {
            self.pending = None;
            self.results.push(match result {
                Ok(file) => format!("PASS: Rendered {file}"),
                Err(e) => format!("FAIL: {e}"),
            });
            self.step += 1;
            self.wait = 0;
        }
        /// Record a screenshot that never arrived so the run always finishes.
        pub fn check_timeout(&mut self, name: &str, now: Instant) {
            if self
                .pending
                .is_some_and(|started| now.duration_since(started) > CAPTURE_TIMEOUT)
            {
                self.captured(Err(format!("{name} was not captured in time")));
            }
        }
        /// Success needs every expected screenshot and a written result file.
        pub fn exit_code(&self, expected: usize, results_written: bool) -> i32 {
            let passed = self
                .results
                .iter()
                .filter(|r| r.starts_with("PASS"))
                .count();
            if results_written && passed == expected && passed == self.results.len() {
                0
            } else {
                1
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn exit_code_follows_captures_and_results_file() {
            let mut smoke = Smoke::new(PathBuf::from("ui-preview.png"));
            smoke.captured(Ok("a.png".into()));
            smoke.captured(Ok("b.png".into()));
            assert_eq!(smoke.exit_code(2, true), 0);
            assert_eq!(smoke.exit_code(2, false), 1, "unwritten results fail");
            assert_eq!(smoke.exit_code(3, true), 1, "missing capture fails");
            smoke.captured(Err("broken".into()));
            assert_eq!(smoke.exit_code(3, true), 1, "failed capture fails");
        }

        #[test]
        fn stalled_capture_times_out() {
            let mut smoke = Smoke::new(PathBuf::from("ui-preview.png"));
            let start = Instant::now();
            smoke.pending = Some(start);
            smoke.check_timeout("ui-preview.png", start + Duration::from_secs(1));
            assert!(smoke.pending.is_some());
            smoke.check_timeout("ui-preview.png", start + CAPTURE_TIMEOUT * 2);
            assert!(smoke.pending.is_none());
            assert_eq!(smoke.step, 1);
            assert!(smoke.results[0].starts_with("FAIL"));
        }
    }
}

impl App {
    fn smoke_step(&mut self) {
        let ctx = self.ctx.clone();
        ctx.request_repaint();
        let Some(smoke) = &mut self.smoke else { return };
        let shots = [
            "ui-preview.png",
            "listing-editor-preview.png",
            "folders-preview.png",
            "updates-preview.png",
            "command-expanded-preview.png",
        ];
        if smoke.pending.is_some() {
            let name = shots.get(smoke.step).copied().unwrap_or("screenshot");
            smoke.check_timeout(name, std::time::Instant::now());
            if smoke.pending.is_some() {
                return;
            }
        }
        smoke.wait += 1;
        if smoke.wait < 8 {
            return;
        }
        let step = smoke.step;
        let directory = smoke.path.parent().map(PathBuf::from).unwrap_or_default();
        if step >= shots.len() {
            let results = smoke.results.join("\n") + "\n";
            let written = std::fs::write(directory.join("smoke-test-results.txt"), results).is_ok();
            *self.outcome.lock().unwrap() = Ok(smoke.exit_code(shots.len(), written));
            self.allow_close = true;
            self.workspace.discard_changes();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if smoke.wait == 8 {
            // Arrange the state for this screenshot, then capture a few frames later.
            match step {
                0 => {
                    if let Some(m) = self
                        .catalog
                        .entries()
                        .iter()
                        .find(|m| m.game == self.current_game())
                    {
                        self.selection = vec![RowKey::Mod(ModKey::new(&m.path))];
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
                2 => self.dialog = Some(Dialog::folders(self.workspace.settings())),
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
        smoke.pending = Some(std::time::Instant::now());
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
