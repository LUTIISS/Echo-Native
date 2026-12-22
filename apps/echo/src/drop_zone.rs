//! The start screen: drop a file or choose one.

use egui::{Align2, Color32, Rect, Stroke, Ui, pos2, vec2};

use crate::app::{Action, EchoApp};
use crate::theme::{IconStyle, Weight, colors, font, icons, radius};
use crate::widgets::{self, centered, clickable, icon, line, paint};

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect().shrink(16.0);
    let response = clickable(ui, area, "drop zone", &t.drop_title);
    let state = widgets::feedback(ui, &response);
    let fill = widgets::blend(Color32::TRANSPARENT, palette.surface, state.hover * 0.35);
    ui.painter().rect_filled(area, radius::XL, fill);
    let border = widgets::blend(palette.border, palette.border_strong, state.hover);
    widgets::dashed_rect(ui.painter(), area.shrink(1.0), f32::from(radius::XL), Stroke::new(2.0, border));

    let center = area.center();
    icon(ui.painter(), center - vec2(0.0, 36.0), icons::ARROW_DOWN, 40.0, IconStyle::Light, palette.secondary);
    let title = line(ui, &t.drop_title, font(20.0, Weight::Semibold), palette.foreground, area.width() - 32.0);
    paint(ui.painter(), title, Align2::CENTER_CENTER, center + vec2(0.0, 9.0));
    let hint = centered(ui, &t.drop_subtitle, font(12.0, Weight::Regular), palette.secondary, area.width() - 64.0, 17.0);
    let hint = paint(ui.painter(), hint, Align2::CENTER_TOP, center + vec2(0.0, 34.0));
    if let Some(missing) = app.missing_tools() {
        let missing = centered(ui, &missing, font(12.0, Weight::Medium), palette.destructive_text, area.width() - 64.0, 17.0);
        paint(ui.painter(), missing, Align2::CENTER_TOP, pos2(center.x, hint.bottom() + 14.0));
    }
    if response.clicked() {
        app.act(Action::PickFiles);
    }
}

/// Covers the window while files hover over it.
pub fn overlay(ui: &Ui, title: &str) {
    let palette = colors(ui);
    let window = ui.ctx().content_rect();
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop overlay"));
    let painter = ui.ctx().layer_painter(layer);
    painter.rect_filled(window, 0, palette.background.gamma_multiply(0.85));
    let center = window.center();
    icon(&painter, center - vec2(0.0, 24.0), icons::ARROW_DOWN, 48.0, IconStyle::Light, palette.foreground);
    let title = line(ui, title, font(20.0, Weight::Semibold), palette.foreground, window.width());
    paint(&painter, title, Align2::CENTER_CENTER, center + vec2(0.0, 26.0));
}

/// A message in the middle of an area, with an optional explanation under it. Returns the lower edge of the text.
pub fn message(ui: &Ui, area: Rect, title: &str, text: &str) -> f32 {
    let palette = colors(ui);
    let width = (area.width() - 48.0).min(360.0);
    let title = centered(ui, title, font(20.0, Weight::Semibold), palette.foreground, width, 26.0);
    let text = centered(ui, text, font(15.0, Weight::Regular), palette.secondary, width, 22.0);
    let top = area.center().y - (title.size().y + text.size().y + 12.0) / 2.0;
    let title = paint(ui.painter(), title, Align2::CENTER_TOP, pos2(area.center().x, top));
    paint(ui.painter(), text, Align2::CENTER_TOP, pos2(area.center().x, title.bottom() + 12.0)).bottom()
}
