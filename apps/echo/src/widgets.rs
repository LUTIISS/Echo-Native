//! Echo's UI kit on top of egui: text, icons, buttons, menus and dialogs that look the same on every system.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, Color32, CursorIcon, FontId, Frame, Galley, Id, Margin, Painter, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, lerp, pos2, vec2,
};

use crate::theme::{self, FAST, IconStyle, Weight, colors, font, icon_font, icons, mono, radius};

// Text

/// One line that ends in an ellipsis when it does not fit.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    spaced_line(ui, text, font, color, max_width, 0.0)
}

fn spaced_line(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32, spacing: f32) -> Arc<Galley> {
    let format = TextFormat { font_id: font, color, extra_letter_spacing: spacing, ..TextFormat::default() };
    let wrap =
        TextWrapping { max_width: max_width.max(0.0), max_rows: 1, break_anywhere: true, ..TextWrapping::default() };
    ui.painter().layout_job(LayoutJob { wrap, ..LayoutJob::single_section(text.to_owned(), format) })
}

/// Text that wraps, with a fixed distance between lines.
pub fn paragraph(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, line_height: f32) -> Arc<Galley> {
    let format = TextFormat { font_id: font, color, line_height: Some(line_height), ..TextFormat::default() };
    let wrap = TextWrapping { max_width: width.max(1.0), ..TextWrapping::default() };
    ui.painter().layout_job(LayoutJob { wrap, ..LayoutJob::single_section(text.to_owned(), format) })
}

/// Like [`paragraph`], with every line centered.
pub fn centered(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, line_height: f32) -> Arc<Galley> {
    let format = TextFormat { font_id: font, color, line_height: Some(line_height), ..TextFormat::default() };
    let wrap = TextWrapping { max_width: width.max(1.0), ..TextWrapping::default() };
    let job = LayoutJob { wrap, halign: egui::Align::Center, ..LayoutJob::single_section(text.to_owned(), format) };
    ui.painter().layout_job(job)
}

/// Paints a galley so that `align` of its box lands on `at`.
pub fn paint(painter: &Painter, galley: Arc<Galley>, align: Align2, at: Pos2) -> Rect {
    let rect = align.anchor_size(at, galley.size());
    // Centered text starts to the left of its own origin.
    painter.galley(rect.min - galley.rect.min.to_vec2(), galley, Color32::PLACEHOLDER);
    rect
}

pub fn icon(painter: &Painter, center: Pos2, glyph: &str, size: f32, style: IconStyle, color: Color32) {
    painter.text(center, Align2::CENTER_CENTER, glyph, icon_font(size, style), color);
}

// Interaction

/// How far a widget is into its hovered and pressed looks, from 0 to 1.
pub struct Feedback {
    pub hover: f32,
    pub press: f32,
}

pub fn feedback(ui: &Ui, response: &Response) -> Feedback {
    let ctx = ui.ctx();
    Feedback {
        hover: ctx.animate_bool_with_time(response.id.with("hover"), response.hovered(), FAST),
        press: ctx.animate_bool_with_time(response.id.with("press"), response.is_pointer_button_down_on(), 0.06),
    }
}

impl Feedback {
    /// Icons grow a little under the pointer and shrink when pressed.
    pub fn icon_scale(&self) -> f32 {
        lerp(lerp(1.0..=1.15, self.hover)..=0.88, self.press)
    }
}

pub fn blend(from: Color32, to: Color32, amount: f32) -> Color32 {
    from.lerp_to_gamma(to, amount)
}

/// Draws into a part of the interface that has already been laid out, without moving anything around it.
pub fn inside<R>(ui: &mut Ui, rect: Rect, id: impl egui::AsIdSalt, content: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(id));
    content(&mut child)
}

/// Draws a part of the window that may not paint outside its place.
pub fn clipped(ui: &mut Ui, rect: Rect, id: impl egui::AsIdSalt, content: impl FnOnce(&mut Ui)) {
    inside(ui, rect, id, |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        content(ui);
    });
}

/// A clickable area with a name for screen readers and a visible keyboard focus.
pub fn clickable(ui: &Ui, rect: Rect, id: impl egui::AsIdSalt, label: &str) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    describe(ui, &response, label);
    response
}

fn describe(ui: &Ui, response: &Response, label: &str) {
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    if response.has_focus() {
        let ring = Stroke::new(2.0, colors(ui).secondary);
        ui.painter().rect_stroke(response.rect, radius::MD, ring, StrokeKind::Inside);
    }
}

/// Quiet words that lead somewhere: a line under them, a hand for the pointer and a ring for the keys. `hint` says
/// where they lead, to a pointer that rests on them and to whoever listens to the screen. `words` are laid out by
/// whoever knows how much room they have. They begin at the left edge of `place`, which is what can be clicked.
pub fn link(ui: &Ui, place: Rect, id: impl egui::AsIdSalt, words: Arc<Galley>, hint: &str) -> Response {
    let palette = colors(ui);
    // A little wider than the words, so that the ring of the keys does not touch the letters.
    let response = clickable(ui, place.expand2(vec2(4.0, 0.0)), id, words.text());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, ui.is_enabled(), words.text()));
    let hover = feedback(ui, &response).hover;
    let written = Align2::LEFT_CENTER.anchor_size(place.left_center(), words.size());
    // The line lies where the letters end, so it touches none of them.
    let under = Stroke::new(1.0, blend(palette.link_line(), palette.foreground, hover));
    ui.painter().hline(written.x_range(), written.bottom(), under);
    let color = blend(palette.secondary, palette.foreground, hover);
    ui.painter().galley_with_override_text_color(written.min - words.rect.min.to_vec2(), words, color);
    response.on_hover_text(hint)
}

/// A row of chips that can be pushed sideways when it is longer than its place. The scroll bar of egui would lie
/// across the lower half of the chips and take their clicks, so there is none: a fading edge shows that there is more.
pub fn chip_row(ui: &mut Ui, background: Color32, content: impl FnOnce(&mut Ui)) {
    const FADE: f32 = 18.0;
    let bars = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    let shown = egui::ScrollArea::horizontal().scroll_bar_visibility(bars).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            content(ui);
        });
    });
    let (place, offset) = (shown.inner_rect, shown.state.clamped_offset().x);
    let clear = Color32::TRANSPARENT;
    let fade = |from: f32, to: f32| {
        let mut mesh = egui::Mesh::default();
        for (x, color) in [(from, background), (to, clear), (to, clear), (from, background)] {
            let y = if mesh.vertices.len() < 2 { place.top() } else { place.bottom() };
            mesh.colored_vertex(pos2(x, y), color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().with_clip_rect(place).add(Shape::mesh(mesh));
    };
    if offset > 0.5 {
        fade(place.left(), place.left() + FADE);
    }
    if offset + place.width() < shown.content_size.x - 0.5 {
        fade(place.right(), place.right() - FADE);
    }
}

/// One of a row of choices, as round as it is high: the days above the list of recordings, the kinds of moments in
/// the analysis of a call. The chosen one is filled with the color of text. `ground` is what the others are filled
/// with: a step away from what the row lies on.
pub fn pill(ui: &mut Ui, id: impl egui::AsIdSalt, label: &str, is_chosen: bool, ground: Color32) -> Response {
    let palette = colors(ui);
    let weight = if is_chosen { Weight::Semibold } else { Weight::Regular };
    let color = if is_chosen { palette.background } else { palette.secondary };
    let text = line(ui, label, font(12.0, weight), color, 240.0);
    let (chip, _) = ui.allocate_exact_size(vec2(text.size().x + 20.0, 22.0), Sense::hover());
    let response = clickable(ui, chip, id, label);
    if is_chosen {
        // The fill is only painted. Whoever listens to the screen hears which one is chosen.
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_selected(true));
    }
    let hover = feedback(ui, &response).hover;
    let fill = if is_chosen { palette.foreground } else { blend(ground, palette.highlight, hover) };
    ui.painter().rect_filled(chip, 11.0, fill);
    paint(ui.painter(), text, Align2::CENTER_CENTER, chip.center());
    response
}

/// What a pointer that rests on something is told, in a window as narrow as the control bar of a call. The words
/// are as wide as the window lets them be, and go on in the next line: the hover text of egui is laid out for a
/// wide window, and the edge of a narrow one would cut it. Whoever listens to the screen hears the words after the
/// name, as with egui's own.
pub fn hover_text(response: Response, text: &str) -> Response {
    /// The frame around the words, and a little air to the edges of the window.
    const AROUND: f32 = 24.0;
    let ctx = &response.ctx;
    let width = (ctx.content_rect().width() - AROUND).min(ctx.global_style().spacing.tooltip_width);
    ctx.accesskit_node_builder(response.id, |node| node.set_description(text));
    egui::Tooltip::for_enabled(&response).width(width).show(|ui| {
        ui.set_max_width(width);
        ui.add(egui::Label::new(text));
    });
    response
}

/// Gives a painted text a place in the tree that screen readers walk through. Painting alone is silent, and a
/// warning that only eyes can find is no warning for everybody. Returns that place, for a tooltip.
pub fn read_aloud(ui: &Ui, rect: Rect, id: impl egui::AsIdSalt, text: &str) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(("read aloud", id)), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    response
}

// Buttons

/// A square button with only an icon. The name appears as a tooltip.
pub fn icon_button(ui: &Ui, rect: Rect, glyph: &str, size: f32, label: &str) -> Response {
    row_icon_button(ui, rect, "", glyph, size, label)
}

/// An icon button in a list, where `row` tells it from the same button in other rows.
pub fn row_icon_button(ui: &Ui, rect: Rect, row: &str, glyph: &str, size: f32, label: &str) -> Response {
    let response = clickable(ui, rect, ("icon", row, label), label);
    let palette = colors(ui);
    let state = feedback(ui, &response);
    ui.painter().rect_filled(rect, radius::SM, palette.highlight.gamma_multiply(state.hover));
    let color = blend(palette.secondary, palette.foreground, state.hover);
    icon(ui.painter(), rect.center(), glyph, size * state.icon_scale(), IconStyle::Bold, color);
    response.on_hover_text(label)
}

/// A square button with a sign on a ground of its own: what the head of the control bar is made of.
pub struct Tile<'a> {
    /// Under this name it stays the same button, with the focus on it, when its label changes.
    pub id: &'a str,
    /// `Primary` and `Destructive` are filled, every other kind is a quiet tile.
    pub kind: ButtonKind,
    /// The sign. Without one it is the square that stops something.
    pub glyph: Option<&'a str>,
    pub label: &'a str,
    /// What a pointer that rests on it is told.
    pub hint: &'a str,
    /// A dot in its corner: something has happened that the button leads to. It has a ring in the color of the
    /// control bar around it.
    pub has_news: bool,
    /// What it does cannot be done right now. It is drawn faintly, takes no click, and its label says why.
    pub enabled: bool,
    /// On the tone of a warning: what it stands for is switched off, and nobody should have to look twice.
    pub alarm: bool,
}

impl<'a> Tile<'a> {
    pub const SIZE: f32 = 32.0;

    /// A tile in a picture of the bar: its look, with no name and nothing to click.
    pub fn pictured(kind: ButtonKind, glyph: Option<&'a str>) -> Self {
        Self { id: "", kind, glyph, label: "", hint: "", has_news: false, enabled: true, alarm: false }
    }

    pub fn show(self, ui: &Ui, rect: Rect) -> Response {
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let mut response = ui.interact(rect, ui.scope_id().with(("tile", self.id)), sense);
        if self.enabled {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        self.paint(ui, rect, &feedback(ui, &response));
        response.widget_info(|| WidgetInfo::labeled(Role::Button, self.enabled, self.label));
        if response.has_focus() {
            let ring = Stroke::new(2.0, colors(ui).secondary);
            ui.painter().rect_stroke(rect.expand(2.0), radius::XL, ring, StrokeKind::Middle);
        }
        hover_text(response, self.hint)
    }

    /// What the tile looks like, this far into its hovered and pressed looks.
    pub fn paint(&self, ui: &Ui, rect: Rect, state: &Feedback) {
        let palette = colors(ui);
        let (fill, edge, sign) = match self.kind {
            _ if self.alarm => (
                blend(palette.surface_raised, palette.destructive, 0.26 + 0.1 * state.hover),
                blend(palette.border, palette.destructive, 0.7),
                palette.destructive_text,
            ),
            ButtonKind::Primary => {
                let fill = blend(palette.foreground, palette.canvas, state.hover * 0.12);
                (fill, fill, palette.background)
            }
            ButtonKind::Destructive => {
                let fill = blend(palette.destructive, Color32::WHITE, state.hover * 0.1);
                (fill, fill, Color32::WHITE)
            }
            ButtonKind::Outline | ButtonKind::Quiet | ButtonKind::Raised => (
                blend(palette.surface_raised, palette.highlight, state.hover * 0.6),
                blend(palette.border, palette.border_strong, state.hover),
                palette.foreground,
            ),
        };
        let mut painter = ui.painter().clone();
        if !self.enabled {
            painter.multiply_opacity(0.4);
        }
        let shrunk = rect.shrink2(rect.size() * 0.015 * state.press);
        painter.rect(shrunk, radius::LG, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        match self.glyph {
            Some(glyph) => icon(&painter, rect.center(), glyph, 16.0 * state.icon_scale(), IconStyle::Bold, sign),
            None => {
                let square = Rect::from_center_size(rect.center(), Vec2::splat(10.0 * state.icon_scale()));
                painter.rect_filled(square, 2.0, sign);
            }
        }
        if self.has_news {
            // On the corner, with a ring in the color of the bar, so that it is a dot and not a part of the tile.
            let center = rect.right_top() + vec2(-3.0, 3.0);
            ui.painter().circle_filled(center, 6.0, palette.chrome);
            ui.painter().circle_filled(center, 4.0, palette.foreground);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// A border around the canvas.
    Outline,
    /// Like `Outline`, for a way out that should not draw attention.
    Quiet,
    /// Like `Outline`, for the sidebar.
    Raised,
    /// The main action: inverted colors.
    Primary,
    Destructive,
}

pub struct Button<'a> {
    label: &'a str,
    /// The name under which the button stays the same one, and what a screen reader says in the place of the label.
    known_as: Option<(&'a str, &'a str)>,
    icon: Option<&'a str>,
    /// The icon's own color. By default it matches the text.
    icon_color: Option<Color32>,
    /// A small arrow after the label, and whether it has given way to a sign that turns.
    arrow: Option<(&'a str, bool)>,
    kind: ButtonKind,
    height: f32,
    size: f32,
    padding: f32,
    enabled: bool,
    on_card: bool,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, kind: ButtonKind) -> Self {
        let (height, size, padding) = (30.0, 14.0, 14.0);
        let (known_as, icon, icon_color, arrow) = (None, None, None, None);
        Self { label, known_as, icon, icon_color, arrow, kind, height, size, padding, enabled: true, on_card: false }
    }

    /// For a button whose label is a value that changes, such as the model that is chosen. Under `id` it stays the
    /// same button when the value changes, so a menu that is open under it stays open. A screen reader says `name`
    /// in the place of the label: the value alone does not tell what it is the value of.
    pub fn known_as(mut self, id: &'a str, name: &'a str) -> Self {
        self.known_as = Some((id, name));
        self
    }

    /// For a button on a card. A card is as dark as a raised surface, so the usual outline disappears on it.
    pub fn on_card(mut self) -> Self {
        self.on_card = true;
        self
    }

    pub fn icon(mut self, glyph: &'a str) -> Self {
        self.icon = Some(glyph);
        self
    }

    /// For a button that opens a menu: a small arrow after the label, pointing to where the menu appears. While
    /// what was chosen there is `working`, a sign turns in the place of the arrow.
    pub fn opens(mut self, arrow: &'a str, working: bool) -> Self {
        self.arrow = Some((arrow, working));
        self
    }

    /// A filled dot, the sign of recording.
    pub fn record_dot(mut self, color: Color32) -> Self {
        (self.icon, self.icon_color) = (Some(icons::CIRCLE), Some(color));
        self
    }

    /// For rows of settings.
    pub fn small(mut self) -> Self {
        (self.height, self.size, self.padding) = (28.0, 12.0, 10.0);
        self
    }

    /// For dialogs.
    pub fn dialog(mut self) -> Self {
        (self.height, self.size, self.padding) = (32.0, 13.0, 16.0);
        self
    }

    /// For the one thing to do on a screen.
    pub fn large(mut self) -> Self {
        (self.height, self.size, self.padding) = (40.0, 15.0, 20.0);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn weight(&self) -> Weight {
        match self.kind {
            ButtonKind::Quiet => Weight::Regular,
            ButtonKind::Outline | ButtonKind::Raised => Weight::Medium,
            ButtonKind::Primary | ButtonKind::Destructive => Weight::Semibold,
        }
    }

    const ICON_GAP: f32 = 6.0;
    const ARROW: f32 = 12.0;

    /// How much room the arrow takes after the label.
    fn after(&self) -> f32 {
        if self.arrow.is_some() { Self::ICON_GAP + Self::ARROW } else { 0.0 }
    }

    /// How wide the button is when nothing limits it. In a narrower place its label ends in an ellipsis.
    pub fn width(&self, ui: &Ui) -> f32 {
        let text = line(ui, self.label, font(self.size, self.weight()), Color32::WHITE, f32::INFINITY).size().x;
        let before = if self.icon.is_some() { self.size + 2.0 + Self::ICON_GAP } else { 0.0 };
        text + self.padding * 2.0 + before + self.after()
    }

    /// Takes the space it needs in the current layout.
    pub fn show(self, ui: &mut Ui) -> Response {
        let (rect, _) = ui.allocate_exact_size(vec2(self.width(ui), self.height), Sense::hover());
        self.show_in(ui, rect)
    }

    /// Fills a given place.
    pub fn show_in(self, ui: &Ui, rect: Rect) -> Response {
        let palette = colors(ui);
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (id, name) = self.known_as.unwrap_or((self.label, self.label));
        let mut response = ui.interact(rect, ui.scope_id().with(("button", id)), sense);
        if self.enabled {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        let state = feedback(ui, &response);
        let (edge, edge_hovered) = if self.on_card {
            (palette.border_strong, palette.secondary)
        } else {
            (palette.border, palette.border_strong)
        };
        let (fill, border, text) = match self.kind {
            ButtonKind::Outline | ButtonKind::Quiet => (
                blend(Color32::TRANSPARENT, palette.surface, state.hover),
                blend(edge, edge_hovered, state.hover),
                if self.kind == ButtonKind::Quiet { palette.secondary } else { palette.foreground },
            ),
            ButtonKind::Raised => (
                blend(palette.surface_raised, palette.highlight, state.hover * 0.6),
                blend(edge, edge_hovered, state.hover),
                palette.foreground,
            ),
            ButtonKind::Primary => {
                let fill = blend(palette.foreground, palette.canvas, state.hover * 0.12);
                (fill, fill, palette.background)
            }
            ButtonKind::Destructive => {
                let fill = blend(palette.destructive, Color32::WHITE, state.hover * 0.1);
                (fill, fill, Color32::WHITE)
            }
        };
        let mut painter = ui.painter().clone();
        if !self.enabled {
            painter.multiply_opacity(0.4);
        }
        let shrunk = rect.shrink2(rect.size() * 0.015 * state.press);
        painter.rect(shrunk, radius::MD, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        let after = self.after();
        let galley = line(ui, self.label, font(self.size, self.weight()), text, rect.width() - self.padding - after);
        let icon_size = self.size + 2.0;
        let before = if self.icon.is_some() { icon_size + Self::ICON_GAP } else { 0.0 };
        let left = rect.center().x - (galley.size().x + before + after) / 2.0;
        if let Some(glyph) = self.icon {
            let center = pos2(left + icon_size / 2.0, rect.center().y);
            // A colored icon is a solid sign, the others are line drawings.
            let style = if self.icon_color.is_some() { IconStyle::Fill } else { IconStyle::Bold };
            icon(&painter, center, glyph, icon_size * state.icon_scale(), style, self.icon_color.unwrap_or(text));
        }
        let label = paint(&painter, galley, Align2::LEFT_CENTER, pos2(left + before, rect.center().y));
        if let Some((glyph, working)) = self.arrow {
            let center = pos2(label.right() + after - Self::ARROW / 2.0, rect.center().y);
            if working {
                spinner(ui, center, Self::ARROW + 2.0, text);
            } else {
                // On a ground of its own color the arrow is as loud as the label. Next to a value on a quiet
                // button it is a quiet sign, like the arrow of a field with a list.
                let is_filled = matches!(self.kind, ButtonKind::Primary | ButtonKind::Destructive);
                let color = if is_filled { text } else { palette.secondary };
                icon(&painter, center, glyph, Self::ARROW, IconStyle::Bold, color);
            }
        }
        response.widget_info(|| WidgetInfo::labeled(Role::Button, self.enabled, name));
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), radius::LG, Stroke::new(2.0, palette.secondary), StrokeKind::Middle);
        }
        response
    }
}

// Fields

/// A bordered box with a value and a small arrow that opens a list.
pub fn combo<T: Clone + PartialEq>(
    ui: &Ui,
    rect: Rect,
    id: &str,
    value: &T,
    options: &[(T, String, Option<String>)],
) -> Option<T> {
    let palette = colors(ui);
    let current = options.iter().find(|(option, ..)| option == value).map_or("", |(_, label, _)| label.as_str());
    let response = clickable(ui, rect, id, current);
    let state = feedback(ui, &response);
    let border = blend(palette.border_strong, palette.secondary, state.hover * 0.4);
    ui.painter().rect(rect, radius::MD, palette.card, Stroke::new(1.0, border), StrokeKind::Inside);
    let text = line(ui, current, font(14.0, Weight::Regular), palette.foreground, rect.width() - 38.0);
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(rect.left() + 10.0, rect.center().y));
    let arrow = pos2(rect.right() - 14.0, rect.center().y);
    icon(ui.painter(), arrow, icons::CARET_DOWN, 10.0, IconStyle::Bold, palette.secondary);

    let mut chosen = None;
    popup(egui::Popup::menu(&response).id(response.id.with("list")).gap(4.0), rect.width(), |ui| {
        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
            for (index, (option, label, note)) in options.iter().enumerate() {
                if option_item(ui, index, label, note.as_deref(), option == value).clicked() {
                    chosen = Some(option.clone());
                }
            }
        });
    });
    chosen
}

/// `index` tells two options with the same label apart.
fn option_item(ui: &mut Ui, index: usize, label: &str, note: Option<&str>, selected: bool) -> Response {
    let palette = colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let response = clickable(ui, rect, ("option", index), label);
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, radius::SM, palette.highlight);
    }
    let mut right = rect.right() - 10.0;
    if let Some(note) = note {
        let note = line(ui, note, font(11.0, Weight::Regular), palette.success, rect.width() / 2.0);
        right = paint(ui.painter(), note, Align2::RIGHT_CENTER, pos2(right, rect.center().y)).left() - 8.0;
    }
    let weight = if selected { Weight::Semibold } else { Weight::Regular };
    let text = line(ui, label, font(13.0, weight), palette.foreground, right - rect.left() - 10.0);
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(rect.left() + 10.0, rect.center().y));
    response
}

/// Like [`combo`], for lists that are too long to look through: typing narrows them down.
pub fn finder(ui: &Ui, rect: Rect, id: &str, value: &str, hint: &str, options: &[(String, String)]) -> Option<String> {
    let palette = colors(ui);
    let response = clickable(ui, rect, id, value);
    let state = feedback(ui, &response);
    let border = blend(palette.border_strong, palette.secondary, state.hover * 0.4);
    ui.painter().rect(rect, radius::MD, palette.card, Stroke::new(1.0, border), StrokeKind::Inside);
    let text = line(ui, value, font(14.0, Weight::Regular), palette.foreground, rect.width() - 38.0);
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(rect.left() + 10.0, rect.center().y));
    let arrow = pos2(rect.right() - 14.0, rect.center().y);
    icon(ui.painter(), arrow, icons::CARET_DOWN, 10.0, IconStyle::Bold, palette.secondary);
    search_list(ui, &response, rect.width().max(300.0), egui::RectAlign::BOTTOM_END, value, hint, options)
}

/// The list of a [`finder`] under whatever has opened it: its own field, or a button. `width` includes the border
/// and the padding, and `value` is the name of the option that is chosen now. Returns the option that was chosen.
pub fn search_list(
    ui: &Ui,
    opener: &Response,
    width: f32,
    align: egui::RectAlign,
    value: &str,
    hint: &str,
    options: &[(String, String)],
) -> Option<String> {
    let list = popover_id(opener);
    let menu = egui::Popup::menu(opener).gap(4.0).align(align);
    let menu = menu.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let mut chosen = None;
    let shown = popup(menu, width, |ui| {
        let search = list.with("search");
        let mut wanted = ui.data_mut(|data| data.get_temp::<String>(search)).unwrap_or_default();
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        input(ui, place, "search", &mut wanted, hint).request_focus();
        ui.add_space(4.0);
        let words: Vec<String> = wanted.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let found: Vec<&(String, String)> = options
            .iter()
            .filter(|(id, name)| {
                let text = format!("{} {}", id.to_lowercase(), name.to_lowercase());
                words.iter().all(|word| text.contains(word))
            })
            .collect();
        egui::ScrollArea::vertical().max_height(260.0).show_rows(ui, 30.0, found.len(), |ui, rows| {
            for (index, (id, name)) in found[rows.clone()].iter().enumerate() {
                if option_item(ui, rows.start + index, name, None, name == value).clicked() {
                    chosen = Some(id.clone());
                    ui.close();
                }
            }
        });
        if ui.input(|input| input.key_pressed(egui::Key::Enter))
            && let [(id, _), ..] = found[..]
        {
            chosen = Some(id.clone());
            ui.close();
        }
        ui.data_mut(|data| data.insert_temp(search, wanted));
    });
    if shown.is_none() || chosen.is_some() {
        ui.data_mut(|data| data.remove::<String>(list.with("search")));
    }
    chosen
}

/// A field for one line of text, in a box.
pub fn input(ui: &mut Ui, rect: Rect, id: &str, text: &mut String, hint: &str) -> Response {
    let edit = egui::TextEdit::singleline(text).hint_text(hint);
    boxed(ui, rect, id, edit, 14.0)
}

/// Like [`input`], for a key that nobody should read over the shoulder.
pub fn secret_input(ui: &mut Ui, rect: Rect, id: &str, text: &mut String, hint: &str) -> Response {
    let edit = egui::TextEdit::singleline(text).hint_text(hint).password(true);
    boxed(ui, rect, id, edit, 14.0)
}

/// Like [`input`], for as many lines as fit.
pub fn text_area(ui: &mut Ui, rect: Rect, id: &str, text: &mut String, hint: &str) -> Response {
    let edit = egui::TextEdit::multiline(text).hint_text(hint).desired_rows(1).align(Align2::LEFT_TOP);
    boxed(ui, rect, id, edit, 14.0)
}

/// Like [`text_area`], for a message that Enter sends: Shift with Enter begins a new line. Whoever shows the
/// field looks for the Enter key itself.
pub fn message_area(ui: &mut Ui, rect: Rect, id: &str, text: &mut String, hint: &str) -> Response {
    let breaks = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter);
    let edit = egui::TextEdit::multiline(text).hint_text(hint).desired_rows(1).return_key(breaks);
    boxed(ui, rect, id, edit, 14.0)
}

fn boxed(ui: &mut Ui, rect: Rect, id: &str, edit: egui::TextEdit, size: f32) -> Response {
    let palette = colors(ui);
    let id = ui.scope_id().with(("input", id));
    let has_focus = ui.ctx().memory(|memory| memory.has_focus(id));
    let grown = ui.ctx().animate_bool_with_time(id.with("focus"), has_focus, FAST);
    let border = blend(palette.border_strong, palette.secondary, grown);
    ui.painter().rect(rect, radius::MD, palette.surface_raised, Stroke::new(1.0, border), StrokeKind::Inside);
    let is_line = rect.height() < 50.0;
    let inner = rect.shrink2(vec2(10.0, if is_line { 0.0 } else { 9.0 }));
    let edit = edit
        .id(id)
        .font(font(size, Weight::Regular))
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .desired_width(inner.width());
    let edit = if is_line { edit.align(Align2::LEFT_CENTER) } else { edit };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt(id));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    if is_line {
        return child.put(inner, edit);
    }
    // The whole box can be clicked, not only the lines that are there already.
    let edit = edit.min_size(inner.size());
    egui::ScrollArea::vertical().auto_shrink(false).show(&mut child, |ui| ui.add(edit)).inner
}

/// On or off. Returns the new value after a click.
pub fn switch(ui: &Ui, right_center: Pos2, id: &str, label: &str, on: bool) -> Option<bool> {
    Switch::new(label, on).show(ui, right_center, id).0
}

/// A switch at the right end of a row, for one that needs more than [`switch`] gives.
pub struct Switch<'a> {
    label: &'a str,
    on: bool,
    hint: Option<&'a str>,
    is_named: bool,
}

impl<'a> Switch<'a> {
    const SIZE: Vec2 = vec2(36.0, 20.0);
    /// Between the name and the switch.
    const GAP: f32 = 10.0;

    pub fn new(label: &'a str, on: bool) -> Self {
        Self { label, on, hint: None, is_named: false }
    }

    /// What the switch means, in a sentence: a tooltip for the pointer, and what a screen reader says after the name.
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }

    /// Writes the label before the switch, where a click on it counts as well. Without room for that, the switch
    /// stands alone and is still called by its label.
    pub fn named(mut self, is_named: bool) -> Self {
        self.is_named = is_named;
        self
    }

    fn name(&self, ui: &Ui) -> Arc<Galley> {
        line(ui, self.label, font(13.0, Weight::Regular), colors(ui).foreground, f32::INFINITY)
    }

    /// How wide the switch is with its label written before it, and without it.
    pub fn widths(&self, ui: &Ui) -> (f32, f32) {
        (self.name(ui).size().x + Self::GAP + Self::SIZE.x, Self::SIZE.x)
    }

    /// Returns the new value after a click, and the place that the switch takes together with its label.
    pub fn show(self, ui: &Ui, right_center: Pos2, id: &str) -> (Option<bool>, Rect) {
        let palette = colors(ui);
        let rect = Rect::from_min_size(right_center - vec2(Self::SIZE.x, Self::SIZE.y / 2.0), Self::SIZE);
        let name = self.is_named.then(|| self.name(ui));
        let place = match &name {
            Some(name) => rect.with_min_x(rect.left() - Self::GAP - name.size().x),
            None => rect,
        };
        let mut response = clickable(ui, place.expand(6.0), ("switch", id), self.label);
        response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), self.on, self.label));
        if let Some(hint) = self.hint {
            // egui also hands the words of a tooltip to screen readers, as what is said after the name.
            response = response.on_hover_text(hint);
        }
        if let Some(name) = name {
            paint(ui.painter(), name, Align2::LEFT_CENTER, place.left_center());
        }
        let slid = ui.ctx().animate_bool_with_time(response.id.with("on"), self.on, FAST);
        let track = blend(palette.border_strong, palette.foreground, slid);
        ui.painter().rect_filled(rect, Self::SIZE.y / 2.0, track);
        let knob = pos2(lerp(rect.left() + 10.0..=rect.right() - 10.0, slid), rect.center().y);
        ui.painter().circle_filled(knob, 7.0, blend(palette.canvas, palette.background, slid));
        (response.clicked().then_some(!self.on), place)
    }
}

/// Parts of a screen, side by side. A part may have a number after its name, such as how many notes it holds.
/// Returns the one that was clicked, and the place that all of them take.
pub fn tabs<T: Copy + PartialEq>(
    ui: &Ui,
    left_center: Pos2,
    current: T,
    tabs: &[(T, &str, usize)],
) -> (Option<T>, Rect) {
    let palette = colors(ui);
    let mut chosen = None;
    let mut left = left_center.x;
    for (tab, label, count) in tabs {
        let active = *tab == current;
        let weight = if active { Weight::Semibold } else { Weight::Medium };
        let (width, number) = tab_parts(ui, label, *count);
        let room = number.as_ref().map_or(0.0, |number| number.size().x + 6.0);
        let rect = Rect::from_min_size(pos2(left, left_center.y - 16.0), vec2(width + room + 24.0, 32.0));
        // Said together with the name. The tab is known by its name alone, so it stays the same one, with the focus
        // on it, when the number changes.
        let spoken = (*count > 0).then(|| format!("{label} {count}"));
        let response = clickable(ui, rect, ("tab", *label), spoken.as_deref().unwrap_or(label));
        if active {
            // The ground of the open part is only painted. Whoever listens to the screen hears which one it is.
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_selected(true));
        }
        let hover = feedback(ui, &response).hover;
        let fill = if active { palette.surface } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(rect, radius::MD, fill);
        let color = if active { palette.foreground } else { blend(palette.secondary, palette.foreground, hover) };
        let name = line(ui, label, font(14.0, weight), color, 200.0);
        paint(ui.painter(), name, Align2::CENTER_CENTER, pos2(rect.left() + 12.0 + width / 2.0, rect.center().y));
        if let Some(number) = number {
            paint(ui.painter(), number, Align2::RIGHT_CENTER, pos2(rect.right() - 12.0, rect.center().y));
        }
        if response.clicked() && !active {
            chosen = Some(*tab);
        }
        left = rect.right() + 4.0;
    }
    let right = (left - 4.0).max(left_center.x);
    (chosen, Rect::from_min_max(pos2(left_center.x, left_center.y - 16.0), pos2(right, left_center.y + 16.0)))
}

/// How wide the name of a tab is, and the number that stands after it.
fn tab_parts(ui: &Ui, label: &str, count: usize) -> (f32, Option<Arc<Galley>>) {
    let palette = colors(ui);
    // As wide as the bold text, so that nothing moves when the tab changes.
    let width = line(ui, label, font(14.0, Weight::Semibold), palette.foreground, 200.0).size().x;
    let number = (count > 0).then(|| count.to_string());
    (width, number.map(|number| line(ui, &number, mono(11.0, Weight::Regular), palette.secondary, 60.0)))
}

/// How wide [`tabs`] are, for whoever has to give them a place that ends at an edge.
pub fn tabs_width<T>(ui: &Ui, tabs: &[(T, &str, usize)]) -> f32 {
    let wide = |(_, label, count): &(T, &str, usize)| {
        let (width, number) = tab_parts(ui, label, *count);
        width + number.map_or(0.0, |number| number.size().x + 6.0) + 24.0
    };
    tabs.iter().map(wide).sum::<f32>() + 4.0 * tabs.len().saturating_sub(1) as f32
}

/// A track with a filled part, used for seeking and for the volume. Returns the new value while it is dragged.
pub fn slider(ui: &Ui, rect: Rect, id: &str, label: &str, value: f32, thickness: f32, thumb: f32) -> Option<f32> {
    let palette = colors(ui);
    let response =
        ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let value = value.clamp(0.0, 1.0);
    response.widget_info(|| WidgetInfo::slider(ui.is_enabled(), f64::from(value), label));
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), thickness));
    let x = lerp(track.x_range(), value);
    let painter = ui.painter();
    painter.rect_filled(track, thickness / 2.0, palette.border);
    painter.rect_filled(track.with_max_x(x), thickness / 2.0, palette.foreground);
    let grown = feedback(ui, &response).hover;
    painter.circle_filled(pos2(x, rect.center().y), thumb * (1.0 + 0.1 * grown), palette.foreground);
    let step = ui.input(|input| {
        let right = input.key_pressed(egui::Key::ArrowRight);
        let left = input.key_pressed(egui::Key::ArrowLeft);
        f32::from(i8::from(right) - i8::from(left)) * 0.05
    });
    if response.has_focus() && step != 0.0 {
        return Some((value + step).clamp(0.0, 1.0));
    }
    let pointer = response.interact_pointer_pos()?;
    Some(((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0))
}

/// Small marks above the track of a [`slider`], for moments that a search has found. `marks` go from 0 to 1 along
/// the track and come in their order, `current` is the one at which the search stands. Drawn before the slider, so
/// that its thumb lies on top of them.
pub fn slider_marks(ui: &Ui, rect: Rect, thickness: f32, marks: impl Iterator<Item = f32>, current: Option<f32>) {
    let palette = colors(ui);
    let bottom = rect.center().y - thickness / 2.0 - 1.0;
    let place = |at: f32| lerp(rect.x_range(), at.clamp(0.0, 1.0)).round();
    let mark = |x: f32, size: Vec2, color: Color32| {
        let mark = Rect::from_min_max(pos2(x - size.x / 2.0, bottom - size.y), pos2(x + size.x / 2.0, bottom));
        ui.painter().rect_filled(mark, size.x / 2.0, color);
    };
    let mut last = f32::NEG_INFINITY;
    for x in marks.map(place) {
        // A long call has more lines than its track has points, and marks that touch are a bar that says nothing.
        if x - last >= 4.0 {
            mark(x, vec2(2.0, 7.0), palette.found_mark);
            last = x;
        }
    }
    // A recording with a damaged time has no place on the track.
    if let Some(x) = current.map(place).filter(|x| x.is_finite()) {
        mark(x, vec2(4.0, 10.0), palette.found_mark_current);
    }
}

/// Asks for the next picture of a moving sign. Thirty a second are smooth enough. Without a limit a window that is
/// hidden behind others, where no screen sets the pace, would keep a whole processor core busy.
pub fn keep_moving(ui: &Ui) {
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// A thin bar that fills up. Without a value it runs back and forth.
pub fn progress(ui: &Ui, rect: Rect, fraction: Option<f32>) {
    let palette = colors(ui);
    let rounding = rect.height() / 2.0;
    ui.painter().rect_filled(rect, rounding, palette.border);
    let (from, to) = match fraction {
        Some(fraction) => {
            let shown =
                ui.ctx().animate_value_with_time(ui.scope_id().with(("progress", rect.top() as i32)), fraction, 0.4);
            (0.0, shown.clamp(0.0, 1.0))
        }
        None => {
            keep_moving(ui);
            let phase = (ui.input(|i| i.time) / 1.5).fract() as f32;
            let start = 0.7 * phase;
            (start, start + 0.3)
        }
    };
    let filled = Rect::from_x_y_ranges(lerp(rect.x_range(), from)..=lerp(rect.x_range(), to), rect.y_range());
    ui.painter().rect_filled(filled, rounding, palette.foreground);
}

pub fn spinner(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    keep_moving(ui);
    let turn = (ui.input(|i| i.time) as f32).fract() * std::f32::consts::TAU;
    for spoke in 0..8 {
        let angle = turn + spoke as f32 * std::f32::consts::TAU / 8.0;
        let direction = Vec2::angled(angle);
        let shade = color.gamma_multiply(0.2 + 0.8 * spoke as f32 / 7.0);
        ui.painter().line_segment(
            [center + direction * size * 0.25, center + direction * size * 0.45],
            Stroke::new(1.5, shade),
        );
    }
}

/// Three dots that jump one after another while more text is on its way.
pub fn waiting_dots(ui: &Ui, left: Pos2) {
    keep_moving(ui);
    let time = ui.input(|input| input.time);
    for dot in 0..3 {
        let phase = ((time - f64::from(dot) * 0.15) / 0.8 * std::f64::consts::TAU).sin() as f32;
        let up = (phase * 0.5 + 0.5).powi(2);
        let color = colors(ui).secondary.gamma_multiply(0.3 + 0.7 * up);
        ui.painter().circle_filled(left + vec2(dot as f32 * 9.0, -3.0 * up), 2.5, color);
    }
}

// Menus and dialogs

fn menu_frame(ui: &Ui) -> Frame {
    let palette = colors(ui);
    Frame::new()
        .fill(palette.surface_raised)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(radius::LG)
        .inner_margin(Margin::same(4))
        .shadow(ui.visuals().popup_shadow)
}

/// Shows a popup in Echo's look. `width` includes the border and the padding.
fn popup<R>(popup: egui::Popup<'_>, width: f32, content: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let inner = width - 10.0;
    popup
        .frame(Frame::NONE)
        .show(|ui| {
            menu_frame(ui)
                .show(ui, |ui| {
                    ui.set_width(inner);
                    content(ui)
                })
                .inner
        })
        .map(|shown| shown.inner)
}

/// The menu that opens on a right click. It stays open until an item calls `ui.close()`, so it can have pages.
pub fn context_menu(response: &Response, width: f32, content: impl FnOnce(&mut Ui)) {
    let menu = egui::Popup::context_menu(response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    popup(menu, width, content);
}

/// The menu that opens under a button.
pub fn dropdown(response: &Response, width: f32, content: impl FnOnce(&mut Ui)) {
    popup(egui::Popup::menu(response).align(egui::RectAlign::BOTTOM_END).gap(4.0), width, content);
}

/// The menu that opens under a button at the left of its row. Both begin at the same left edge, as with
/// [`menu_above`].
pub fn menu_below(response: &Response, width: f32, content: impl FnOnce(&mut Ui)) {
    popup(egui::Popup::menu(response).align(egui::RectAlign::BOTTOM_START).gap(4.0), width, content);
}

/// A panel that opens under a button and stays until something in it closes it, or a click lands elsewhere: a list
/// with a search of its own. `width` includes the border and the padding. Returns what `content` returns while the
/// panel is open.
pub fn popover<R>(
    response: &Response,
    width: f32,
    align: egui::RectAlign,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    const PADDING: i8 = 8;
    let panel = egui::Popup::menu(response).align(align).gap(6.0);
    let panel = panel.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).frame(Frame::NONE);
    let shown = panel.show(|ui| {
        let palette = colors(ui);
        let frame = Frame::new()
            .fill(palette.surface_raised)
            .stroke(Stroke::new(1.0, palette.border_strong))
            .corner_radius(radius::XL)
            .inner_margin(Margin::same(PADDING))
            .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(96) });
        frame
            .show(ui, |ui| {
                ui.set_width(width - 2.0 * f32::from(PADDING) - 2.0);
                content(ui)
            })
            .inner
    });
    shown.map(|shown| shown.inner)
}

/// Under which name egui remembers whether the [`popover`] of a button is open, to open or close it from elsewhere.
pub fn popover_id(response: &Response) -> Id {
    egui::Popup::default_response_id(response)
}

/// The menu that opens above a button, for one at the lower edge of the window. Both begin at the same left edge.
pub fn menu_above(response: &Response, width: f32, content: impl FnOnce(&mut Ui)) {
    popup(egui::Popup::menu(response).align(egui::RectAlign::TOP_START).gap(6.0), width, content);
}

pub fn menu_title(ui: &mut Ui, text: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let galley = spaced_line(ui, text, font(10.0, Weight::Bold), colors(ui).secondary, rect.width() - 20.0, 0.5);
    paint(ui.painter(), galley, Align2::LEFT_CENTER, pos2(rect.left() + 10.0, rect.center().y));
}

pub struct MenuItem<'a> {
    pub label: &'a str,
    pub icon: Option<(&'a str, Color32)>,
    pub trailing: Option<&'a str>,
    /// A quiet word at the right end, in the font of one width: the ending of a file. It stands where `trailing`
    /// would, so an item has one of the two.
    pub note: Option<&'a str>,
    pub indent: f32,
    pub selected: bool,
    pub destructive: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(label: &'a str) -> Self {
        Self { label, icon: None, trailing: None, note: None, indent: 0.0, selected: false, destructive: false }
    }

    pub fn show(self, ui: &mut Ui) -> bool {
        let palette = colors(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        // Two folders may have the same name, so the place in the menu counts.
        let response = clickable(ui, rect, ("item", self.label, rect.top() as i32), self.label);
        if self.selected || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(rect, radius::SM, palette.highlight);
        }
        if self.selected {
            // The ground of the chosen item is only painted. Whoever listens to the menu hears which one it is.
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_selected(true));
        }
        let mut left = rect.left() + 10.0 + self.indent;
        if let Some((glyph, color)) = self.icon {
            icon(ui.painter(), pos2(left + 7.0, rect.center().y), glyph, 14.0, IconStyle::Fill, color);
            left += 22.0;
        }
        let color = if self.destructive { palette.destructive_text } else { palette.foreground };
        let weight = if self.selected { Weight::Semibold } else { Weight::Regular };
        let mut right = rect.right() - 26.0;
        if let Some(note) = self.note {
            let at = pos2(rect.right() - 10.0, rect.center().y);
            let word = line(ui, note, mono(12.0, Weight::Regular), palette.secondary, rect.width() / 2.0);
            right = paint(ui.painter(), word, Align2::RIGHT_CENTER, at).left() - 10.0;
            // A painted word is silent. Whoever listens to the screen hears it after the name of the item.
            ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(note));
        }
        let text = line(ui, self.label, font(13.0, weight), color, right - left);
        paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(left, rect.center().y));
        if let Some(glyph) = self.trailing {
            let at = pos2(rect.right() - 14.0, rect.center().y);
            icon(ui.painter(), at, glyph, 12.0, IconStyle::Bold, palette.foreground);
        }
        response.clicked()
    }
}

/// Quiet words in a menu that has nothing to choose from yet. They take as many lines as they need.
pub fn menu_note(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    let words = paragraph(ui, text, font(12.0, Weight::Regular), colors(ui).secondary, width - 20.0, 17.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, words.size().y + 12.0), Sense::hover());
    paint(ui.painter(), words, Align2::LEFT_TOP, rect.min + vec2(10.0, 6.0));
    read_aloud(ui, rect, "note", text);
}

pub fn menu_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    // A menu is as dark as a card, where the usual border cannot be seen.
    let line = Stroke::new(1.0, colors(ui).card_divider);
    ui.painter().hline(rect.shrink2(vec2(8.0, 0.0)).x_range(), rect.center().y, line);
}

/// A question about something that cannot be taken back. `Some(true)` confirms, `Some(false)` backs out.
pub fn confirm(ui: &Ui, title: &str, text: &str, back: &str, action: &str) -> Option<bool> {
    question(ui, title, text, back, (action, ButtonKind::Destructive))
}

/// A question that must be answered, with a button of this kind for "yes". `Some(true)` is that button,
/// `Some(false)` the other one.
pub fn question(ui: &Ui, title: &str, text: &str, back: &str, (action, kind): (&str, ButtonKind)) -> Option<bool> {
    let palette = colors(ui);
    let frame = Frame::new()
        .fill(palette.surface_raised)
        .corner_radius(radius::WINDOW)
        .inner_margin(Margin::same(20))
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(70) });
    let modal = egui::Modal::new(Id::unique("confirm")).frame(frame).backdrop_color(Color32::from_black_alpha(102));
    let shown = modal.show(ui.ctx(), |ui| {
        ui.set_width(300.0);
        let title_text = paragraph(ui, title, font(15.0, Weight::Semibold), palette.foreground, 300.0, 20.0);
        let body = paragraph(ui, text, font(13.0, Weight::Regular), palette.secondary, 300.0, 19.5);
        for (galley, words, space) in [(title_text, title, 8.0), (body, text, 20.0)] {
            let (rect, response) = ui.allocate_exact_size(vec2(300.0, galley.size().y), Sense::hover());
            // The question is painted, so a screen reader would otherwise find two buttons and nothing to decide.
            response.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
            paint(ui.painter(), galley, Align2::LEFT_TOP, rect.min);
            ui.add_space(space);
        }
        let mut answer = None;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(action, kind).dialog().show(ui).clicked() {
                answer = Some(true);
            }
            if Button::new(back, ButtonKind::Outline).dialog().show(ui).clicked() {
                answer = Some(false);
            }
        });
        answer
    });
    // Escape and a click outside are a "no".
    shown.inner.or_else(|| shown.should_close().then_some(false))
}

// Decoration

/// Fades in and out while something is being recorded.
pub fn pulse(ui: &Ui, color: Color32) -> Color32 {
    let phase = (ui.input(|i| i.time) * std::f64::consts::PI).sin() as f32;
    color.gamma_multiply(0.7 + 0.3 * phase)
}

/// The logo on its tile, the sign of Echo in the corner of the window.
pub fn logo_tile(ui: &Ui, tile: Rect) {
    let edge = Stroke::new(1.0, theme::LOGO_TILE_EDGE);
    ui.painter().rect(tile, radius::LG, theme::LOGO_TILE, edge, StrokeKind::Inside);
    logo(ui.painter(), tile.center(), tile.width() * 0.56, Color32::WHITE);
}

/// The five bars of the logo, on a grid of 24 by 24.
pub fn logo(painter: &Painter, center: Pos2, size: f32, color: Color32) {
    const BARS: [(f32, f32, f32); 5] =
        [(4.5, 9.2, 5.6), (8.2, 7.0, 10.0), (11.9, 5.5, 13.0), (15.6, 7.0, 10.0), (19.3, 9.2, 5.6)];
    let scale = size / 24.0;
    let origin = center - Vec2::splat(size / 2.0);
    for (x, y, height) in BARS {
        let bar = Rect::from_min_size(origin + vec2(x, y) * scale, vec2(2.2, height) * scale);
        painter.rect_filled(bar, bar.width() / 2.0, color);
    }
}

/// A dashed outline with round corners.
pub fn dashed_rect(painter: &Painter, rect: Rect, corner: f32, stroke: Stroke) {
    let mut points = Vec::new();
    let quarter = std::f32::consts::FRAC_PI_2;
    let corners = [
        (rect.right_top() + vec2(-corner, corner), -quarter),
        (rect.right_bottom() + vec2(-corner, -corner), 0.0),
        (rect.left_bottom() + vec2(corner, -corner), quarter),
        (rect.left_top() + vec2(corner, corner), 2.0 * quarter),
    ];
    for (center, start) in corners {
        points.extend((0..=8).map(|step| center + Vec2::angled(start + quarter * step as f32 / 8.0) * corner));
    }
    points.push(points[0]);
    painter.extend(Shape::dashed_line(&points, stroke, 6.0, 5.0));
}

/// A small label in a rounded box. Returns the box.
pub fn badge(ui: &Ui, left_center: Pos2, text: &str, size: f32, fill: Color32) -> Rect {
    let galley = line(ui, text, font(size, Weight::Regular), colors(ui).secondary, 200.0);
    let rect = Align2::LEFT_CENTER.anchor_size(left_center, galley.size() + vec2(16.0, 6.0));
    ui.painter().rect_filled(rect, radius::SM, fill);
    paint(ui.painter(), galley, Align2::CENTER_CENTER, rect.center());
    rect
}

/// A heading of a sidebar section with a small arrow, which folds the section.
pub fn section_title(ui: &Ui, left_center: Pos2, text: &str, open: bool) -> Response {
    let palette = colors(ui);
    let galley = spaced_line(ui, text, font(13.0, Weight::Semibold), palette.secondary, 200.0, 0.3);
    let rect = paint(ui.painter(), galley, Align2::LEFT_CENTER, left_center);
    let turned = ui.ctx().animate_bool_with_time(ui.scope_id().with(("section", text)), open, FAST);
    let glyph = if turned > 0.5 { icons::CARET_DOWN } else { icons::CARET_RIGHT };
    let arrow = pos2(rect.right() + 10.0, left_center.y);
    icon(ui.painter(), arrow, glyph, 12.0, IconStyle::Bold, palette.secondary);
    clickable(ui, rect.union(Rect::from_center_size(arrow, Vec2::splat(12.0))).expand(4.0), ("title", text), text)
}
