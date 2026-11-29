//! The mod library: searchable, categorised table with sortable, reorderable,
//! resizable and hideable columns plus drag-and-drop organisation.

use super::theme::{self, HAlign, Tone};
use super::{App, Drag, Row, RowKey, dialogs::Dialog, panels};
use crate::model::Mod;
use crate::organization::UNCATEGORIZED;
use crate::prefs::ColumnVisibility;
use crate::sorting::{self, COLUMN_NAMES};
use crate::{library, util};
use egui::{CursorIcon, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

const DEFAULT_WIDTHS: [f32; 7] = [280.0, 90.0, 85.0, 130.0, 125.0, 100.0, 160.0];
const ROW_HEIGHT: f32 = 32.0;
const HEADER_HEIGHT: f32 = 30.0;

pub struct Columns {
    pub prefs: ColumnVisibility,
    /// Column indices in display order.
    pub order: Vec<usize>,
    /// Widths chosen by dragging a divider this session.
    pub preferred: [f32; 7],
    pub sort: Option<(usize, bool)>,
    reordering: Option<usize>,
}

impl Columns {
    pub fn load(prefs: ColumnVisibility) -> Self {
        let order = prefs
            .resolve_order(&COLUMN_NAMES)
            .iter()
            .filter_map(|name| COLUMN_NAMES.iter().position(|c| c == name))
            .collect();
        Self {
            prefs,
            order,
            preferred: [0.0; 7],
            sort: None,
            reordering: None,
        }
    }

    pub fn visible(&self, column: usize) -> bool {
        column == 0 || !self.prefs.hidden.contains(COLUMN_NAMES[column])
    }

    fn save(&mut self) -> Result<(), String> {
        self.prefs.order = self
            .order
            .iter()
            .map(|i| COLUMN_NAMES[*i].to_string())
            .collect();
        util::write_json(&self.prefs, &ColumnVisibility::default_path()).map_err(|e| e.to_string())
    }

    /// Readable widths for visible columns; the name column takes remaining space.
    fn widths(&self, ui: &Ui, available: f32) -> [f32; 7] {
        let mut widths = [0.0; 7];
        for column in 1..7 {
            if self.visible(column) {
                let heading =
                    theme::text_width(ui, COLUMN_NAMES[column], theme::regular(10.0)) + 20.0;
                widths[column] = DEFAULT_WIDTHS[column]
                    .max(self.preferred[column])
                    .max(heading);
            }
        }
        let others: f32 = widths.iter().sum();
        widths[0] = DEFAULT_WIDTHS[0]
            .max(self.preferred[0])
            .max(available - others - 4.0);
        widths
    }
}

fn updated_text(m: &Mod) -> String {
    let local = |d: chrono::DateTime<chrono::Utc>| {
        d.with_timezone(&chrono::Local)
            .format("%Y-%m-%d")
            .to_string()
    };
    if m.is_workshop() {
        m.workshop_updated_utc
            .map(local)
            .unwrap_or_else(|| "Unavailable".into())
    } else if !m.file_details_loaded {
        "Scanning…".into()
    } else {
        m.last_updated_utc
            .map(local)
            .unwrap_or_else(|| "Unavailable".into())
    }
}

fn size_text(m: &Mod) -> String {
    if m.file_details_loaded {
        library::size_text(m.size_bytes)
    } else {
        "Scanning…".into()
    }
}

fn cell_text(m: &Mod, column: usize) -> String {
    match column {
        0 => m.name.clone(),
        1 => m.source.clone(),
        2 => m.version.clone(),
        3 => {
            if m.workshop_id.is_empty() {
                "—".into()
            } else {
                m.workshop_id.clone()
            }
        }
        4 => updated_text(m),
        5 => size_text(m),
        _ => sorting::mod_type_text(m).to_string(),
    }
}

enum Action {
    Click(RowKey, egui::Modifiers),
    ContextSelect(RowKey),
    Toggle(String),
    AddSelected,
    StartDrag(RowKey),
    EditListing,
    OpenFolder,
    MoveTo(String),
    RenameCategory(String),
    DeleteCategory(String),
}

impl App {
    pub(super) fn library_card(&mut self, ui: &mut Ui, rect: Rect) {
        theme::card(ui, rect);
        let inner = rect.shrink(16.0);
        let fixed = 60.0 + 44.0 + 34.0 + 94.0 + 80.0;
        let list_height = (inner.height() - fixed).max(ROW_HEIGHT * 2.0);
        let mut y = inner.top();
        let mut take = |h: f32| {
            let r = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), h));
            y += h;
            r
        };
        let heading = take(60.0);
        let search = take(44.0);
        let count_rect = take(34.0);
        let list = take(list_height);
        let detail = take(94.0);
        let actions = take(80.0);

        theme::heading(
            ui,
            Rect::from_min_max(heading.min, pos2(heading.right() - 115.0, heading.bottom())),
            "BROWSE & ORGANIZE",
            "Mod library",
        );
        let columns_button = Rect::from_min_max(
            pos2(heading.right() - 113.0, heading.top() + 12.0),
            pos2(heading.right() - 2.0, heading.bottom() - 10.0),
        );
        let response = theme::button_at(ui, columns_button, "Columns ▾", Tone::Normal, true);
        self.columns_menu(&response);

        let before = self.search.clone();
        let mut query = self.search.clone();
        theme::text_input(
            ui,
            search.shrink2(vec2(0.0, 3.0)),
            &mut query,
            "Search mods, IDs, and folders…",
            true,
            true,
            "library-search",
        );
        if query != before {
            self.search = query;
            self.search_collapsed.clear();
        }

        let (rows, found) = self.rows();
        let game = if self.current_game() == crate::model::FOC {
            "Forces of Corruption"
        } else {
            "Empire at War"
        };
        theme::text_in(
            ui,
            count_rect,
            &format!("{found} mods · {game}"),
            theme::regular(9.0),
            theme::MUTED,
            HAlign::Left,
        );

        self.table(ui, list, &rows);
        self.detail_card(ui, detail.shrink2(vec2(0.0, 8.0)));

        let cells: Vec<Rect> = {
            let mut cells = Vec::new();
            for row in 0..2 {
                for column in 0..3 {
                    let w = actions.width() / 3.0;
                    cells.push(Rect::from_min_size(
                        pos2(
                            actions.left() + column as f32 * w,
                            actions.top() + row as f32 * 40.0 + 3.0,
                        ),
                        vec2(w - if column < 2 { 6.0 } else { 0.0 }, 34.0),
                    ));
                }
            }
            cells
        };
        let has_mods = !self.selected_mods().is_empty();
        let selected = self.first_selected_mod();
        if theme::button_at(
            ui,
            cells[0],
            "Add to preset →",
            Tone::Selected,
            has_mods && self.current().is_some(),
        )
        .clicked()
        {
            self.add_selected();
        }
        if theme::button_at(
            ui,
            cells[1],
            "Open folder",
            Tone::Normal,
            selected.is_some(),
        )
        .clicked()
        {
            self.open_folder();
        }
        if theme::button_at(ui, cells[2], "+ Category", Tone::Normal, true).clicked() {
            self.dialog = Some(Dialog::category(None, ""));
        }
        if theme::button_at(ui, cells[3], "Edit listing", Tone::Normal, true).clicked() {
            self.edit_listing();
        }
        if theme::button_at(
            ui,
            cells[4],
            "Workshop page",
            Tone::Normal,
            selected.as_ref().is_some_and(|m| m.is_workshop()),
        )
        .clicked()
        {
            self.workshop_page();
        }
        if theme::button_at(ui, cells[5], "Scan details", Tone::Normal, true).clicked() {
            self.scan_details();
        }
    }

    pub(super) fn edit_listing(&mut self) {
        match self.single_selected_mod() {
            Some(m) => self.dialog = Some(Dialog::listing(&m)),
            None => {
                self.dialog = Some(Dialog::message(
                    "Edit listing",
                    "Select one mod in the library to edit its name and version.".into(),
                ))
            }
        }
    }

    fn columns_menu(&mut self, button: &egui::Response) {
        let mut changed = false;
        let mut clear_sort = false;
        egui::Popup::menu(button).show(|ui| {
            ui.set_min_width(230.0);
            ui.add_enabled(false, egui::Button::new("✔ Mod name (always shown)"));
            #[allow(clippy::needless_range_loop)]
            for column in 1..7 {
                let mut visible = self.columns.visible(column);
                if ui.checkbox(&mut visible, COLUMN_NAMES[column]).changed() {
                    if visible {
                        self.columns.prefs.hidden.remove(COLUMN_NAMES[column]);
                    } else {
                        self.columns
                            .prefs
                            .hidden
                            .insert(COLUMN_NAMES[column].into());
                    }
                    changed = true;
                }
            }
            ui.separator();
            if ui
                .add_enabled(
                    self.columns.sort.is_some(),
                    egui::Button::new("Use saved category order"),
                )
                .clicked()
            {
                clear_sort = true;
                ui.close();
            }
            if ui.button("Show all columns").clicked() {
                self.columns.prefs.hidden.clear();
                changed = true;
                ui.close();
            }
            if ui.button("Hide all optional columns").clicked() {
                for column in &COLUMN_NAMES[1..] {
                    self.columns.prefs.hidden.insert((*column).into());
                }
                changed = true;
                ui.close();
            }
        });
        if clear_sort {
            self.columns.sort = None;
        }
        if changed && let Err(e) = self.columns.save() {
            self.error(e);
        }
    }

    fn table(&mut self, ui: &mut Ui, rect: Rect, rows: &[Row]) {
        ui.painter().rect_filled(rect, 6, theme::INPUT);
        let widths = self.columns.widths(ui, rect.width() - 14.0);
        let order: Vec<usize> = self
            .columns
            .order
            .iter()
            .copied()
            .filter(|c| self.columns.visible(*c))
            .collect();
        let total: f32 = order.iter().map(|c| widths[*c]).sum();
        let mut actions: Vec<Action> = Vec::new();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect);
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let mut row_rects: Vec<(usize, Rect)> = Vec::new();
        let mut list_viewport = rect;
        egui::ScrollArea::horizontal()
            .id_salt("library-h")
            .auto_shrink([false; 2])
            .show(&mut child, |ui| {
                ui.set_min_width(total);
                let (header, _) =
                    ui.allocate_exact_size(vec2(total, HEADER_HEIGHT), Sense::hover());
                self.table_header(ui, header, &order, &widths);
                egui::ScrollArea::vertical()
                    .id_salt("library-v")
                    .auto_shrink([false; 2])
                    .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                        list_viewport = ui.clip_rect();
                        for i in range {
                            let (row_rect, response) = ui.allocate_exact_size(
                                vec2(total.max(ui.available_width()), ROW_HEIGHT),
                                Sense::click_and_drag(),
                            );
                            row_rects.push((i, row_rect));
                            self.paint_row(ui, row_rect, &rows[i], i, &order, &widths);
                            let key = rows[i].key(&self.library);
                            if let Row::Category { id, .. } = &rows[i] {
                                let arrow = Rect::from_center_size(
                                    pos2(row_rect.left() + 20.0, row_rect.center().y),
                                    vec2(24.0, 24.0),
                                );
                                let arrow_response = ui.interact(
                                    arrow,
                                    ui.scope_id().with(("arrow", id)),
                                    Sense::click(),
                                );
                                if arrow_response
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    actions.push(Action::Toggle(id.clone()));
                                    continue;
                                }
                                if response.double_clicked() {
                                    actions.push(Action::Toggle(id.clone()));
                                }
                            } else if response.double_clicked() {
                                actions.push(Action::AddSelected);
                            }
                            if response.clicked() {
                                actions.push(Action::Click(key.clone(), ui.input(|i| i.modifiers)));
                            }
                            if response.secondary_clicked() {
                                actions.push(Action::ContextSelect(key.clone()));
                            }
                            if response.drag_started() {
                                actions.push(Action::StartDrag(key.clone()));
                            }
                            let categories: Vec<(String, String)> = self
                                .org
                                .categories
                                .iter()
                                .map(|c| (c.id.clone(), c.name.clone()))
                                .collect();
                            let single = self.selection.len() <= 1;
                            response.context_menu(|ui| {
                                ui.set_min_width(190.0);
                                match &rows[i] {
                                    Row::Category { id, .. } => {
                                        if ui.button("Rename category…").clicked() {
                                            actions.push(Action::RenameCategory(id.clone()));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(
                                                id != UNCATEGORIZED,
                                                egui::Button::new("Delete category"),
                                            )
                                            .clicked()
                                        {
                                            actions.push(Action::DeleteCategory(id.clone()));
                                            ui.close();
                                        }
                                    }
                                    Row::Mod(_) => {
                                        if single && ui.button("Edit listing…").clicked() {
                                            actions.push(Action::EditListing);
                                            ui.close();
                                        }
                                        if single && ui.button("Open file location").clicked() {
                                            actions.push(Action::OpenFolder);
                                            ui.close();
                                        }
                                        ui.menu_button("Move to category", |ui| {
                                            for (id, name) in &categories {
                                                if ui.button(name).clicked() {
                                                    actions.push(Action::MoveTo(id.clone()));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                }
                            });
                        }
                    });
            });
        if rows.is_empty() {
            let body = Rect::from_min_max(pos2(rect.left(), rect.top() + HEADER_HEIGHT), rect.max);
            panels::empty_state(
                ui,
                body,
                "No mods found",
                if self.search.trim().is_empty() {
                    "Use Folders to choose your game and Workshop locations, then Rescan."
                } else {
                    "No installed mods match your search."
                },
            );
        }
        if ui.input(|i| i.pointer.any_pressed()) {
            self.library_focus = pointer.is_some_and(|p| rect.contains(p));
        }
        for action in actions {
            self.apply(action, rows);
        }
        self.library_drop(ui, rows, &row_rects, list_viewport, pointer);
        // Space toggles a selected category heading.
        if self.library_focus
            && ui.ctx().memory(|m| m.focused().is_none())
            && ui.input(|i| i.key_pressed(egui::Key::Space))
            && let [RowKey::Category(id)] = self.selection.as_slice()
        {
            let id = id.clone();
            self.toggle_category(&id);
        }
    }

    fn table_header(&mut self, ui: &mut Ui, rect: Rect, order: &[usize], widths: &[f32; 7]) {
        ui.painter().rect_filled(rect, 0, theme::PANEL);
        ui.painter().line_segment(
            [
                rect.left_bottom() - vec2(0.0, 0.5),
                rect.right_bottom() - vec2(0.0, 0.5),
            ],
            Stroke::new(1.0, theme::BORDER),
        );
        let mut x = rect.left();
        let mut cells = Vec::new();
        for &column in order {
            let cell =
                Rect::from_min_size(pos2(x, rect.top()), vec2(widths[column], rect.height()));
            x += widths[column];
            cells.push((column, cell));
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        for &(column, cell) in &cells {
            let response = ui.interact(
                cell.shrink2(vec2(4.0, 0.0)),
                ui.scope_id().with(("column", column)),
                Sense::click_and_drag(),
            );
            let label = Rect::from_min_max(cell.min + vec2(8.0, 0.0), cell.max - vec2(22.0, 0.0));
            theme::text_in(
                ui,
                label,
                COLUMN_NAMES[column],
                theme::regular(10.0),
                theme::MUTED,
                HAlign::Left,
            );
            if let Some((sorted, descending)) = self.columns.sort.filter(|(c, _)| *c == column) {
                let _ = sorted;
                let c = pos2(cell.right() - 14.0, cell.center().y);
                let points = if descending {
                    vec![
                        c + vec2(-4.0, -2.0),
                        c + vec2(4.0, -2.0),
                        c + vec2(0.0, 3.0),
                    ]
                } else {
                    vec![c + vec2(-4.0, 2.0), c + vec2(4.0, 2.0), c + vec2(0.0, -3.0)]
                };
                ui.painter().add(egui::Shape::convex_polygon(
                    points,
                    theme::AMBER,
                    Stroke::NONE,
                ));
            }
            if response.clicked() {
                let descending = self.columns.sort == Some((column, false));
                self.columns.sort = Some((column, descending));
            }
            if response.drag_started() {
                self.columns.reordering = Some(column);
            }
            // Resize grip at the right edge.
            let grip = Rect::from_min_max(
                pos2(cell.right() - 4.0, cell.top()),
                pos2(cell.right() + 4.0, cell.bottom()),
            );
            let grip_response = ui.interact(
                grip,
                ui.scope_id().with(("grip", column)),
                Sense::click_and_drag(),
            );
            let active = grip_response.dragged() || grip_response.hovered();
            if active {
                ui.painter().rect_filled(
                    grip.shrink2(vec2(1.0, 5.0)),
                    3,
                    theme::AMBER.gamma_multiply(0.11),
                );
            }
            let line_color = if active {
                theme::AMBER
            } else {
                egui::Color32::from_rgb(117, 135, 157)
            };
            ui.painter().line_segment(
                [
                    pos2(cell.right(), cell.top() + 8.0),
                    pos2(cell.right(), cell.bottom() - 8.0),
                ],
                Stroke::new(if grip_response.dragged() { 1.8 } else { 1.4 }, line_color),
            );
            let grip_response = grip_response.on_hover_cursor(CursorIcon::ResizeColumn);
            if grip_response.dragged() {
                let width = (widths[column] + grip_response.drag_delta().x).max(if column == 0 {
                    280.0
                } else {
                    40.0
                });
                self.columns.preferred[column] = width;
            }
            if grip_response.double_clicked() {
                // Fit to the widest visible value.
                let font = theme::regular(10.0);
                let mut best = theme::text_width(ui, COLUMN_NAMES[column], font.clone()) + 30.0;
                for m in &self.library {
                    best = best.max(
                        theme::text_width(ui, &cell_text(m, column), font.clone())
                            + if column == 0 { 20.0 } else { 24.0 },
                    );
                }
                self.columns.preferred[column] = best.min(900.0);
            }
        }
        // Column drag-to-reorder.
        if let Some(moving) = self.columns.reordering {
            if let Some(p) = pointer {
                let target = cells
                    .iter()
                    .position(|(_, c)| p.x < c.center().x)
                    .unwrap_or(cells.len());
                let x = if target < cells.len() {
                    cells[target].1.left()
                } else {
                    cells.last().map(|c| c.1.right()).unwrap_or(rect.left())
                };
                ui.painter().line_segment(
                    [pos2(x, rect.top() + 3.0), pos2(x, rect.bottom() - 3.0)],
                    Stroke::new(2.0, theme::AMBER),
                );
                if ui.input(|i| i.pointer.any_released()) {
                    self.columns.reordering = None;
                    let visible: Vec<usize> = cells.iter().map(|(c, _)| *c).collect();
                    let anchor = visible.get(target).copied();
                    if anchor != Some(moving) {
                        self.columns.order.retain(|c| *c != moving);
                        let at = anchor
                            .and_then(|a| self.columns.order.iter().position(|c| *c == a))
                            .unwrap_or(self.columns.order.len());
                        self.columns.order.insert(at, moving);
                        if let Err(e) = self.columns.save() {
                            self.error(e);
                        }
                    }
                }
            }
            if !ui.input(|i| i.pointer.any_down()) {
                self.columns.reordering = None;
            }
        }
    }

    fn paint_row(
        &self,
        ui: &Ui,
        rect: Rect,
        row: &Row,
        index: usize,
        order: &[usize],
        widths: &[f32; 7],
    ) {
        let key = row.key(&self.library);
        let selected = self.selection.contains(&key);
        let painter = ui.painter();
        match row {
            Row::Category {
                name,
                count,
                collapsed,
                ..
            } => {
                painter.rect_filled(
                    rect,
                    0,
                    if selected {
                        theme::SELECTED
                    } else {
                        theme::ELEVATED
                    },
                );
                let arrow = Rect::from_center_size(
                    pos2(rect.left() + 20.0, rect.center().y),
                    vec2(24.0, 24.0),
                );
                painter.rect_filled(arrow, 6, theme::INPUT);
                let c = arrow.center();
                let stroke = Stroke::new(2.3, theme::AMBER);
                let points = if *collapsed {
                    [
                        c + vec2(-2.0, -5.0),
                        c + vec2(3.0, 0.0),
                        c + vec2(-2.0, 5.0),
                    ]
                } else {
                    [
                        c + vec2(-5.0, -2.0),
                        c + vec2(0.0, 3.0),
                        c + vec2(5.0, -2.0),
                    ]
                };
                painter.line_segment([points[0], points[1]], stroke);
                painter.line_segment([points[1], points[2]], stroke);
                let label = Rect::from_min_max(
                    pos2(arrow.right() + 6.0, rect.top()),
                    pos2(
                        rect.left() + widths[0].max(rect.width().min(400.0)),
                        rect.bottom(),
                    ),
                );
                theme::text_in(
                    ui,
                    label,
                    &format!("{name}  ·  {count}"),
                    theme::bold(9.0),
                    theme::AMBER,
                    HAlign::Left,
                );
            }
            Row::Mod(i) => {
                let m = &self.library[*i];
                let fill = if selected {
                    theme::SELECTED_MOD
                } else if index.is_multiple_of(2) {
                    theme::PANEL
                } else {
                    theme::ROW
                };
                painter.rect_filled(rect, 0, fill);
                if selected {
                    painter.rect_filled(
                        Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                        0,
                        theme::SELECTED_MOD_EDGE,
                    );
                }
                let mut x = rect.left();
                for &column in order {
                    let cell = Rect::from_min_size(
                        pos2(x, rect.top()),
                        vec2(widths[column], rect.height()),
                    );
                    x += widths[column];
                    let text = cell_text(m, column);
                    if (column == 1 || column == 2) && !text.is_empty() {
                        let font = theme::regular(8.0);
                        let w = (theme::text_width(ui, &text, font.clone()) + 14.0)
                            .min(cell.width() - 12.0);
                        let badge = Rect::from_min_size(
                            pos2(cell.left() + 5.0, cell.center().y - 10.5),
                            vec2(w, 21.0),
                        );
                        let fg = if column == 2 {
                            theme::MUTED
                        } else if m.is_workshop() {
                            theme::SELECTED_MOD_EDGE
                        } else {
                            theme::GREEN
                        };
                        theme::badge(ui, badge, &text, font, fg, theme::INPUT);
                    } else {
                        let color = if selected {
                            egui::Color32::WHITE
                        } else if column == 0 {
                            theme::TEXT
                        } else {
                            theme::MUTED
                        };
                        let name = if column == 0 && !m.installed() {
                            format!("[Missing] {text}")
                        } else {
                            text
                        };
                        let inset = if column == 0 { 12.0 } else { 5.0 };
                        theme::text_in(
                            ui,
                            cell.shrink2(vec2(inset, 0.0)),
                            &name,
                            theme::regular(10.0),
                            color,
                            HAlign::Left,
                        );
                    }
                }
            }
        }
    }

    fn detail_card(&self, ui: &Ui, rect: Rect) {
        // Horizontal Elevated → Input gradient, as in the original inspector card.
        ui.painter().rect_filled(rect, 9, theme::INPUT);
        let inner = rect.shrink2(vec2(9.0, 0.0));
        let mut mesh = egui::Mesh::default();
        let (a, b) = (theme::ELEVATED, theme::INPUT);
        mesh.colored_vertex(inner.left_top(), a);
        mesh.colored_vertex(inner.right_top(), b);
        mesh.colored_vertex(inner.right_bottom(), b);
        mesh.colored_vertex(inner.left_bottom(), a);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().rect_filled(
            Rect::from_min_max(rect.min, pos2(inner.left() + 1.0, rect.bottom())),
            egui::CornerRadius {
                nw: 9,
                sw: 9,
                ne: 0,
                se: 0,
            },
            a,
        );
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter()
            .rect_stroke(rect, 9, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
        let inset = 12.0;
        let width = rect.width() - 2.0 * inset;
        let m = self.first_selected_mod();
        let line = |top: f32, height: f32| {
            Rect::from_min_size(rect.min + vec2(inset, top), vec2(width, height))
        };
        let title = m
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "A closer look at your mods".into());
        theme::text_in(
            ui,
            line(8.0, 23.0),
            &title,
            theme::semibold(9.5),
            theme::TEXT,
            HAlign::Left,
        );
        let caption = match &m {
            None => "Select a mod to view its details and location.".to_string(),
            Some(m) => format!(
                "{}  ·  {}  ·  {}",
                m.source,
                if m.version.is_empty() {
                    "No version label"
                } else {
                    &m.version
                },
                if m.mod_type.is_empty() {
                    "Installed mod"
                } else {
                    &m.mod_type
                }
            ),
        };
        theme::text_in(
            ui,
            line(32.0, 18.0),
            &caption,
            theme::regular(8.5),
            theme::SELECTED_MOD_EDGE,
            HAlign::Left,
        );
        if let Some(m) = &m {
            theme::text_in(
                ui,
                line(53.0, 18.0),
                &m.path,
                theme::regular(8.5),
                theme::MUTED,
                HAlign::Left,
            );
        }
    }

    fn apply(&mut self, action: Action, rows: &[Row]) {
        match action {
            Action::Click(key, modifiers) => {
                if modifiers.command {
                    if let Some(at) = self.selection.iter().position(|k| *k == key) {
                        self.selection.remove(at);
                    } else {
                        self.selection.push(key.clone());
                    }
                    self.anchor = Some(key);
                } else if modifiers.shift && self.anchor.is_some() {
                    let keys: Vec<RowKey> = rows.iter().map(|r| r.key(&self.library)).collect();
                    let a = keys.iter().position(|k| Some(k) == self.anchor.as_ref());
                    let b = keys.iter().position(|k| *k == key);
                    if let (Some(a), Some(b)) = (a, b) {
                        let (lo, hi) = (a.min(b), a.max(b));
                        self.selection = keys[lo..=hi].to_vec();
                    }
                } else {
                    self.selection = vec![key.clone()];
                    self.anchor = Some(key);
                }
            }
            Action::ContextSelect(key) => {
                // A right click targets this row, including when other rows were selected.
                if !self.selection.contains(&key) || matches!(key, RowKey::Category(_)) {
                    self.selection = vec![key.clone()];
                    self.anchor = Some(key);
                }
            }
            Action::Toggle(id) => self.toggle_category(&id),
            Action::AddSelected => self.add_selected(),
            Action::StartDrag(key) => {
                match &key {
                    RowKey::Category(id) => {
                        self.selection = vec![key.clone()];
                        self.drag = Some(Drag::Category(id.clone()));
                    }
                    RowKey::Mod(_) => {
                        if !self.selection.contains(&key) {
                            self.selection = vec![key.clone()];
                        }
                        let paths = self.selected_mods().into_iter().map(|m| m.path).collect();
                        self.drag = Some(Drag::Library(paths));
                    }
                }
                self.anchor = Some(key);
            }
            Action::EditListing => self.edit_listing(),
            Action::OpenFolder => self.open_folder(),
            Action::MoveTo(id) => self.move_to_category(&id),
            Action::RenameCategory(id) => {
                let name = self
                    .org
                    .categories
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.dialog = Some(Dialog::category(Some(id), &name));
            }
            Action::DeleteCategory(id) => {
                let name = self
                    .org
                    .categories
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.dialog = Some(Dialog::confirm_delete_category(id, &name));
            }
        }
    }

    /// Drop feedback and handling for library and category drags.
    fn library_drop(
        &mut self,
        ui: &Ui,
        rows: &[Row],
        row_rects: &[(usize, Rect)],
        viewport: Rect,
        pointer: Option<egui::Pos2>,
    ) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        if matches!(drag, Drag::Preset(_)) {
            return;
        }
        let Some(pointer) = pointer else { return };
        let hit = row_rects.iter().find(|(_, r)| r.contains(pointer)).copied();
        let valid = hit.is_some_and(|(i, _)| match drag {
            Drag::Library(_) => true,
            Drag::Category(_) => matches!(rows[i], Row::Category { .. }),
            Drag::Preset(_) => false,
        });
        if let (true, Some((i, r))) = (valid, hit) {
            let after = matches!(rows[i], Row::Category { .. }) || pointer.y > r.center().y;
            let y = if after {
                r.bottom() - 1.0
            } else {
                r.top() + 1.0
            };
            ui.painter().with_clip_rect(viewport).line_segment(
                [pos2(r.left(), y), pos2(r.right(), y)],
                Stroke::new(2.0, theme::AMBER),
            );
        } else {
            ui.ctx().set_cursor_icon(CursorIcon::NoDrop);
        }
        if viewport.contains(pointer) {
            if pointer.y < viewport.top() + 24.0 {
                ui.ctx().request_repaint();
                panels::scroll_by(ui, "library-v", -8.0);
            } else if pointer.y > viewport.bottom() - 24.0 {
                ui.ctx().request_repaint();
                panels::scroll_by(ui, "library-v", 8.0);
            }
        }
        if !ui.input(|i| i.pointer.any_released()) {
            return;
        }
        self.drag = None;
        let Some((i, r)) = hit.filter(|_| valid) else {
            return;
        };
        let result = match (&drag, &rows[i]) {
            (Drag::Category(source), Row::Category { id, .. }) => {
                self.org.move_category(source, id)
            }
            (Drag::Library(paths), Row::Category { id, .. }) => {
                self.org.move_mods(paths, id, None, false)
            }
            (Drag::Library(paths), Row::Mod(target)) => {
                let anchor = self.library[*target].path.clone();
                let group = self.org.category_of(&anchor).to_string();
                let after = pointer.y > r.center().y;
                let result = self.org.move_mods(paths, &group, Some(&anchor), after);
                if !paths.iter().any(|p| util::eq_ignore_case(p, &anchor)) {
                    self.columns.sort = None;
                }
                result
            }
            _ => return,
        };
        match result {
            Ok(()) => {
                self.status = "Library organization saved. Preset load order is unchanged.".into()
            }
            Err(e) => self.error(e),
        }
    }
}
