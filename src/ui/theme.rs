//! Navy and gold theme: colours, fonts and custom-painted controls.

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect,
    Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::sync::Arc;

pub const CANVAS: Color32 = Color32::from_rgb(10, 15, 23);
pub const PANEL: Color32 = Color32::from_rgb(18, 26, 38);
pub const INPUT: Color32 = Color32::from_rgb(13, 20, 30);
pub const ROW: Color32 = Color32::from_rgb(21, 30, 43);
pub const TEXT: Color32 = Color32::from_rgb(235, 240, 247);
pub const MUTED: Color32 = Color32::from_rgb(155, 171, 192);
pub const BORDER: Color32 = Color32::from_rgb(44, 58, 76);
pub const AMBER: Color32 = Color32::from_rgb(239, 190, 107);
pub const SELECTED: Color32 = Color32::from_rgb(57, 47, 33);
pub const SELECTED_MOD: Color32 = Color32::from_rgb(36, 61, 85);
pub const SELECTED_MOD_EDGE: Color32 = Color32::from_rgb(130, 193, 228);
pub const GREEN: Color32 = Color32::from_rgb(113, 204, 165);
pub const ELEVATED: Color32 = Color32::from_rgb(29, 41, 57);
pub const ORBIT: Color32 = Color32::from_rgb(40, 59, 77);

/// WinForms point sizes converted to egui points (96 DPI logical pixels).
pub fn pt(size: f32) -> f32 {
    size * 96.0 / 72.0
}

pub fn regular(size_pt: f32) -> FontId {
    FontId::new(pt(size_pt), FontFamily::Proportional)
}

pub fn semibold(size_pt: f32) -> FontId {
    FontId::new(pt(size_pt), FontFamily::Name("semibold".into()))
}

pub fn bold(size_pt: f32) -> FontId {
    FontId::new(pt(size_pt), FontFamily::Name("bold".into()))
}

pub fn mono(size_pt: f32) -> FontId {
    FontId::new(pt(size_pt), FontFamily::Monospace)
}

pub fn lighten(color: Color32, amount: f32) -> Color32 {
    let f = |c: u8| (c as f32 + (255.0 - c as f32) * amount).round() as u8;
    Color32::from_rgb(f(color.r()), f(color.g()), f(color.b()))
}

pub fn darken(color: Color32, amount: f32) -> Color32 {
    let f = |c: u8| (c as f32 * (1.0 - amount)).round() as u8;
    Color32::from_rgb(f(color.r()), f(color.g()), f(color.b()))
}

/// Use Windows' Segoe UI family (and Consolas) when available, with egui's
/// bundled fonts as fallbacks for any missing glyphs.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var("WINDIR")
        .map(|w| format!("{w}\\Fonts"))
        .unwrap_or_else(|_| "C:\\Windows\\Fonts".into());
    let mut load = |name: &str, file: &str| -> bool {
        match std::fs::read(format!("{dir}\\{file}")) {
            Ok(bytes) => {
                fonts
                    .font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let has_regular = load("segoe", "segoeui.ttf");
    let has_semi = load("segoe-semibold", "seguisb.ttf");
    let has_bold = load("segoe-bold", "segoeuib.ttf");
    let has_symbol = load("segoe-symbol", "seguisym.ttf");
    let has_mono = load("consolas", "consola.ttf");
    let defaults = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let family = |primary: Option<&str>| {
        let mut list: Vec<String> = Vec::new();
        if let Some(p) = primary {
            list.push(p.into());
        }
        if has_regular {
            list.push("segoe".into());
        }
        if has_symbol {
            list.push("segoe-symbol".into());
        }
        list.extend(defaults.iter().cloned());
        list.dedup();
        list
    };
    fonts
        .families
        .insert(FontFamily::Proportional, family(None));
    fonts.families.insert(
        FontFamily::Name("semibold".into()),
        family(has_semi.then_some("segoe-semibold")),
    );
    fonts.families.insert(
        FontFamily::Name("bold".into()),
        family(has_bold.then_some("segoe-bold")),
    );
    if has_mono {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".into());
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = CANVAS;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.extreme_bg_color = INPUT;
    visuals.faint_bg_color = ROW;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = SELECTED_MOD;
    visuals.selection.stroke = Stroke::new(1.0, SELECTED_MOD_EDGE);
    visuals.hyperlink_color = SELECTED_MOD_EDGE;
    visuals.text_cursor.stroke = Stroke::new(1.5, AMBER);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.weak_bg_fill = ELEVATED;
    visuals.widgets.inactive.bg_fill = ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.weak_bg_fill = lighten(ELEVATED, 0.12);
    visuals.widgets.hovered.bg_fill = lighten(ELEVATED, 0.12);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.active.weak_bg_fill = darken(ELEVATED, 0.12);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.open.weak_bg_fill = SELECTED_MOD;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.window_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    visuals.menu_corner_radius = CornerRadius::same(7);
    visuals.window_corner_radius = CornerRadius::same(10);
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style
            .text_styles
            .insert(egui::TextStyle::Body, regular_font(10.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, regular_font(9.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, regular_font(8.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, mono(9.0));
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.menu_margin = egui::Margin::same(6);
        style.interaction.selectable_labels = false;
    });
}

fn regular_font(size_pt: f32) -> FontId {
    regular(size_pt)
}

/// Single-line text galley truncated with an ellipsis to `width`.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(text.to_string(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

pub enum HAlign {
    Left,
    Center,
}

/// Paint truncated text vertically centred in `rect`.
pub fn text_in(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, align: HAlign) {
    let galley = line(ui, text, font, color, rect.width());
    let x = match align {
        HAlign::Left => rect.left(),
        HAlign::Center => rect.center().x - galley.size().x / 2.0,
    };
    let pos = pos2(x, rect.center().y - galley.size().y / 2.0);
    ui.painter()
        .with_clip_rect(rect.expand(1.0))
        .galley(pos, galley, color);
}

/// Text wrapped across several lines inside `rect`.
pub fn wrapped_in(ui: &Ui, rect: Rect, text: &str, font: FontId, color: Color32, centered: bool) {
    let mut job = LayoutJob::single_section(text.to_string(), TextFormat::simple(font, color));
    job.wrap = TextWrapping::wrap_at_width(rect.width().max(1.0));
    if centered {
        job.halign = egui::Align::Center;
    }
    let galley = ui.painter().layout_job(job);
    let x = if centered {
        rect.center().x
    } else {
        rect.left()
    };
    ui.painter()
        .with_clip_rect(rect)
        .galley(pos2(x, rect.top()), galley, color);
}

pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_string(), font, TEXT)
        .size()
        .x
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Normal,
    Amber,
    Selected,
}

/// A rounded, gradient-like button that matches the original ModernButton.
pub fn button_at(ui: &mut Ui, rect: Rect, label: &str, tone: Tone, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.allocate_rect(rect, sense);
    let base = match tone {
        Tone::Normal => ELEVATED,
        Tone::Amber => AMBER,
        Tone::Selected => SELECTED_MOD,
    };
    let fill = if !enabled {
        INPUT
    } else if response.is_pointer_button_down_on() {
        darken(base, 0.12)
    } else if response.hovered() {
        lighten(base, 0.12)
    } else {
        base
    };
    let border = if response.has_focus() || (tone == Tone::Amber && enabled) {
        AMBER
    } else {
        BORDER
    };
    let shape = rect.shrink(1.0);
    let painter = ui.painter();
    painter.rect_filled(shape, 7, fill);
    // Subtle top highlight in place of the original linear gradient.
    let highlight = Rect::from_min_max(shape.min, pos2(shape.max.x, shape.center().y));
    painter.rect_filled(
        highlight,
        CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        },
        lighten(fill, if tone == Tone::Amber { 0.10 } else { 0.02 }).gamma_multiply(0.6),
    );
    painter.rect_stroke(shape, 7, Stroke::new(1.0, border), StrokeKind::Inside);
    let color = if !enabled {
        MUTED
    } else if tone == Tone::Amber {
        CANVAS
    } else {
        TEXT
    };
    let font = if tone == Tone::Amber {
        bold(9.5)
    } else {
        regular(9.0)
    };
    text_in(
        ui,
        rect.shrink2(vec2(7.0, 2.0)),
        label,
        font,
        color,
        HAlign::Center,
    );
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// A button sized to its text, laid out by the current Ui.
pub fn button(ui: &mut Ui, label: &str, tone: Tone, enabled: bool) -> Response {
    let width = text_width(ui, label, regular(9.0)) + 28.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(64.0), 34.0), Sense::hover());
    button_at(ui, rect, label, tone, enabled)
}

/// Rounded panel used for the three main columns.
pub fn card(ui: &Ui, rect: Rect) {
    ui.painter().rect(
        rect,
        10,
        PANEL,
        Stroke::new(1.0, BORDER),
        StrokeKind::Inside,
    );
}

/// "EYEBROW" + title section heading.
pub fn heading(ui: &Ui, rect: Rect, eyebrow: &str, title: &str) {
    text_in(
        ui,
        Rect::from_min_size(rect.min + vec2(0.0, 3.0), vec2(rect.width(), 18.0)),
        eyebrow,
        semibold(7.5),
        AMBER,
        HAlign::Left,
    );
    text_in(
        ui,
        Rect::from_min_size(rect.min + vec2(0.0, 20.0), vec2(rect.width(), 29.0)),
        title,
        semibold(13.5),
        TEXT,
        HAlign::Left,
    );
}

/// Pill-shaped badge.
pub fn badge(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    foreground: Color32,
    background: Color32,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    ui.painter()
        .rect_filled(rect, (rect.height() / 2.0) as u8, background);
    text_in(
        ui,
        rect.shrink2(vec2(4.0, 0.0)),
        text,
        font,
        foreground,
        HAlign::Center,
    );
}

/// Rounded input surface with an amber focus border; optional search glyph.
pub fn input_surface(ui: &Ui, rect: Rect, focused: bool, search: bool) {
    let painter = ui.painter();
    painter.rect(
        rect,
        7,
        INPUT,
        Stroke::new(1.0, if focused { AMBER } else { BORDER }),
        StrokeKind::Inside,
    );
    if search {
        let c = pos2(rect.left() + 17.0, rect.center().y - 1.0);
        let stroke = Stroke::new(1.5, MUTED);
        painter.circle_stroke(c, 5.0, stroke);
        painter.line_segment([c + vec2(4.0, 4.0), c + vec2(8.5, 8.5)], stroke);
    }
}

/// Single-line text input drawn on an input surface.
pub fn text_input(
    ui: &mut Ui,
    rect: Rect,
    text: &mut String,
    hint: &str,
    search: bool,
    enabled: bool,
    id: &str,
) -> Response {
    let left = if search { 34.0 } else { 11.0 };
    let inner = Rect::from_min_max(
        pos2(rect.left() + left, rect.top()),
        pos2(rect.right() - 11.0, rect.bottom()),
    );
    let id = egui::Id::unique(id);
    input_surface(ui, rect, ui.memory(|m| m.has_focus(id)), search);
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(egui::RichText::new(hint).color(MUTED))
        .frame(egui::Frame::NONE)
        .font(regular(10.0))
        .text_color(if enabled { TEXT } else { MUTED })
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(inner.width())
        .interactive(enabled);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.add_sized(inner.size(), edit)
}

/// Paint a filled circle "status dot".
pub fn dot(ui: &Ui, center: Pos2, radius: f32, color: Color32) {
    ui.painter().circle_filled(center, radius, color);
}
