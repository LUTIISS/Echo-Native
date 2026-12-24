//! A file that is being transcribed: progress on the left, the text as it appears on the right.

use echo_core::text;
use egui::{Align2, Color32, Mesh, Rect, ScrollArea, Shape, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::{Action, Dialog, EchoApp, Session, Status};
use crate::drop_zone;
use crate::i18n::Language;
use crate::theme::{IconStyle, RECORDING, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, icon, paint, paragraph};

const PANEL: f32 = 280.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui, id: &str) {
    let area = ui.max_rect();
    let (left, right) = area.split_left_right_at_x(area.left() + PANEL);
    let Some(session) = app.session(id) else { return };
    let action = match &session.status {
        Status::Failed(message) => failed(app, ui, area, session, message),
        _ => {
            let action = progress(app, ui, left, session);
            live_text(app, ui, right, session);
            action
        }
    };
    if let Some(action) = action {
        app.act(action);
    }
}

fn progress(app: &EchoApp, ui: &mut Ui, panel: Rect, session: &Session) -> Option<Action> {
    let t = app.t();
    let palette = colors(ui);
    gradient(ui, panel, palette.surface, palette.background);
    let queued = session.status == Status::Queued;
    let width = panel.width() - 64.0;

    let name = widgets::centered(ui, &session.name, font(20.0, Weight::Semibold), palette.foreground, width, 24.0);
    let name_height = name.size().y.min(48.0);
    let badge_height = if session.language.is_some() { 36.0 } else { 0.0 };
    let total = 140.0 + 16.0 + name_height + 16.0 + 26.0 + badge_height + 24.0 + 30.0;
    let x = panel.center().x;
    let mut y = panel.center().y - total / 2.0;

    let tile = Rect::from_min_size(pos2(x - 100.0, y), vec2(200.0, 140.0));
    ui.painter().rect_filled(tile, radius::XL, palette.highlight);
    let faded = palette.foreground.gamma_multiply(0.5);
    if queued {
        icon(ui.painter(), tile.center(), icons::HOURGLASS, 40.0, IconStyle::Bold, faded);
    } else {
        widgets::logo(ui.painter(), tile.center(), 40.0, faded);
    }
    y = tile.bottom() + 16.0;
    // Two lines are enough to recognize a file.
    let clip = Rect::from_min_size(pos2(panel.left(), y), vec2(panel.width(), name_height));
    paint(&ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())), name, Align2::CENTER_TOP, pos2(x, y));
    y += name_height + 16.0;

    let small = font(12.0, Weight::Regular);
    if queued {
        let text = widgets::line(ui, &t.waiting_in_queue, font(15.0, Weight::Regular), palette.secondary, width);
        paint(ui.painter(), text, Align2::CENTER_CENTER, pos2(x, y + 10.0));
    } else {
        let known = session.fraction > 0.0;
        let bar = Rect::from_min_size(pos2(x - width / 2.0, y), vec2(width, 4.0));
        widgets::progress(ui, bar, known.then_some(session.fraction));
        let label = widgets::line(ui, &how_far(session, app.language), small.clone(), palette.secondary, width);
        paint(ui.painter(), label, Align2::CENTER_CENTER, pos2(x, y + 18.0));
    }
    y += 26.0;
    if let Some(language) = &session.language {
        y += 12.0;
        let size = widgets::line(ui, language, small, palette.secondary, 200.0).size().x + 16.0;
        widgets::badge(ui, pos2(x - size / 2.0, y + 12.0), language, 12.0, palette.surface);
        y += 24.0;
    }
    y += 24.0;
    let cancel = Rect::from_center_size(pos2(x, y + 15.0), vec2(86.0, 30.0));
    let clicked = Button::new(&t.cancel, ButtonKind::Quiet).show_in(ui, cancel).clicked();
    clicked.then(|| Action::Ask(Dialog::CancelSession(session.id.clone())))
}

/// How far the work on a file has come, in the words of the language: "42% — ~1 мин 35 с осталось".
pub fn how_far(session: &Session, language: Language) -> String {
    let t = language.strings();
    match session.eta.filter(|eta| *eta > 0) {
        _ if session.fraction <= 0.0 => t.preparing.clone(),
        Some(eta) => format!("{:.0}% — ~{} {}", session.fraction * 100.0, language.length(eta as f64), t.remaining),
        None => format!("{:.0}%", session.fraction * 100.0),
    }
}

/// From one color at the top to another at the bottom.
fn gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    for (corner, color) in
        [(rect.left_top(), top), (rect.right_top(), top), (rect.right_bottom(), bottom), (rect.left_bottom(), bottom)]
    {
        mesh.colored_vertex(corner, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(mesh));
}

fn live_text(app: &EchoApp, ui: &mut Ui, area: Rect, session: &Session) {
    let t = app.t();
    let palette = colors(ui);
    if session.live.is_empty() {
        let queued = session.status == Status::Queued;
        let (title, text) =
            if queued { (&t.queued_status, &t.queued_hint) } else { (&t.transcribing, &t.transcribing_hint) };
        drop_zone::message(ui, area, title, text);
        return;
    }
    widgets::inside(ui, area, "live", |ui| {
        ScrollArea::vertical().stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
            ui.add_space(24.0);
            for segment in &session.live {
                let width = area.width() - 48.0 - 60.0;
                let text = paragraph(ui, &segment.text, font(15.0, Weight::Regular), palette.foreground, width, 24.0);
                let row = crate::app::strip(ui, text.size().y + 16.0);
                if !ui.is_rect_visible(row) {
                    continue;
                }
                let left = row.left() + 24.0;
                let time = text::timestamp(segment.start_time);
                let time = widgets::line(ui, &time, mono(12.0, Weight::Regular), palette.secondary, 56.0);
                paint(ui.painter(), time, Align2::LEFT_CENTER, pos2(left, row.top() + 19.5));
                paint(ui.painter(), text, Align2::LEFT_TOP, pos2(left + 60.0, row.top() + 8.0));
            }
            let row = crate::app::strip(ui, 40.0);
            widgets::waiting_dots(ui, pos2(row.left() + 86.0, row.top() + 14.0));
        });
    });
}

fn failed(app: &EchoApp, ui: &mut Ui, area: Rect, session: &Session, message: &str) -> Option<Action> {
    let t = app.t();
    let palette = colors(ui);
    let width = (area.width() - 64.0).min(560.0);
    let message_text = paragraph(ui, message, mono(12.0, Weight::Regular), palette.secondary, width - 24.0, 16.0);
    let height = (message_text.size().y + 24.0).min(200.0);
    let small = font(14.0, Weight::Regular);
    let hint = widgets::centered(ui, &t.failed_hint, small, palette.secondary, width.min(440.0), 20.0);
    let x = area.center().x;
    let mut y = area.center().y - (54.0 + 34.0 + hint.size().y + 18.0 + height + 16.0 + 36.0) / 2.0;

    let warning = pos2(x, y + 20.0);
    icon(ui.painter(), warning, icons::WARNING_CIRCLE, 40.0, IconStyle::Light, RECORDING);
    y += 54.0;
    let name = widgets::line(ui, &session.name, font(20.0, Weight::Semibold), palette.foreground, area.width() - 64.0);
    paint(ui.painter(), name, Align2::CENTER_TOP, pos2(x, y));
    y = paint(ui.painter(), hint, Align2::CENTER_TOP, pos2(x, y + 34.0)).bottom() + 18.0;

    let details = Rect::from_min_size(pos2(x - width / 2.0, y), vec2(width, height));
    ui.painter().rect(details, radius::LG, palette.card, Stroke::new(1.0, palette.border), egui::StrokeKind::Inside);
    widgets::inside(ui, details.shrink(12.0), "error", |ui| {
        // The reason is at the end of what a program says, so a long text opens there.
        ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            ui.add(egui::Label::new(message_text).selectable(true));
        });
    });
    y += height + 16.0;

    let mut action = None;
    let copied = egui::Id::unique(("copied error", &session.id));
    let now = ui.input(|input| input.time);
    let is_copied = ui.data(|data| data.get_temp::<f64>(copied)).is_some_and(|since| now - since < 1.5);
    let row = Rect::from_min_size(pos2(details.left(), y), vec2(width, 36.0));
    widgets::inside(ui, row, "failed buttons", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            if Button::new(&t.try_again, ButtonKind::Primary).show(ui).clicked() {
                action = Some(Action::Retry(session.id.clone()));
            }
            if Button::new(&t.choose_another_file, ButtonKind::Outline).show(ui).clicked() {
                action = Some(Action::PickFiles);
            }
            if Button::new(if is_copied { &t.copied } else { &t.copy }, ButtonKind::Quiet).show(ui).clicked() {
                ui.ctx().copy_text(message.to_owned());
                ui.data_mut(|data| data.insert_temp(copied, now));
                ui.ctx().request_repaint_after_secs(1.6);
            }
        });
    });
    action
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use echo_core::queue::Source;
    use echo_core::transcribe::Cancel;

    use super::*;

    #[test]
    fn the_time_left_is_said_in_the_words_of_the_language() {
        let mut session = Session {
            id: "1".into(),
            name: "Lecture.wav".into(),
            source: Source::File(PathBuf::from("Lecture.wav")),
            status: Status::Processing,
            fraction: 0.0,
            eta: Some(95),
            language: None,
            live: Vec::new(),
            cancel: Cancel::default(),
            entry: None,
        };
        assert_eq!(how_far(&session, Language::Russian), "Подготовка...");
        session.fraction = 0.42;
        assert_eq!(how_far(&session, Language::Russian), "42% — ~1 мин 35 с осталось");
        assert_eq!(how_far(&session, Language::English), "42% — ~1 min 35 s remaining");
        session.eta = None;
        assert_eq!(how_far(&session, Language::English), "42%");
    }
}
