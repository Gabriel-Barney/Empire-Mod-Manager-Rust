//! Modal dialogs.

use super::theme::{self, Tone};
use super::{App, RowKey, TITLE};
use crate::model::{ListingDetails, Mod, Settings};
use crate::updater::{self, UpdateError, UpdateRelease};
use crate::util::ModKey;
use egui::{Id, RichText, Ui, vec2};

pub struct UpdatesState {
    pub release: Option<UpdateRelease>,
    pub headline: String,
    pub message: String,
    pub notes: String,
    pub busy: bool,
    pub needs_check: bool,
}

impl UpdatesState {
    fn show_release(&mut self) {
        match &self.release {
            None => {
                self.headline = "Program updates".into();
                self.message = "Check GitHub for the latest published release.".into();
                self.notes.clear();
            }
            Some(release) => {
                self.headline = format!("Version {} is available", release.version);
                self.message = "The update will save your preset changes and restart the program. Your presets and settings will be kept.".into();
                self.notes = if release.notes.trim().is_empty() {
                    "No release notes were provided.".into()
                } else {
                    release.notes.clone()
                };
            }
        }
    }

    pub fn finish_check(&mut self, result: Result<Option<UpdateRelease>, UpdateError>) {
        self.busy = false;
        match result {
            Ok(release) => {
                let none = release.is_none();
                self.release = release;
                self.show_release();
                if none {
                    self.headline = "You're up to date".into();
                    self.message = "No newer stable release is available.".into();
                }
            }
            Err(UpdateError::InvalidRelease(e)) => {
                self.message = "The published release is missing valid update files. Open GitHub releases for details.".into();
                self.notes = e;
            }
            Err(UpdateError::Other(e)) => {
                self.message = "Couldn't check for updates. Please try again later.".into();
                self.notes = e;
            }
            Err(UpdateError::Cancelled) => self.show_release(),
        }
    }
}

pub enum Confirm {
    DeletePreset(usize),
    DeleteCategory(String),
}

pub enum Dialog {
    Message {
        title: String,
        text: String,
    },
    Confirm {
        title: String,
        text: String,
        action: Confirm,
    },
    SaveBeforeClose,
    Folders {
        game: String,
        workshop: String,
    },
    Listing {
        path: String,
        name: String,
        version: String,
        mod_type: String,
    },
    Category {
        id: Option<String>,
        name: String,
    },
    Updates(UpdatesState),
}

impl Dialog {
    pub fn message(title: &str, text: String) -> Self {
        Dialog::Message {
            title: title.into(),
            text,
        }
    }
    pub fn confirm_delete_preset(index: usize, name: &str) -> Self {
        Dialog::Confirm {
            title: "Delete preset".into(),
            text: format!("Delete preset '{name}'? Mod files remain installed."),
            action: Confirm::DeletePreset(index),
        }
    }
    pub fn confirm_delete_category(id: String, name: &str) -> Self {
        Dialog::Confirm {
            title: "Delete category".into(),
            text: format!("Delete '{name}' and move its mods to Uncategorized?"),
            action: Confirm::DeleteCategory(id),
        }
    }
    pub fn folders(settings: &Settings) -> Self {
        Dialog::Folders {
            game: settings.game_root.clone(),
            workshop: settings.workshop_roots.join("\n"),
        }
    }
    pub fn listing(m: &Mod) -> Self {
        Dialog::Listing {
            path: m.path.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            mod_type: m.mod_type.clone(),
        }
    }
    pub fn category(id: Option<String>, name: &str) -> Self {
        Dialog::Category {
            id,
            name: name.into(),
        }
    }
    pub fn updates(release: Option<UpdateRelease>) -> Self {
        let needs_check = release.is_none();
        let mut state = UpdatesState {
            release,
            headline: String::new(),
            message: String::new(),
            notes: String::new(),
            busy: false,
            needs_check,
        };
        state.show_release();
        Dialog::Updates(state)
    }
}

enum Outcome {
    Keep,
    Close,
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::semibold(13.0))
            .color(theme::TEXT),
    );
    ui.add_space(6.0);
}

fn caption(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .font(theme::regular(9.0))
            .color(theme::MUTED),
    );
}

fn field(ui: &mut Ui, text: &mut String, id: &str, hint: &str) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::hover());
    theme::text_input(ui, rect, text, hint, false, true, id)
}

fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        add(ui);
    });
}

impl App {
    pub(super) fn show_dialog(&mut self) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let ctx = self.ctx.clone();
        let width = match &dialog {
            Dialog::Folders { .. } => 700.0,
            Dialog::Updates(_) => 580.0,
            Dialog::Listing { .. } => 530.0,
            _ => 440.0,
        };
        let frame = egui::Frame::new()
            .fill(theme::PANEL)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(10)
            .inner_margin(22);
        let modal = egui::Modal::new(Id::unique("dialog"))
            .frame(frame)
            .backdrop_color(egui::Color32::from_black_alpha(150));
        let mut outcome = Outcome::Keep;
        let response = modal.show(&ctx, |ui| {
            ui.set_width(width);
            outcome = self.dialog_body(ui, &mut dialog);
        });
        let escape = response.should_close() && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let busy = matches!(&dialog, Dialog::Updates(u) if u.busy);
        if matches!(outcome, Outcome::Keep) && !(escape && !busy) {
            // Keep the dialog unless a new one replaced it during this frame.
            if self.dialog.is_none() {
                self.dialog = Some(dialog);
            }
        } else if let (Dialog::SaveBeforeClose, true) = (&dialog, escape) {
            // Escape cancels closing.
        }
    }

    fn dialog_body(&mut self, ui: &mut Ui, dialog: &mut Dialog) -> Outcome {
        match dialog {
            Dialog::Message {
                title: heading,
                text,
            } => {
                title(ui, heading);
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(text.as_str())
                                .font(theme::regular(10.0))
                                .color(theme::TEXT),
                        );
                    });
                let mut close = false;
                buttons(ui, |ui| {
                    close = theme::button(ui, "OK", Tone::Amber, true).clicked()
                });
                if close || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    Outcome::Close
                } else {
                    Outcome::Keep
                }
            }
            Dialog::Confirm {
                title: heading,
                text,
                action,
            } => {
                title(ui, heading);
                ui.label(RichText::new(text.as_str()).font(theme::regular(10.0)));
                let (mut yes, mut no) = (false, false);
                buttons(ui, |ui| {
                    yes = theme::button(ui, "Yes", Tone::Amber, true).clicked();
                    no = theme::button(ui, "No", Tone::Normal, true).clicked();
                });
                if yes {
                    match action {
                        Confirm::DeletePreset(index) => self.delete_preset(*index),
                        Confirm::DeleteCategory(id) => match self.org.delete(id) {
                            Ok(()) => {
                                self.selection.clear();
                                self.status =
                                    "Category deleted. Its mods moved to Uncategorized.".into();
                            }
                            Err(e) => self.error(e),
                        },
                    }
                }
                if yes || no {
                    Outcome::Close
                } else {
                    Outcome::Keep
                }
            }
            Dialog::SaveBeforeClose => {
                title(ui, TITLE);
                ui.label(
                    RichText::new("Save your preset changes before closing?")
                        .font(theme::regular(10.0)),
                );
                let (mut yes, mut no, mut cancel) = (false, false, false);
                buttons(ui, |ui| {
                    yes = theme::button(ui, "Save", Tone::Amber, true).clicked();
                    no = theme::button(ui, "Don't save", Tone::Normal, true).clicked();
                    cancel = theme::button(ui, "Cancel", Tone::Normal, true).clicked();
                });
                if yes {
                    match self.save() {
                        Ok(()) => self.close_now(),
                        Err(e) => self.error(e),
                    }
                    return Outcome::Close;
                }
                if no {
                    self.close_now();
                    return Outcome::Close;
                }
                if cancel {
                    Outcome::Close
                } else {
                    Outcome::Keep
                }
            }
            Dialog::Folders { game, workshop } => self.folders_body(ui, game, workshop),
            Dialog::Listing {
                path,
                name,
                version,
                mod_type,
            } => self.listing_body(ui, path, name, version, mod_type),
            Dialog::Category { id, name } => {
                title(
                    ui,
                    if id.is_none() {
                        "New category"
                    } else {
                        "Rename category"
                    },
                );
                caption(ui, "Category name");
                let response = field(ui, name, "category-name", "Category name");
                if ui.memory(|m| m.focused().is_none()) {
                    response.request_focus();
                }
                let (mut save, mut cancel) = (false, false);
                buttons(ui, |ui| {
                    save = theme::button(ui, "Save", Tone::Amber, true).clicked();
                    cancel = theme::button(ui, "Cancel", Tone::Normal, true).clicked();
                });
                save |= ui.input(|i| i.key_pressed(egui::Key::Enter));
                if save {
                    let result = match id.as_deref() {
                        Some(id) => self.org.rename(id, name),
                        None => self.org.create(name),
                    };
                    match result {
                        Ok(()) => {
                            self.status = "Category saved.".into();
                            return Outcome::Close;
                        }
                        Err(e) => {
                            self.error(e);
                            return Outcome::Keep;
                        }
                    }
                }
                if cancel {
                    Outcome::Close
                } else {
                    Outcome::Keep
                }
            }
            Dialog::Updates(state) => self.updates_body(ui, state),
        }
    }

    fn close_now(&mut self) {
        self.allow_close = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn folders_body(&mut self, ui: &mut Ui, game: &mut String, workshop: &mut String) -> Outcome {
        title(ui, "Game and Workshop folders");
        caption(ui, "Game installation (contains corruption and GameData)");
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(
                vec2(ui.available_width() - 125.0, 36.0),
                egui::Sense::hover(),
            );
            theme::text_input(ui, rect, game, "Game folder", false, true, "game-root");
            if theme::button(ui, "Browse…", Tone::Normal, true).clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_title("Choose the game installation folder")
                    .pick_folder()
            {
                *game = folder.to_string_lossy().into();
            }
        });
        ui.add_space(8.0);
        caption(
            ui,
            "Workshop folders: one per line, ending in workshop\\content\\32470.\nLocal mods are found in corruption\\Mods and GameData\\Mods.",
        );
        let frame = egui::Frame::new()
            .fill(theme::INPUT)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(7)
            .inner_margin(8);
        frame.show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(110.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(workshop)
                            .id(Id::unique("workshop-roots"))
                            .frame(egui::Frame::NONE)
                            .font(theme::regular(9.5))
                            .desired_width(f32::INFINITY)
                            .desired_rows(4),
                    );
                });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if theme::button(ui, "Add folder…", Tone::Normal, true).clicked()
                && let Some(folder) = rfd::FileDialog::new()
                    .set_title("Add a Workshop content folder")
                    .pick_folder()
            {
                if !workshop.trim().is_empty() {
                    workshop.push('\n');
                }
                workshop.push_str(&folder.to_string_lossy());
            }
            if theme::button(ui, "Auto-detect", Tone::Normal, true).clicked() {
                let found = Settings::detect();
                *game = found.game_root;
                *workshop = found.workshop_roots.join("\n");
            }
        });
        ui.add_space(6.0);
        caption(
            ui,
            "Names come from modinfo.json when available. Steam manages downloads.\nPreset files are stored in the manager's data folder.",
        );
        let (mut apply, mut cancel) = (false, false);
        buttons(ui, |ui| {
            apply = theme::button(ui, "Apply", Tone::Amber, true).clicked();
            cancel = theme::button(ui, "Cancel", Tone::Normal, true).clicked();
        });
        if apply {
            if let Err(e) = self.workspace.apply_folders(game, workshop) {
                self.error_after("Check folders", &e);
                return Outcome::Keep;
            }
            self.mark_dirty();
            self.scan();
            return Outcome::Close;
        }
        if cancel {
            Outcome::Close
        } else {
            Outcome::Keep
        }
    }

    /// Show an error on top of the current dialog by replacing it after this frame.
    fn error_after(&mut self, heading: &str, text: &str) {
        self.pending_error = Some((heading.to_string(), text.to_string()));
    }

    fn listing_body(
        &mut self,
        ui: &mut Ui,
        path: &str,
        name: &mut String,
        version: &mut String,
        mod_type: &mut String,
    ) -> Outcome {
        title(ui, "Edit mod listing");
        caption(
            ui,
            "Custom labels apply throughout the manager and survive rescans.\nChanges are saved immediately; mod files are not edited.",
        );
        ui.add_space(6.0);
        caption(ui, "Display name");
        field(ui, name, "listing-name", "Display name");
        ui.add_space(4.0);
        caption(ui, "Version");
        field(ui, version, "listing-version", "Version");
        caption(
            ui,
            "Use any version label, such as 3.5, beta, or my custom build.\nLeave the version empty to hide it.",
        );
        ui.add_space(4.0);
        caption(ui, "Mod type (choose or enter your own)");
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(
                vec2(ui.available_width() - 60.0, 36.0),
                egui::Sense::hover(),
            );
            theme::text_input(
                ui,
                rect,
                mod_type,
                "Unspecified",
                false,
                true,
                "listing-type",
            );
            let choose = theme::button(ui, "▾", Tone::Normal, true);
            egui::Popup::menu(&choose).show(|ui| {
                for option in ["Main mod", "Submod", "Compatibility patch", "Utility"] {
                    if ui.button(option).clicked() {
                        *mod_type = option.into();
                        ui.close();
                    }
                }
            });
        });
        let (mut save, mut reset, mut cancel) = (false, false, false);
        buttons(ui, |ui| {
            save = theme::button(ui, "Save listing", Tone::Amber, true).clicked();
            reset = theme::button(ui, "Reset to detected", Tone::Normal, true).clicked();
            cancel = theme::button(ui, "Cancel", Tone::Normal, true).clicked();
        });
        if save && name.trim().is_empty() {
            self.error_after("Edit mod listing", "Enter a display name.");
            return Outcome::Keep;
        }
        if save || reset {
            let details = save.then(|| ListingDetails {
                name: name.clone(),
                version: version.clone(),
                mod_type: mod_type.clone(),
            });
            // Persists first; the label changes without scanning or touching mod files.
            match self.catalog.set_override(path, details) {
                Ok(()) => {
                    self.refresh_presets();
                    self.selection = vec![RowKey::Mod(ModKey::new(path))];
                    self.status = if save {
                        "Custom name and version saved."
                    } else {
                        "Detected name and version restored."
                    }
                    .to_string()
                        + if self.workspace.is_dirty() {
                            " · Preset changes are still unsaved."
                        } else {
                            ""
                        };
                }
                Err(e) => {
                    // Keep the draft open under the error so nothing typed is lost.
                    self.error_after("Edit mod listing", &e);
                    return Outcome::Keep;
                }
            }
            return Outcome::Close;
        }
        if cancel {
            Outcome::Close
        } else {
            Outcome::Keep
        }
    }

    fn updates_body(&mut self, ui: &mut Ui, state: &mut super::dialogs::UpdatesState) -> Outcome {
        if state.needs_check {
            state.needs_check = false;
            state.busy = true;
            state.message = "Checking GitHub for a newer release…".into();
            self.start_update_check(false);
        }
        ui.label(
            RichText::new(state.headline.as_str())
                .font(theme::semibold(16.0))
                .color(theme::AMBER),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(state.message.as_str())
                .font(theme::regular(10.0))
                .color(theme::MUTED),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("Installed version: {}", updater::current_version()))
                .font(theme::regular(10.0))
                .color(theme::MUTED),
        );
        if ui
            .link(
                RichText::new("GitHub releases · Gabriel-Barney / Empire-Mod-Manager-Rust")
                    .color(theme::SELECTED_MOD_EDGE),
            )
            .clicked()
        {
            let _ = crate::platform::shell_open(&format!("{}/releases", updater::REPOSITORY_URL));
        }
        ui.add_space(6.0);
        let frame = egui::Frame::new()
            .fill(theme::INPUT)
            .stroke(egui::Stroke::new(1.0, theme::BORDER))
            .corner_radius(7)
            .inner_margin(10);
        frame.show(ui, |ui| {
            ui.set_min_height(150.0);
            egui::ScrollArea::vertical()
                .max_height(190.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut notes = state.notes.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut notes)
                            .frame(egui::Frame::NONE)
                            .font(theme::regular(9.5))
                            .desired_width(f32::INFINITY),
                    );
                });
        });
        ui.add_space(6.0);
        if state.busy {
            ui.add(
                egui::ProgressBar::new(0.0)
                    .animate(true)
                    .desired_height(6.0),
            );
            ui.ctx().request_repaint();
        }
        let mut check = self.update_prefs.check_on_launch;
        if ui
            .checkbox(&mut check, "Check for updates when the program starts")
            .changed()
        {
            let previous = self.update_prefs.check_on_launch;
            self.update_prefs.check_on_launch = check;
            if let Err(e) = self.update_prefs.save(&self.storage.updates()) {
                self.update_prefs.check_on_launch = previous;
                state.message = format!("Couldn't save the update preference: {e}");
            }
        }
        let (mut check_now, mut install, mut close) = (false, false, false);
        buttons(ui, |ui| {
            check_now = theme::button(ui, "Check now", Tone::Normal, !state.busy).clicked();
            install = theme::button(
                ui,
                "Update and restart",
                Tone::Amber,
                !state.busy && state.release.is_some(),
            )
            .clicked();
            close = theme::button(
                ui,
                if state.busy { "Cancel" } else { "Close" },
                Tone::Normal,
                true,
            )
            .clicked();
        });
        if check_now {
            state.busy = true;
            state.message = "Checking GitHub for a newer release…".into();
            self.start_update_check(false);
        }
        if install && let Some(release) = state.release.clone() {
            state.busy = true;
            state.message = "Downloading and verifying the update…".into();
            self.start_update_download(release);
        }
        if close { Outcome::Close } else { Outcome::Keep }
    }

    /// Present an error raised while a dialog was open; when messages close, the
    /// dialogs beneath them return in order.
    pub(super) fn flush_pending_error(&mut self) {
        if let Some((heading, text)) = self.pending_error.take() {
            present(
                &mut self.dialog,
                &mut self.stacked,
                Dialog::message(&heading, text),
            );
        }
        restore(&mut self.dialog, &mut self.stacked);
    }
}

/// Show `message` above the current dialog, which waits on `stack`.
fn present<D>(current: &mut Option<D>, stack: &mut Vec<D>, message: D) {
    if let Some(previous) = current.take() {
        stack.push(previous);
    }
    *current = Some(message);
}

/// Once nothing is shown, bring back the most recently covered dialog.
fn restore<D>(current: &mut Option<D>, stack: &mut Vec<D>) {
    if current.is_none() {
        *current = stack.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_stack_above_the_draft_and_unwind() {
        let (mut current, mut stack) = (Some("draft"), Vec::new());
        present(&mut current, &mut stack, "first error");
        present(&mut current, &mut stack, "second error");
        assert_eq!(current, Some("second error"));
        for expected in ["first error", "draft"] {
            current = None; // The user dismisses the message.
            restore(&mut current, &mut stack);
            assert_eq!(current, Some(expected));
        }
        restore(&mut current, &mut stack);
        assert_eq!(current, Some("draft"), "a shown dialog is left alone");
        current = None;
        restore(&mut current, &mut stack);
        assert_eq!(current, None);
    }
}
