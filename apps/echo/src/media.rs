//! "Медиа", the place for files: a new one is dropped or chosen here, and those that are being turned into text
//! stand under it with how far they are and what can be done about them.

use egui::{Align2, Rect, ScrollArea, Ui, Vec2, pos2, vec2};

use crate::app::{Action, Dialog, EchoApp, Session, Status, View, strip};
use crate::i18n::Language;
use crate::theme::{Weight, colors, font, icons, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, line, paint, row_icon_button};
use crate::{drop_zone, processing, sidebar};

const PAD: f32 = 16.0;
const HEAD: f32 = 40.0;
const ROW: f32 = 60.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    if app.sessions.is_empty() {
        return drop_zone::show(app, ui);
    }
    let area = ui.max_rect();
    let files = HEAD + ROW * app.sessions.len() as f32 + PAD;
    // The model is offered inside the place for new files, and that takes more room than the words about dropping one.
    let least = if app.tools.is_ready() && app.download.is_none() { 280.0 } else { 440.0 };
    let zone = (area.height() - files).max(least);
    ScrollArea::vertical().id_salt("media").auto_shrink(false).show(ui, |ui| {
        let place = strip(ui, zone);
        widgets::inside(ui, place, "new", |ui| drop_zone::show(app, ui));
        self::files(app, ui);
    });
}

/// One file in work: what the window showed for it before there were modes, with a way back to all of them.
pub fn one(app: &mut EchoApp, ui: &mut Ui, id: &str) {
    let area = ui.max_rect();
    processing::show(app, ui, id);
    let t = app.t();
    let back = Button::new(&t.all_files, ButtonKind::Quiet).small().icon(icons::CARET_LEFT);
    let place = Rect::from_min_size(area.min + vec2(12.0, 12.0), vec2(0.0, 28.0));
    let shown = widgets::inside(ui, place.with_max_x(area.right()), "back", |ui| back.show(ui));
    if shown.clicked() {
        app.act(Action::Show(View::Media));
    }
}

fn files(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let head = strip(ui, HEAD);
    let title = format!("{} ({})", t.in_work, app.sessions.len());
    let title = line(ui, &title, font(13.0, Weight::Semibold), palette.secondary, head.width() - 2.0 * PAD);
    let place =
        paint(ui.painter(), title.clone(), Align2::LEFT_CENTER, pos2(head.left() + PAD + 12.0, head.center().y));
    widgets::read_aloud(ui, place, "in work", title.text());
    let mut actions = Vec::new();
    for session in &app.sessions {
        actions.extend(file(ui, session, app.language));
    }
    app.actions.append(&mut actions);
    ui.add_space(PAD);
}

/// What can be said in a few words about a file in work.
fn state(session: &Session, language: Language) -> String {
    let t = language.strings();
    match session.status {
        Status::Queued => t.queued.clone(),
        Status::Processing => processing::how_far(session, language),
        Status::Failed(_) => t.failed.clone(),
    }
}

fn file(ui: &mut Ui, session: &Session, language: Language) -> Option<Action> {
    let t = language.strings();
    let palette = colors(ui);
    let row = strip(ui, ROW).shrink2(vec2(PAD, 2.0));
    let response = clickable(ui, row, ("file", &session.id), &session.name);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(row, radius::LG, palette.surface);
    }
    let tile = Rect::from_center_size(pos2(row.left() + 12.0 + 18.0, row.center().y), Vec2::splat(36.0));
    ui.painter().rect_filled(tile, radius::MD, palette.card);
    sidebar::session_sign(ui, session, tile.center(), 16.0);

    let mut action = None;
    // From the right edge inwards: the way out, and before it another try for a file that has failed.
    let cancel = Rect::from_center_size(pos2(row.right() - 12.0 - 12.0, row.center().y), Vec2::splat(24.0));
    if row_icon_button(ui, cancel, &session.id, icons::X, 12.0, &t.cancel).clicked() {
        action = Some(Action::Ask(Dialog::CancelSession(session.id.clone())));
    }
    let mut right = cancel.left() - 12.0;
    if matches!(session.status, Status::Failed(_)) {
        let again = Rect::from_min_max(pos2(right - 220.0, row.top()), pos2(right, row.bottom()));
        let shown = widgets::inside(ui, again, ("again", &session.id), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Button::new(&t.try_again, ButtonKind::Outline).small().show(ui)
            })
            .inner
        });
        if shown.clicked() {
            action = Some(Action::Retry(session.id.clone()));
        }
        right = shown.rect.left() - 12.0;
    }

    let left = tile.right() + 12.0;
    let name = line(ui, &session.name, font(14.0, Weight::Semibold), palette.foreground, right - left);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, row.center().y - 9.0));
    let y = row.center().y + 11.0;
    let mut words_left = left;
    if session.status == Status::Processing {
        let bar = Rect::from_min_size(pos2(left, y - 1.5), vec2((right - left).min(180.0), 3.0));
        widgets::progress(ui, bar, (session.fraction > 0.0).then_some(session.fraction));
        words_left = bar.right() + 10.0;
    }
    let color = if matches!(session.status, Status::Failed(_)) { palette.destructive_text } else { palette.secondary };
    let said = state(session, language);
    let words = line(ui, &said, font(12.0, Weight::Regular), color, right - words_left);
    paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(words_left, y));
    // Painted words are silent. A screen reader hears them after the name of the file.
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(said));
    if action.is_none() && response.clicked() {
        action = Some(Action::Show(View::Session(session.id.clone())));
    }
    action
}
