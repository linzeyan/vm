//! Colours, fonts, and the pieces that every page is made of.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Align2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout,
    Margin, Mesh, Rect, Response, RichText, Sense, Shadow, Shape, Stroke, StrokeKind, TextEdit, TextStyle, Theme, Ui,
    UiBuilder, Visuals, WidgetInfo, WidgetType, pos2, vec2,
};

pub struct Look {
    pub window: Color32,
    pub side: Color32,
    pub card: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    /// Behind what the pointer is on, and what is chosen.
    pub hover: Color32,
    pub chosen: Color32,
    pub track: Color32,
    pub accent: Color32,
    /// The main button, with white text.
    pub main: Color32,
    pub main_hover: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

static DARK: Look = Look {
    window: rgb(0x1c1e23),
    side: rgb(0x16181c),
    card: rgb(0x25282f),
    line: rgb(0x343842),
    text: rgb(0xe8eaed),
    dim: rgb(0xa0a6b1),
    hover: rgb(0x2f333c),
    chosen: rgb(0x2a3441),
    track: rgb(0x3a3f4a),
    accent: rgb(0x7fb2e8),
    main: rgb(0x3a6ea5),
    main_hover: rgb(0x457eba),
    good: rgb(0x4fc08d),
    warn: rgb(0xf0b849),
    bad: rgb(0xf0817a),
};

static LIGHT: Look = Look {
    window: rgb(0xf6f7f9),
    side: rgb(0xeaecf0),
    card: rgb(0xffffff),
    line: rgb(0xdcdfe5),
    text: rgb(0x1d2026),
    dim: rgb(0x5d6470),
    hover: rgb(0xeceef2),
    chosen: rgb(0xd9e4f0),
    track: rgb(0xd5d9e0),
    accent: rgb(0x2a5d93),
    main: rgb(0x3a6ea5),
    main_hover: rgb(0x315f90),
    good: rgb(0x1f8a5b),
    warn: rgb(0x96650a),
    bad: rgb(0xb8322a),
};

pub fn look(ui: &Ui) -> &'static Look {
    of(ui.theme())
}

pub fn of(theme: Theme) -> &'static Look {
    if theme == Theme::Dark { &DARK } else { &LIGHT }
}

pub const GAP: f32 = 8.0;
pub const HEIGHT: f32 = 32.0;
pub const ROUND: f32 = 6.0;

/// Characters of Segoe MDL2 Assets, which Windows 10 and 11 have.
pub mod icon {
    pub const ADD: &str = "\u{e710}";
    pub const MORE: &str = "\u{e712}";
    pub const POWER: &str = "\u{e7e8}";
    pub const SHELL: &str = "\u{e756}";
    pub const FOLDER: &str = "\u{ec50}";
    pub const COPY: &str = "\u{e8c8}";
    pub const WEB: &str = "\u{e774}";
    pub const DELETE: &str = "\u{e74d}";
    pub const START: &str = "\u{e768}";
    pub const STOP: &str = "\u{e71a}";
    pub const BACK: &str = "\u{e72b}";
    pub const DOWN: &str = "\u{e70d}";
    pub const RIGHT: &str = "\u{e76c}";
    pub const SETTINGS: &str = "\u{e713}";
    pub const CONTAINER: &str = "\u{e7b8}";
    pub const IMAGE: &str = "\u{e81e}";
    pub const VOLUME: &str = "\u{eda2}";
    pub const NETWORK: &str = "\u{e968}";
    pub const PROJECT: &str = "\u{e8a9}";
    pub const RESTART: &str = "\u{e72c}";
    pub const LOG: &str = "\u{e8fd}";
    pub const UP: &str = "\u{e70e}";
    pub const CHECK: &str = "\u{e73e}";
    pub const SAVE: &str = "\u{e74e}";
    pub const BUILD: &str = "\u{e90f}";
    pub const FILE: &str = "\u{e8a5}";
    pub const INSIDE: &str = "\u{f12b}";
    pub const KUBERNETES: &str = "\u{f22c}";
    pub const MACHINE: &str = "\u{e977}";
    pub const LESS: &str = "\u{e738}";
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub const SMALL: f32 = 12.5;
const BODY: f32 = 14.0;
pub const MONO: f32 = 13.0;

/// What we call a font of Windows, its file, and which one of the file it is.
pub const FONTS: [(&str, &str, u32); 7] = [
    ("regular", "segoeui.ttf", 0),
    ("semibold", "seguisb.ttf", 0),
    ("chinese", "msjh.ttc", 1),
    ("chinese bold", "msjhbd.ttc", 1),
    ("mono", "consola.ttf", 0),
    ("icons", "segmdl2.ttf", 0),
    ("symbols", "seguisym.ttf", 0),
];

/// `folder` has the fonts of Windows.
pub fn set_up(egui: &Context, folder: &str) {
    let mut fonts = FontDefinitions::empty();
    for (name, file, index) in FONTS {
        if let Ok(data) = std::fs::read(format!("{folder}/{file}")) {
            fonts.font_data.insert(name.into(), Arc::new(FontData { index, ..FontData::from_owned(data) }));
        }
    }
    let there = |names: &[&str]| -> Vec<String> {
        names.iter().filter(|name| fonts.font_data.contains_key(**name)).map(|name| name.to_string()).collect()
    };
    let families = [
        (FontFamily::Proportional, there(&["regular", "chinese", "symbols", "icons"])),
        (FontFamily::Monospace, there(&["mono", "chinese", "symbols"])),
        (bold(), there(&["semibold", "chinese bold", "regular", "symbols"])),
        (icons(), there(&["icons", "regular"])),
    ];
    fonts.families.extend(families);
    egui.set_fonts(fonts);

    for theme in [Theme::Dark, Theme::Light] {
        egui.set_visuals_of(theme, visuals(theme));
    }
    egui.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::new(22.0, bold())),
            (TextStyle::Body, FontId::proportional(BODY)),
            (TextStyle::Button, FontId::proportional(BODY)),
            (TextStyle::Small, FontId::proportional(SMALL)),
            (TextStyle::Monospace, FontId::monospace(MONO)),
        ]
        .into();
        style.spacing.item_spacing = vec2(GAP, GAP);
        style.spacing.interact_size.y = HEIGHT;
        style.spacing.menu_margin = Margin::same(6);
        style.interaction.selectable_labels = false;
        style.animation_time = 0.0;
    });
}

fn visuals(theme: Theme) -> Visuals {
    let look = of(theme);
    let mut v = theme.default_visuals();
    v.override_text_color = Some(look.text);
    v.weak_text_color = Some(look.dim);
    v.panel_fill = look.window;
    v.window_fill = look.card;
    v.window_stroke = Stroke::new(1.0_f32, look.line);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = look.track;
    v.text_edit_bg_color = Some(look.window);
    v.selection.bg_fill = look.main.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.5_f32, look.accent);
    v.hyperlink_color = look.accent;
    v.window_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(60) };
    v.popup_shadow = v.window_shadow;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    for widget in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.open] {
        widget.bg_fill = look.track;
        widget.weak_bg_fill = Color32::TRANSPARENT;
        widget.bg_stroke = Stroke::new(1.0_f32, look.line);
        widget.corner_radius = CornerRadius::same(ROUND as u8);
    }
    for widget in [&mut v.widgets.hovered, &mut v.widgets.active] {
        widget.bg_fill = look.track;
        widget.weak_bg_fill = look.hover;
        widget.bg_stroke = Stroke::new(1.0_f32, look.dim);
        widget.corner_radius = CornerRadius::same(ROUND as u8);
        widget.expansion = 0.0;
    }
    v
}

pub fn dim(ui: &mut Ui, text: impl Into<String>) -> Response {
    let color = look(ui).dim;
    ui.add(egui::Label::new(RichText::new(text).color(color).size(SMALL)).wrap())
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.add_space(GAP);
    ui.label(RichText::new(text).family(bold()).size(15.0));
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Main,
    Plain,
    /// Without a frame until the pointer is on it.
    Quiet,
    Danger,
}

pub fn button(ui: &mut Ui, kind: Kind, text: &str) -> Response {
    draw_button(ui, kind, "", text)
}

/// `icon` comes before the text.
pub fn button_with(ui: &mut Ui, kind: Kind, icon: &str, text: &str) -> Response {
    draw_button(ui, kind, icon, text)
}

/// Opens a menu to choose something else than `text`.
pub fn chooser(ui: &mut Ui, text: &str) -> Response {
    let look = look(ui);
    let shape = ui.painter().layout_no_wrap(text.into(), FontId::proportional(BODY), look.text);
    let (rect, response) = ui.allocate_exact_size(vec2(shape.size().x + 40.0, HEIGHT), Sense::click());
    named(ui, &response, text);
    if response.hovered() {
        ui.painter().rect_filled(rect, ROUND, look.hover);
    }
    focus(ui, &response, ROUND);
    let arrow = pos2(rect.right() - 17.0, rect.center().y);
    ui.painter().text(arrow, Align2::CENTER_CENTER, icon::DOWN, FontId::new(10.0, icons()), look.dim);
    ui.painter().galley(pos2(rect.left() + 12.0, rect.center().y - shape.size().y / 2.0), shape, look.text);
    response
}

/// `name` says what it does, to those who point at it or cannot see it.
pub fn icon_button(ui: &mut Ui, icon: &str, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(HEIGHT, HEIGHT), Sense::click());
    named(ui, &response, name);
    let (look, enabled) = (look(ui), ui.is_enabled());
    if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(rect, ROUND, look.hover);
    }
    focus(ui, &response, ROUND);
    let color = if enabled { look.text } else { look.dim };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::new(14.0, icons()), color);
    response.on_hover_text(name)
}

fn named(ui: &Ui, response: &Response, name: &str) {
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
}

pub fn focus(ui: &Ui, response: &Response, round: f32) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0_f32, look(ui).accent);
        ui.painter().rect_stroke(response.rect, round, stroke, StrokeKind::Outside);
    }
}

fn draw_button(ui: &mut Ui, kind: Kind, icon: &str, text: &str) -> Response {
    let (look, enabled) = (look(ui), ui.is_enabled());
    let color = match kind {
        _ if !enabled => look.dim,
        Kind::Main => Color32::WHITE,
        Kind::Danger => look.bad,
        _ => look.text,
    };
    let text_shape = ui.painter().layout_no_wrap(text.into(), FontId::proportional(BODY), color);
    let before = if icon.is_empty() { 0.0 } else { 22.0 };
    let size = vec2(text_shape.size().x + before + 2.0 * 14.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    named(ui, &response, text);
    let hot = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let (fill, line) = match kind {
        Kind::Main if !enabled => (look.track, Color32::TRANSPARENT),
        Kind::Main if hot => (look.main_hover, Color32::TRANSPARENT),
        Kind::Main => (look.main, Color32::TRANSPARENT),
        Kind::Quiet if hot => (look.hover, Color32::TRANSPARENT),
        Kind::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT),
        _ if hot => (look.hover, look.line),
        _ => (look.card, look.line),
    };
    let fill = if pressed { fill.gamma_multiply(0.85) } else { fill };
    ui.painter().rect(rect, ROUND, fill, Stroke::new(1.0_f32, line), StrokeKind::Inside);
    focus(ui, &response, ROUND);
    let left = rect.left() + 14.0;
    if !icon.is_empty() {
        let at = pos2(left, rect.center().y);
        ui.painter().text(at, Align2::LEFT_CENTER, icon, FontId::new(14.0, icons()), color);
    }
    ui.painter().galley(pos2(left + before, rect.center().y - text_shape.size().y / 2.0), text_shape, color);
    response
}

pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let look = look(ui);
    let frame = Frame::new()
        .fill(look.card)
        .stroke(Stroke::new(1.0_f32, look.line))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(16, 12));
    frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

/// A line of a card: what it is at the left, and what can be done with it at the right.
pub fn row(ui: &mut Ui, name: &str, about: &str, right: impl FnOnce(&mut Ui)) {
    row_at(ui, Align::Center, name, about, right);
}

/// Like `row`, for something at the right that is higher than a button.
pub fn tall_row(ui: &mut Ui, name: &str, about: &str, right: impl FnOnce(&mut Ui)) {
    row_at(ui, Align::Min, name, about, right);
}

fn row_at(ui: &mut Ui, align: Align, name: &str, about: &str, right: impl FnOnce(&mut Ui)) {
    let wide = ui.available_width();
    ui.allocate_ui_with_layout(vec2(wide, HEIGHT), Layout::right_to_left(align), |ui| {
        right(ui);
        let left = ui.available_width();
        ui.allocate_ui_with_layout(vec2(left, HEIGHT), Layout::top_down(Align::Min), |ui| {
            ui.set_width(left);
            ui.spacing_mut().item_spacing.y = 2.0;
            if about.is_empty() {
                ui.add_space((HEIGHT - 20.0) / 2.0);
            }
            ui.label(name);
            if !about.is_empty() {
                dim(ui, about);
            }
        });
    });
}

pub fn line(ui: &mut Ui) {
    let look = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, look.line);
}

/// How much of something is used, from 0 to 1.
pub fn meter(ui: &mut Ui, part: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    paint_meter(ui, rect, part, color);
}

fn paint_meter(ui: &Ui, rect: Rect, part: f32, color: Color32) {
    let round = rect.height() / 2.0;
    ui.painter().rect_filled(rect, round, look(ui).track);
    let part = part.clamp(0.0, 1.0);
    if part > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2((rect.width() * part).max(rect.height()), rect.height()));
        ui.painter().rect_filled(filled, round, color);
    }
}

pub const GAUGE: f32 = 32.0;

/// A small line of the list at the left with a meter below.
pub fn gauge(ui: &mut Ui, name: &str, value: &str, part: f32, color: Color32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), GAUGE), Sense::hover());
    let label = format!("{name} {value}");
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &label));
    let (look, font) = (look(ui), FontId::proportional(SMALL));
    let inside = rect.shrink2(vec2(12.0, 0.0));
    ui.painter().text(inside.left_top(), Align2::LEFT_TOP, name, font.clone(), look.dim);
    ui.painter().text(inside.right_top(), Align2::RIGHT_TOP, value, font, look.text);
    let line = Rect::from_min_size(inside.min + vec2(0.0, 20.0), vec2(inside.width(), 4.0));
    paint_meter(ui, line, part, color);
}

/// Points from left (0) to right (1), each from bottom (0) to top (1).
pub fn graph(ui: &mut Ui, height: f32, points: &[(f32, f32)], color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0_f32, look(ui).line));
    let at =
        |&(x, y): &(f32, f32)| pos2(rect.left() + x * rect.width(), rect.bottom() - 1.0 - y * (rect.height() - 3.0));
    let mut below = Mesh::default();
    for point in points.iter().map(at) {
        let next = below.vertices.len() as u32;
        below.colored_vertex(point, color.gamma_multiply(0.18));
        below.colored_vertex(pos2(point.x, rect.bottom()), color.gamma_multiply(0.18));
        if next > 0 {
            below.add_triangle(next - 2, next - 1, next);
            below.add_triangle(next - 1, next, next + 1);
        }
    }
    painter.add(below);
    painter.add(Shape::line(points.iter().map(at).collect(), Stroke::new(1.5_f32, color)));
}

pub fn dot(ui: &Ui, at: egui::Pos2, color: Option<Color32>) {
    match color {
        Some(color) => ui.painter().circle_filled(at, 4.5, color),
        None => ui.painter().circle_stroke(at, 4.0, Stroke::new(1.5_f32, look(ui).dim)),
    };
}

pub fn chip(ui: &mut Ui, text: &str, color: Option<Color32>) {
    let look = look(ui);
    let shape = ui.painter().layout_no_wrap(text.into(), FontId::proportional(SMALL), look.text);
    let (rect, _) = ui.allocate_exact_size(vec2(shape.size().x + 30.0, 24.0), Sense::hover());
    ui.painter().rect_filled(rect, 12.0, look.hover);
    dot(ui, pos2(rect.left() + 13.0, rect.center().y), color);
    let at = pos2(rect.left() + 22.0, rect.center().y - shape.size().y / 2.0);
    ui.painter().galley(at, shape, look.text);
}

pub fn field(ui: &mut Ui, text: &mut String, hint: &str, width: f32, name: &str) -> Response {
    let hint = RichText::new(hint).color(look(ui).dim);
    let edit = TextEdit::singleline(text).hint_text(hint).desired_width(width - 20.0);
    let response = ui.add(edit.margin(Margin::symmetric(10, 6)).vertical_align(Align::Center));
    let label = name.to_string();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::TextEdit, true, &label));
    response
}

/// One of a few words. Returns whether the user chose another one.
pub fn choice<T: PartialEq + Copy>(ui: &mut Ui, all: &[(T, &str)], chosen: &mut T) -> bool {
    let before = *chosen;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (value, name) in all {
            let look = look(ui);
            let on = *value == before;
            let shape = ui.painter().layout_no_wrap(name.to_string(), FontId::proportional(BODY), look.text);
            let (rect, response) = ui.allocate_exact_size(vec2(shape.size().x + 24.0, HEIGHT), Sense::click());
            let label = name.to_string();
            response.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, on, &label));
            if on || response.hovered() {
                ui.painter().rect_filled(rect, ROUND, if on { look.chosen } else { look.hover });
            }
            focus(ui, &response, ROUND);
            let at = rect.center() - shape.size() / 2.0;
            ui.painter().galley(at, shape, look.text);
            if response.clicked() {
                *chosen = *value;
            }
        }
    });
    *chosen != before
}

const SWITCH: egui::Vec2 = vec2(42.0, 22.0);

pub fn switch(ui: &mut Ui, on: bool, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(SWITCH, Sense::click());
    draw_switch(ui, rect, &response, on, name);
    focus(ui, &response, 11.0);
    response
}

/// For all of a page, at its top. `text` is before it and takes clicks too.
pub fn main_switch(ui: &mut Ui, on: bool, text: &str, name: &str) -> Response {
    let look = look(ui);
    let shape = ui.painter().layout_no_wrap(text.into(), FontId::proportional(BODY), look.text);
    let before = if text.is_empty() { GAP } else { shape.size().x + 2.0 * GAP };
    let (rect, response) = ui.allocate_exact_size(vec2(before + SWITCH.x, HEIGHT), Sense::click());
    ui.painter().galley(pos2(rect.left() + GAP, rect.center().y - shape.size().y / 2.0), shape, look.text);
    let at = pos2(rect.right() - SWITCH.x / 2.0, rect.center().y);
    draw_switch(ui, egui::Rect::from_center_size(at, SWITCH), &response, on, name);
    focus(ui, &response, ROUND);
    response
}

fn draw_switch(ui: &Ui, rect: egui::Rect, response: &Response, on: bool, name: &str) {
    let (look, enabled) = (look(ui), ui.is_enabled());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, on, name));
    let (fill, x) = if on { (look.main, rect.right() - 11.0) } else { (look.track, rect.left() + 11.0) };
    ui.painter().rect_filled(rect, 11.0, fill);
    if response.hovered() {
        ui.painter().rect_stroke(rect, 11.0, Stroke::new(1.0_f32, look.dim), StrokeKind::Outside);
    }
    ui.painter().circle_filled(pos2(x, rect.center().y), 7.5, if on { Color32::WHITE } else { look.dim });
}

/// A big thing to choose, such as a system. It is as wide as it is told.
pub fn tile(ui: &mut Ui, size: egui::Vec2, name: &str, about: &str, chosen: bool) -> Response {
    let look = look(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let label = name.to_string();
    response.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, chosen, &label));
    let fill = if chosen {
        look.chosen
    } else if response.hovered() {
        look.hover
    } else {
        look.card
    };
    let stroke = if chosen { Stroke::new(1.5_f32, look.accent) } else { Stroke::new(1.0_f32, look.line) };
    ui.painter().rect(rect, 8.0, fill, stroke, StrokeKind::Inside);
    focus(ui, &response, 8.0);
    let left = rect.left() + 14.0;
    let font = FontId::new(BODY, bold());
    ui.painter().text(pos2(left, rect.center().y - 1.0), Align2::LEFT_BOTTOM, name, font, look.text);
    let small = FontId::proportional(SMALL);
    ui.painter().text(pos2(left, rect.center().y + 2.0), Align2::LEFT_TOP, about, small, look.dim);
    response
}

/// A line of the list at the left. `about` is below the name.
pub fn entry(ui: &mut Ui, name: &str, about: &str, dot_color: Option<Option<Color32>>, chosen: bool) -> Response {
    let look = look(ui);
    let height = if about.is_empty() { HEIGHT } else { 48.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let label = if about.is_empty() { name.to_string() } else { format!("{name}, {about}") };
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, chosen, &label));
    if chosen || response.hovered() {
        ui.painter().rect_filled(rect, ROUND, if chosen { look.chosen } else { look.hover });
    }
    focus(ui, &response, ROUND);
    let left = rect.left() + if dot_color.is_some() { 30.0 } else { 12.0 };
    let inside = ui.painter().with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
    if about.is_empty() {
        let at = pos2(left, rect.center().y);
        inside.text(at, Align2::LEFT_CENTER, name, FontId::proportional(BODY), look.text);
    } else {
        let y = rect.center().y;
        inside.text(pos2(left, y), Align2::LEFT_BOTTOM, name, FontId::new(BODY, bold()), look.text);
        inside.text(pos2(left, y + 1.0), Align2::LEFT_TOP, about, FontId::proportional(SMALL), look.dim);
    }
    if let Some(color) = dot_color {
        dot(ui, pos2(rect.left() + 16.0, rect.top() + if about.is_empty() { 16.0 } else { 15.0 }), color);
    }
    response
}

/// A line of the list at the left for a kind of things, and how many of them there are.
pub fn shelf(ui: &mut Ui, icon: &str, name: &str, count: Option<usize>, chosen: bool) -> Response {
    let look = look(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    let label = name.to_string();
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, chosen, &label));
    if chosen || response.hovered() {
        ui.painter().rect_filled(rect, ROUND, if chosen { look.chosen } else { look.hover });
    }
    focus(ui, &response, ROUND);
    let y = rect.center().y;
    let color = if chosen { look.accent } else { look.dim };
    ui.painter().text(pos2(rect.left() + 19.0, y), Align2::CENTER_CENTER, icon, FontId::new(15.0, icons()), color);
    ui.painter().text(pos2(rect.left() + 36.0, y), Align2::LEFT_CENTER, name, FontId::proportional(BODY), look.text);
    if let Some(count) = count {
        let at = pos2(rect.right() - 12.0, y);
        ui.painter().text(at, Align2::RIGHT_CENTER, count, FontId::proportional(SMALL), look.dim);
    }
    response
}

/// How a line of a table is written.
#[derive(Clone, Copy, PartialEq)]
pub enum Words {
    Name,
    Plain,
    Small,
    /// A small one that is chosen.
    SmallHot,
}

/// One line, cut where there is no more room.
pub fn words(ui: &Ui, at: egui::Pos2, align: Align2, text: &str, how: Words, width: f32) {
    let look = look(ui);
    let (font, color) = match how {
        Words::Name => (FontId::new(BODY, bold()), look.text),
        Words::Plain => (FontId::proportional(BODY), look.text),
        Words::Small => (FontId::proportional(SMALL), look.dim),
        Words::SmallHot => (FontId::proportional(SMALL), look.text),
    };
    let mut job = LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    let shape = ui.painter().layout_job(job);
    ui.painter().galley(align.anchor_size(at, shape.size()).min, shape, color);
}

/// What things look like that have the same kind of name: its first letter on a colour of its own.
pub fn tile_of(ui: &Ui, rect: Rect, kind: &str) {
    const COLORS: [u32; 6] = [0x3a6ea5, 0x2e7d5b, 0x8a5a9e, 0xa8562f, 0x4f6475, 0xa33f5f];
    let hash = kind.bytes().fold(5381_u32, |hash, byte| hash.wrapping_mul(33) ^ u32::from(byte));
    ui.painter().rect_filled(rect, 7.0, rgb(COLORS[hash as usize % COLORS.len()]));
    let letter: String = kind.chars().find(|c| c.is_alphanumeric()).into_iter().flat_map(char::to_uppercase).collect();
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, letter, FontId::new(15.0, bold()), Color32::WHITE);
}

/// In the middle of `rect`. Without `on` it is for several things, and some of them are chosen.
pub fn check(ui: &Ui, rect: Rect, on: Option<bool>) {
    let look = look(ui);
    let rect = Rect::from_center_size(rect.center(), vec2(18.0, 18.0));
    if on == Some(false) {
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.5_f32, look.dim), StrokeKind::Inside);
        return;
    }
    ui.painter().rect_filled(rect, 4.0, look.main);
    if on.is_some() {
        icon_in(ui, rect, icon::CHECK, 11.0, Color32::WHITE);
    } else {
        ui.painter().rect_filled(Rect::from_center_size(rect.center(), vec2(8.0, 2.0)), 1.0, Color32::WHITE);
    }
}

pub fn icon_in(ui: &Ui, rect: Rect, icon: &str, size: f32, color: Color32) {
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::new(size, icons()), color);
}

/// Several lines of text.
pub fn area(ui: &mut Ui, text: &mut String, hint: &str, width: f32, name: &str) -> Response {
    let hint = RichText::new(hint).color(look(ui).dim);
    let edit = TextEdit::multiline(text).hint_text(hint).desired_width(width - 20.0).desired_rows(2);
    let response = ui.add(edit.margin(Margin::symmetric(10, 6)));
    let label = name.to_string();
    response.widget_info(|| WidgetInfo::labeled(WidgetType::TextEdit, true, &label));
    response
}

/// Content that is not wider than what is good to read, with space around it.
pub fn page<R>(ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let scroll = egui::ScrollArea::vertical().id_salt(id).auto_shrink(false);
    scroll
        .show(ui, |ui| {
            let wide = (ui.available_width() - 2.0 * 28.0).clamp(200.0, 860.0);
            let area = Rect::from_min_size(ui.max_rect().min + vec2(28.0, 4.0), vec2(wide, f32::INFINITY));
            let inside = ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.set_width(wide);
                let result = content(ui);
                ui.add_space(24.0);
                result
            });
            inside.inner
        })
        .inner
}
