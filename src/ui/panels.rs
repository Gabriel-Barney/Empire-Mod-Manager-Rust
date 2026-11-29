//! Window layout: header, saved presets, preset configuration and status bar.

use super::theme::{self, HAlign, Tone};
use super::{App, Drag, dialogs::Dialog};
use crate::game::GameEdition;
use crate::model;
use egui::{Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// Split `rect` into rows from the top: positive values are fixed heights,
/// `-1.0` takes the remaining space (only one fill row is allowed).
fn rows(rect: Rect, heights: &[f32]) -> Vec<Rect> {
    let fixed: f32 = heights.iter().filter(|h| **h >= 0.0).sum();
    let fill = (rect.height() - fixed).max(0.0);
    let mut y = rect.top();
    heights
        .iter()
        .map(|h| {
            let height = if *h < 0.0 { fill } else { *h };
            let r = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), height));
            y += height;
            r
        })
        .collect()
}

/// Split horizontally by fractions.
fn columns(rect: Rect, fractions: &[f32], gap: f32) -> Vec<Rect> {
    let total_gap = gap * (fractions.len().saturating_sub(1)) as f32;
    let width = rect.width() - total_gap;
    let mut x = rect.left();
    fractions
        .iter()
        .map(|f| {
            let w = width * f;
            let r = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
            x += w + gap;
            r
        })
        .collect()
}

/// Shrink vertically by a margin (button rows use 3px top/bottom margins).
fn vmargin(rect: Rect, margin: f32) -> Rect {
    rect.shrink2(vec2(0.0, margin))
}

impl App {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, theme::CANVAS);
        let area = full.shrink(24.0);
        let parts = rows(area, &[122.0, -1.0, 34.0]);
        self.header(ui, parts[0]);
        let content = parts[1];
        let left = Rect::from_min_size(content.min, vec2(224.0, content.height()));
        let rest = Rect::from_min_max(pos2(left.right() + 16.0, content.top()), content.max);
        let available = rest.width() - 16.0;
        let min_left = 400f32.min(available / 2.0);
        let min_right = 360f32.min(available / 2.0);
        let mut library_width =
            (available * self.split / 100.0).clamp(min_left, (available - min_right).max(min_left));
        // Divider between the library and the preset configuration.
        let divider = Rect::from_min_size(
            pos2(rest.left() + library_width, rest.top()),
            vec2(16.0, rest.height()),
        );
        let response = ui.interact(divider, ui.scope_id().with("panel-divider"), Sense::drag());
        if response.dragged()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            library_width = (pointer.x - rest.left() - 8.0)
                .clamp(min_left, (available - min_right).max(min_left));
            self.split = 100.0 * library_width / available.max(1.0);
        }
        let response = response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let grip = if response.dragged() || response.hovered() {
            theme::AMBER
        } else {
            theme::BORDER
        };
        let divider = Rect::from_min_size(
            pos2(rest.left() + library_width, rest.top()),
            vec2(16.0, rest.height()),
        );
        let c = divider.center();
        ui.painter().line_segment(
            [pos2(c.x, c.y - 14.0), pos2(c.x, c.y + 14.0)],
            Stroke::new(2.0, grip),
        );
        let middle = Rect::from_min_size(rest.min, vec2(library_width, rest.height()));
        let right = Rect::from_min_max(pos2(divider.right(), rest.top()), rest.max);
        self.presets_card(ui, left);
        self.library_card(ui, middle);
        self.configuration_card(ui, right);
        theme::text_in(
            ui,
            parts[2],
            &self.status,
            theme::regular(10.0),
            theme::MUTED,
            HAlign::Left,
        );
    }

    fn header(&mut self, ui: &mut Ui, rect: Rect) {
        let brand = Rect::from_min_max(rect.min, pos2(rect.right() - 512.0, rect.bottom()));
        let summary = Rect::from_min_max(
            pos2(brand.right(), rect.top()),
            pos2(rect.right() - 202.0, rect.bottom()),
        );
        let actions = Rect::from_min_max(pos2(summary.right(), rect.top()), rect.max);
        let p = ui.painter();
        if brand.width() > 650.0 {
            let center = pos2(brand.right() - 105.0, brand.top() + 51.0);
            let orbit = Stroke::new(1.0, theme::ORBIT);
            // Dashed outer orbit.
            let steps = 48;
            for i in (0..steps).step_by(2) {
                let a0 = i as f32 / steps as f32 * std::f32::consts::TAU;
                let a1 = (i as f32 + 1.0) / steps as f32 * std::f32::consts::TAU;
                let point = |a: f32| pos2(center.x + 92.0 * a.cos(), center.y + 40.0 * a.sin());
                p.line_segment([point(a0), point(a1)], orbit);
            }
            p.circle_stroke(center, 48.0, orbit);
            p.circle_stroke(center, 31.0, orbit);
            p.circle_filled(center, 18.0, theme::ELEVATED);
            p.circle_filled(
                center + vec2(5.0, 5.0),
                13.0,
                theme::lighten(theme::CANVAS, 0.05).gamma_multiply(0.7),
            );
            p.circle_filled(center + vec2(43.5, -17.5), 2.5, theme::AMBER);
            for i in 0..12 {
                let x = center.x + ((i * 47 % 190) as f32 - 95.0);
                let y = brand.top() + 12.0 + (i * 23 % 84) as f32;
                p.circle_filled(pos2(x, y), 0.6, theme::MUTED);
            }
        }
        let icon = Rect::from_min_size(brand.min + vec2(0.0, 20.0), vec2(62.0, 62.0));
        p.image(
            self.icon.id(),
            icon,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        let text_left = brand.left() + 76.0;
        let line = |top: f32, height: f32| {
            Rect::from_min_max(
                pos2(text_left, brand.top() + top),
                pos2(brand.right(), brand.top() + top + height),
            )
        };
        theme::text_in(
            ui,
            line(10.0, 18.0),
            "STAR WARS  /  EMPIRE AT WAR",
            theme::semibold(8.0),
            theme::AMBER,
            HAlign::Left,
        );
        theme::text_in(
            ui,
            line(29.0, 40.0),
            "Empire Mod Manager",
            theme::semibold(23.0),
            theme::TEXT,
            HAlign::Left,
        );
        theme::text_in(
            ui,
            line(73.0, 22.0),
            "Your galaxy. Your rules. Your next campaign.",
            theme::regular(9.5),
            theme::MUTED,
            HAlign::Left,
        );

        // Live library counters.
        let tiles = Rect::from_min_max(
            summary.min + vec2(8.0, 12.0),
            summary.max - vec2(14.0, 23.0),
        );
        let library = self.catalog.entries();
        let workshop = library.iter().filter(|m| m.is_workshop()).count();
        let values = [
            (library.len(), "INSTALLED"),
            (self.workspace.presets().len(), "PRESETS"),
            (workshop, "WORKSHOP"),
        ];
        let width = tiles.width() / 3.0;
        for (i, (value, caption)) in values.iter().enumerate() {
            let tile = Rect::from_min_size(
                pos2(tiles.left() + i as f32 * width, tiles.top() + 7.0),
                vec2(width - 8.0, tiles.height() - 14.0),
            );
            ui.painter().rect(
                tile,
                9,
                theme::PANEL,
                Stroke::new(1.0, theme::BORDER),
                StrokeKind::Inside,
            );
            let number = Rect::from_min_size(tile.min + vec2(0.0, 4.0), vec2(tile.width(), 32.0));
            let color = if i == 1 { theme::AMBER } else { theme::TEXT };
            theme::text_in(
                ui,
                number,
                &format!("{value:02}"),
                theme::semibold(19.0),
                color,
                HAlign::Center,
            );
            let label = Rect::from_min_size(tile.min + vec2(0.0, 39.0), vec2(tile.width(), 19.0));
            theme::text_in(
                ui,
                label,
                caption,
                theme::regular(8.0),
                theme::MUTED,
                HAlign::Center,
            );
        }

        // Folders / Rescan / Updates.
        let actions =
            Rect::from_min_max(actions.min + vec2(0.0, 12.0), actions.max - vec2(0.0, 24.0));
        let halves = rows(actions, &[actions.height() / 2.0, actions.height() / 2.0]);
        let top = columns(halves[0], &[0.5, 0.5], 0.0);
        if theme::button_at(
            ui,
            vmargin(top[0], 3.0).with_max_x(top[0].right() - 6.0),
            "Folders",
            Tone::Normal,
            true,
        )
        .clicked()
        {
            self.dialog = Some(Dialog::folders(self.workspace.settings()));
        }
        if theme::button_at(
            ui,
            vmargin(top[1], 3.0).with_max_x(top[1].right() - 6.0),
            "↻  Rescan",
            Tone::Normal,
            true,
        )
        .clicked()
        {
            self.scan();
        }
        let (label, tone) = match &self.available_update {
            Some(release) => (format!("Update to {}", release.version), Tone::Amber),
            None => ("Updates".to_string(), Tone::Normal),
        };
        if theme::button_at(
            ui,
            vmargin(halves[1], 3.0).with_max_x(halves[1].right() - 6.0),
            &label,
            tone,
            true,
        )
        .clicked()
        {
            self.dialog = Some(Dialog::updates(self.available_update.clone()));
        }
    }

    fn presets_card(&mut self, ui: &mut Ui, rect: Rect) {
        theme::card(ui, rect);
        let inner = rect.shrink(14.0);
        let parts = rows(inner, &[60.0, -1.0, 80.0]);
        theme::heading(ui, parts[0], "YOUR COLLECTION", "Saved presets");
        let list = parts[1];
        if self.workspace.presets().is_empty() {
            empty_state(
                ui,
                list,
                "No saved presets",
                "Create a preset below to get started.",
            );
        } else {
            let mut clicked = None;
            let selected = self.current_index();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
            egui::ScrollArea::vertical()
                .id_salt("presets")
                .auto_shrink([false; 2])
                .show(&mut child, |ui| {
                    for (i, preset) in self.workspace.presets().iter().enumerate() {
                        let (row, response) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                        let is_selected = selected == Some(i);
                        let card = row.shrink2(vec2(2.0, 3.0));
                        let fill = if is_selected {
                            theme::SELECTED
                        } else if response.hovered() {
                            theme::ELEVATED
                        } else {
                            theme::PANEL
                        };
                        let edge = if is_selected {
                            theme::AMBER.gamma_multiply(0.43)
                        } else {
                            theme::BORDER
                        };
                        let painter = ui.painter();
                        painter.rect_filled(card, 8, fill);
                        if is_selected || response.hovered() {
                            painter.rect_stroke(
                                card,
                                8,
                                Stroke::new(1.0, edge),
                                StrokeKind::Inside,
                            );
                        }
                        if is_selected {
                            painter.rect_filled(
                                Rect::from_min_size(
                                    card.min + vec2(0.0, 10.0),
                                    vec2(2.0, card.height() - 20.0),
                                ),
                                0,
                                theme::AMBER,
                            );
                        }
                        let text = row.shrink2(vec2(12.0, 0.0));
                        let title = Rect::from_min_size(
                            text.min + vec2(0.0, 7.0),
                            vec2(text.width(), 23.0),
                        );
                        let subtitle = Rect::from_min_size(
                            text.min + vec2(0.0, 30.0),
                            vec2(text.width(), 18.0),
                        );
                        theme::text_in(
                            ui,
                            title,
                            &preset.name,
                            theme::regular(10.0),
                            theme::TEXT,
                            HAlign::Left,
                        );
                        let edition = GameEdition::parse(&preset.game)
                            .unwrap_or(GameEdition::ForcesOfCorruption)
                            .short_label();
                        let caption = format!("{edition} · {} mods", preset.mods.len());
                        theme::text_in(
                            ui,
                            subtitle,
                            &caption,
                            theme::regular(8.5),
                            if is_selected {
                                theme::AMBER
                            } else {
                                theme::MUTED
                            },
                            HAlign::Left,
                        );
                        if response
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            clicked = Some(i);
                        }
                    }
                });
            if let Some(i) = clicked {
                self.select_preset(i);
            }
        }
        let buttons = rows(parts[2], &[40.0, 40.0]);
        if theme::button_at(
            ui,
            vmargin(buttons[0], 3.0),
            "+  New preset",
            Tone::Normal,
            true,
        )
        .clicked()
        {
            self.new_preset();
        }
        let halves = columns(buttons[1], &[0.5, 0.5], 6.0);
        let has = self.current().is_some();
        if theme::button_at(ui, vmargin(halves[0], 3.0), "Duplicate", Tone::Normal, has).clicked() {
            self.duplicate_preset();
        }
        if theme::button_at(ui, vmargin(halves[1], 3.0), "Delete", Tone::Normal, has).clicked()
            && let Some(i) = self.current_index()
        {
            let name = self.workspace.presets()[i].name.clone();
            self.dialog = Some(Dialog::confirm_delete_preset(i, &name));
        }
    }

    fn configuration_card(&mut self, ui: &mut Ui, rect: Rect) {
        theme::card(ui, rect);
        let inner = rect.shrink(16.0);
        let plan = self.launch_preview();
        let required = matches!(plan, Some(Err(_)));
        let expanded = self.preview_expanded || required;
        let parts = rows(
            inner,
            &[
                60.0,
                42.0,
                38.0,
                38.0,
                -1.0,
                40.0,
                44.0,
                if expanded { 64.0 } else { 0.0 },
                52.0,
                25.0,
            ],
        );
        theme::heading(
            ui,
            parts[0],
            "PREPARE YOUR CAMPAIGN",
            "Preset configuration",
        );
        let has = self.current().is_some();

        // Preset name.
        let name_rect = vmargin(parts[1], 3.0);
        let mut name = self.current().map(|p| p.name.clone()).unwrap_or_default();
        let response = theme::text_input(
            ui,
            name_rect,
            &mut name,
            "Preset name",
            false,
            has,
            "preset-name",
        );
        if response.changed() {
            self.workspace.rename_current(name);
            self.after_edit();
        }

        // Edition choice.
        let game = self.current_game();
        let halves = columns(parts[2], &[0.57, 0.43], 5.0);
        for (half, (label, value)) in halves.iter().zip([
            (GameEdition::ForcesOfCorruption.label(), model::FOC),
            (GameEdition::EmpireAtWar.label(), model::EAW),
        ]) {
            let r = Rect::from_min_max(half.min + vec2(0.0, 4.0), half.max);
            let checked = game == value;
            let response = ui.allocate_rect(r, if has { Sense::click() } else { Sense::hover() });
            let fill = if checked {
                theme::SELECTED_MOD
            } else if response.hovered() && has {
                theme::ELEVATED
            } else {
                theme::INPUT
            };
            let edge = if checked {
                theme::SELECTED_MOD_EDGE
            } else {
                theme::BORDER
            };
            ui.painter().rect(
                r.shrink(1.0),
                7,
                fill,
                Stroke::new(1.0, edge),
                StrokeKind::Inside,
            );
            theme::dot(
                ui,
                pos2(r.left() + 12.5, r.center().y),
                2.5,
                if checked {
                    theme::SELECTED_MOD_EDGE
                } else {
                    theme::MUTED
                },
            );
            let text = Rect::from_min_max(
                pos2(r.left() + 21.0, r.top()),
                pos2(r.right() - 4.0, r.bottom()),
            );
            theme::text_in(
                ui,
                text,
                label,
                theme::regular(9.0),
                if checked && has {
                    theme::TEXT
                } else {
                    theme::MUTED
                },
                HAlign::Left,
            );
            if has
                && response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                && !checked
            {
                self.workspace.set_edition(value);
                self.after_edit();
            }
        }

        let label = parts[3];
        theme::text_in(
            ui,
            Rect::from_min_size(label.min + vec2(0.0, 3.0), vec2(label.width(), 16.0)),
            "LOAD ORDER",
            theme::regular(9.0),
            theme::MUTED,
            HAlign::Left,
        );
        theme::text_in(
            ui,
            Rect::from_min_size(label.min + vec2(0.0, 19.0), vec2(label.width(), 16.0)),
            "Drag to reorder · Follow the mod author’s instructions.",
            theme::regular(9.0),
            theme::MUTED,
            HAlign::Left,
        );
        self.load_order(ui, parts[4]);

        let buttons = parts[5];
        let mut x = buttons.left();
        enum OrderAction {
            Up,
            Down,
            Remove,
        }
        for (label, action) in [
            ("↑ Up", OrderAction::Up),
            ("↓ Down", OrderAction::Down),
            ("Remove", OrderAction::Remove),
        ] {
            let width = theme::text_width(ui, label, theme::regular(9.0)) + 28.0;
            let r = Rect::from_min_size(pos2(x, buttons.top() + 3.0), vec2(width.max(72.0), 34.0));
            x = r.right() + 6.0;
            let enabled = self.order_selected.is_some();
            if theme::button_at(ui, r, label, Tone::Normal, enabled).clicked() {
                match action {
                    OrderAction::Up => self.move_order(-1),
                    OrderAction::Down => self.move_order(1),
                    OrderAction::Remove => self.remove_order(),
                }
            }
        }

        let commands = columns(parts[6], &[0.36, 0.32, 0.32], 0.0);
        let toggle = if expanded {
            "Command  ⌄"
        } else {
            "Command  ›"
        };
        if theme::button_at(
            ui,
            vmargin(commands[0], 3.0).with_max_x(commands[0].right() - 6.0),
            toggle,
            Tone::Normal,
            true,
        )
        .clicked()
        {
            self.preview_expanded = !expanded;
        }
        if theme::button_at(
            ui,
            vmargin(commands[1], 3.0).with_max_x(commands[1].right() - 6.0),
            "Copy PowerShell",
            Tone::Normal,
            matches!(plan, Some(Ok(_))),
        )
        .clicked()
        {
            self.copy_command();
        }
        if theme::button_at(
            ui,
            vmargin(commands[2], 3.0),
            "Save preset",
            Tone::Normal,
            true,
        )
        .clicked()
            && let Err(e) = self.save()
        {
            self.error(e);
        }

        if expanded {
            let area = vmargin(parts[7], 3.0);
            theme::input_surface(ui, area, false, false);
            let text = match &plan {
                None => "Create a preset to get started.".to_string(),
                // The PowerShell command exactly as it is copied.
                Some(Ok(plan)) => plan.powershell(),
                Some(Err(e)) => e.clone(),
            };
            let mut child =
                ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(11.0, 6.0))));
            egui::ScrollArea::vertical()
                .id_salt("command")
                .auto_shrink([false; 2])
                .show(&mut child, |ui| {
                    let mut view = text.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut view)
                            .frame(egui::Frame::NONE)
                            .font(theme::mono(9.0))
                            .text_color(if required { theme::AMBER } else { theme::MUTED })
                            .desired_width(f32::INFINITY)
                            .desired_rows(2),
                    );
                });
        }

        let launch_enabled = matches!(plan, Some(Ok(_)));
        if theme::button_at(
            ui,
            vmargin(parts[8], 3.0),
            "▶   Save & launch preset",
            Tone::Amber,
            launch_enabled,
        )
        .clicked()
        {
            self.launch();
        }
        let (text, color) = match (&plan, self.current()) {
            (None, _) => (
                "Create a preset to prepare your campaign.".to_string(),
                theme::MUTED,
            ),
            (Some(Ok(_)), Some(p)) if p.mods.is_empty() => {
                ("●  Unmodded game · Command ready".to_string(), theme::GREEN)
            }
            (Some(Ok(_)), Some(p)) => (
                format!("●  {} mods in launch order · Command ready", p.mods.len()),
                theme::GREEN,
            ),
            _ => (
                "●  Needs attention · See launch details above".to_string(),
                theme::AMBER,
            ),
        };
        theme::text_in(
            ui,
            parts[9],
            &text,
            theme::regular(9.0),
            color,
            HAlign::Left,
        );
    }

    fn load_order(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(index) = self.current_index() else {
            empty_state(
                ui,
                rect,
                "Build your next campaign",
                "Select mods in your library, then add them here.",
            );
            return;
        };
        if self.workspace.presets()[index].mods.is_empty() {
            empty_state(
                ui,
                rect,
                "Build your next campaign",
                "Select mods in your library, then add them here.",
            );
            return;
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let mut clicked = None;
        let mut drag_start = None;
        let mut slots: Vec<Rect> = Vec::new();
        let dragging = matches!(self.drag, Some(Drag::Preset(_)));
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let mut area = egui::ScrollArea::vertical()
            .id_salt("load-order")
            .auto_shrink([false; 2]);
        if let Some(offset) = self.order_scroll.take_target() {
            area = area.vertical_scroll_offset(offset);
        }
        let scroll = area.show(&mut child, |ui| {
            let preset = &self.workspace.presets()[index];
            for (i, m) in preset.mods.iter().enumerate() {
                let (row, response) = ui
                    .allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click_and_drag());
                slots.push(row);
                let selected = self.order_selected == Some(i);
                let card = row.shrink2(vec2(2.0, 3.0));
                let fill = if selected {
                    theme::SELECTED_MOD
                } else if response.hovered() {
                    theme::ELEVATED
                } else {
                    theme::PANEL
                };
                let edge = if selected {
                    theme::SELECTED_MOD_EDGE.gamma_multiply(0.43)
                } else {
                    theme::BORDER
                };
                let painter = ui.painter();
                painter.rect(card, 8, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
                if selected {
                    painter.rect_filled(
                        Rect::from_min_size(
                            card.min + vec2(0.0, 10.0),
                            vec2(2.0, card.height() - 20.0),
                        ),
                        0,
                        theme::SELECTED_MOD_EDGE,
                    );
                }
                let content = row.shrink2(vec2(12.0, 0.0));
                let number = Rect::from_min_size(
                    pos2(
                        content.left(),
                        content.top() + (content.height() - 26.0) / 2.0,
                    ),
                    vec2(28.0, 26.0),
                );
                theme::badge(
                    ui,
                    number,
                    &format!("{:02}", i + 1),
                    theme::regular(10.0),
                    if selected {
                        theme::SELECTED_MOD_EDGE
                    } else {
                        theme::AMBER
                    },
                    theme::ELEVATED,
                );
                let text =
                    Rect::from_min_max(pos2(content.left() + 38.0, content.top()), content.max);
                let title = format!(
                    "{}{}",
                    if self.catalog.is_available(&m.path) == Some(false) {
                        "[Missing] "
                    } else {
                        ""
                    },
                    m.name
                );
                theme::text_in(
                    ui,
                    Rect::from_min_size(text.min + vec2(0.0, 7.0), vec2(text.width(), 23.0)),
                    &title,
                    theme::regular(10.0),
                    theme::TEXT,
                    HAlign::Left,
                );
                let subtitle = if m.version.is_empty() {
                    m.source.clone()
                } else {
                    format!("{} · {}", m.source, m.version)
                };
                theme::text_in(
                    ui,
                    Rect::from_min_size(text.min + vec2(0.0, 30.0), vec2(text.width(), 18.0)),
                    &subtitle,
                    theme::regular(8.5),
                    theme::MUTED,
                    HAlign::Left,
                );
                if response.clicked() {
                    clicked = Some(i);
                }
                if response.drag_started() {
                    drag_start = Some(i);
                }
            }
        });
        self.order_scroll.observe(scroll.state.clamped_offset().y);
        if let Some(i) = clicked {
            self.order_selected = Some(i);
        }
        if let Some(i) = drag_start {
            self.order_selected = Some(i);
            self.drag = Some(Drag::Preset(i));
        }
        if !dragging && drag_start.is_none() {
            return;
        }
        // Insertion slot under the pointer; auto-scroll near the edges.
        let viewport = scroll.inner_rect;
        let Some(pointer) = pointer else { return };
        let slot = slots
            .iter()
            .position(|r| pointer.y < r.center().y)
            .unwrap_or(slots.len());
        if viewport.expand2(vec2(0.0, 30.0)).contains(pointer) {
            let y = if slot < slots.len() {
                slots[slot].top()
            } else {
                slots.last().map(|r| r.bottom()).unwrap_or(viewport.top())
            };
            let y = y.clamp(viewport.top() + 1.0, viewport.bottom() - 1.0);
            ui.painter().line_segment(
                [pos2(viewport.left(), y), pos2(viewport.right(), y)],
                Stroke::new(2.0, theme::AMBER),
            );
            if pointer.y < viewport.top() + 22.0 {
                ui.ctx().request_repaint();
                self.order_scroll.nudge(-6.0);
            } else if pointer.y > viewport.bottom() - 22.0 {
                ui.ctx().request_repaint();
                self.order_scroll.nudge(6.0);
            }
        }
        if ui.input(|i| i.pointer.any_released())
            && let Some(Drag::Preset(source)) = self.drag.take()
            && viewport.expand2(vec2(0.0, 30.0)).contains(pointer)
            && let Some(new) = self.workspace.reorder(index, source, slot)
        {
            self.after_edit();
            self.order_selected = Some(new);
        }
    }
}

/// Drag auto-scroll for one scroll area. A nudge requested while handling a drag
/// is applied to that pane only, before it lays out on the next frame.
#[derive(Default)]
pub struct EdgeScroll {
    offset: f32,
    pending: f32,
}

impl EdgeScroll {
    pub fn nudge(&mut self, delta: f32) {
        self.pending += delta;
    }

    /// The offset to force this frame, if a nudge is pending.
    pub fn take_target(&mut self) -> Option<f32> {
        if self.pending == 0.0 {
            return None;
        }
        let target = (self.offset + self.pending).max(0.0);
        self.pending = 0.0;
        Some(target)
    }

    /// Record the offset the scroll area actually used.
    pub fn observe(&mut self, offset: f32) {
        self.offset = offset;
    }
}

pub(super) fn empty_state(ui: &Ui, rect: Rect, title: &str, description: &str) {
    let y = (rect.top() + (rect.height() - 54.0) / 2.0).max(rect.top() + 4.0);
    theme::text_in(
        ui,
        Rect::from_min_size(pos2(rect.left() + 10.0, y), vec2(rect.width() - 20.0, 24.0)),
        title,
        theme::semibold(10.0),
        theme::TEXT,
        HAlign::Center,
    );
    let caption = Rect::from_min_max(
        pos2(rect.left() + 10.0, y + 26.0),
        pos2(rect.right() - 10.0, (y + 66.0).min(rect.bottom())),
    );
    theme::wrapped_in(
        ui,
        caption,
        description,
        theme::regular(9.0),
        theme::MUTED,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::EdgeScroll;

    #[test]
    fn edge_scroll_applies_once_to_its_own_pane() {
        let (mut library, mut order) = (EdgeScroll::default(), EdgeScroll::default());
        library.observe(100.0);
        order.observe(40.0);
        library.nudge(8.0);
        library.nudge(8.0);
        assert_eq!(library.take_target(), Some(116.0));
        assert_eq!(library.take_target(), None, "applied once");
        assert_eq!(order.take_target(), None, "the other pane is untouched");
        order.nudge(-60.0);
        assert_eq!(order.take_target(), Some(0.0), "never above the top");
    }
}
