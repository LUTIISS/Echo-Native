//! A running call with its text on the left and hints on the right.

use echo_ai::chat::Problem;
use echo_core::{Speaker, text};
use egui::{Align2, Frame, Key, Margin, Modifiers, Rect, ScrollArea, Stroke, Ui, Vec2, pos2, vec2};

use crate::ai;
use crate::app::{Action, EchoApp, strip};
use crate::find::Found;
use crate::hotkey;
use crate::i18n::fill;
use crate::markdown;
use crate::record::{Live, Warning, clock, warning, wave};
use crate::rows;
use crate::settings_window::Section;
use crate::sidebar::{RECORDING, pulse};
use crate::talk::{Hint, Kind, State};
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, icon, icon_button, line, paint, paragraph};

const HEADER: f32 = 64.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let Some(live) = app.live.clone() else { return };
    let area = ui.max_rect();
    let (head, body) = area.split_top_bottom_at_y(area.top() + HEADER);
    header(app, ui, head, &live);
    let palette = colors(ui);
    ui.painter().hline(area.x_range(), head.bottom(), Stroke::new(1.0, palette.border));

    let panel = (area.width() * 0.4).clamp(330.0, 460.0);
    let (left, right) = body.split_left_right_at_x(body.right() - panel);
    let left = match warning(app, &live) {
        Some(warning) => left.with_min_y(banner(app, ui, left, &warning)),
        None => left,
    };
    widgets::inside(ui, left, "live text", |ui| live_text(app, ui));
    ui.painter().rect_filled(right, 0, palette.chrome);
    ui.painter().vline(right.left(), right.y_range(), Stroke::new(1.0, palette.border));
    widgets::inside(ui, right, "hints", |ui| hints(app, ui));
    shortcut(app, ui);
}

/// The same call in a small window above the others: hints, and only the last words.
pub fn mini(app: &mut EchoApp, ui: &mut Ui) {
    let Some(live) = app.live.clone() else { return };
    let palette = colors(ui);
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0, palette.chrome);
    let (head, body) = area.split_top_bottom_at_y(area.top() + 48.0);
    let y = head.center().y;
    recording_clock(ui, pos2(head.left() + 16.0, y), &live, 17.0);
    let mut right = head.right() - 12.0;
    let stop = Rect::from_min_max(pos2(right - 110.0, y - 15.0), pos2(right, y + 15.0));
    if Button::new(&app.t().stop, ButtonKind::Destructive).small().show_in(ui, stop).clicked() {
        app.act(Action::StopRecording);
    }
    right = stop.left() - 8.0;
    let grow = Rect::from_center_size(pos2(right - 14.0, y), Vec2::splat(28.0));
    if icon_button(ui, grow, icons::ARROWS_OUT, 15.0, &app.t().not_on_top).clicked() {
        app.act(Action::SetMini(false));
    }
    ui.painter().hline(area.x_range(), head.bottom(), Stroke::new(1.0, palette.border));
    // Whoever looks only at the small window has to know it too.
    let body = match warning(app, &live).filter(|warning| warning.is_lost) {
        Some(warning) => body.with_min_y(banner(app, ui, body, &warning)),
        None => body,
    };
    widgets::inside(ui, body, "hints", |ui| hints(app, ui));
    shortcut(app, ui);
}

fn shortcut(app: &mut EchoApp, ui: &Ui) {
    let help = egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
    if app.settings_section.is_none() && ui.input_mut(|input| input.consume_shortcut(&help)) {
        app.act(Action::Help(Kind::Now));
    }
}

fn recording_clock(ui: &Ui, left_center: egui::Pos2, live: &Live, size: f32) -> f32 {
    ui.painter().circle_filled(left_center + vec2(5.0, 0.0), 5.0, pulse(ui, RECORDING));
    let time = line(ui, &clock(live.elapsed), mono(size, Weight::Semibold), colors(ui).foreground, 200.0);
    paint(ui.painter(), time, Align2::LEFT_CENTER, left_center + vec2(20.0, 0.0)).right()
}

fn header(app: &mut EchoApp, ui: &Ui, area: Rect, live: &Live) {
    let t = app.t();
    let palette = colors(ui);
    let y = area.center().y;
    // Always as wide as the longest time, so that nothing jumps every second.
    let left = recording_clock(ui, pos2(area.left() + 20.0, y), live, 22.0).max(area.left() + 130.0) + 24.0;
    let stop = Rect::from_min_max(pos2(area.right() - 176.0, y - 18.0), pos2(area.right() - 16.0, y + 18.0));
    if Button::new(&t.stop, ButtonKind::Destructive).show_in(ui, stop).clicked() {
        app.act(Action::StopRecording);
    }
    let small = Rect::from_center_size(pos2(stop.left() - 26.0, y), Vec2::splat(32.0));
    if icon_button(ui, small, icons::PICTURE_IN_PICTURE, 18.0, &t.on_top).clicked() {
        app.act(Action::SetMini(true));
    }
    // Both sides of the call, so that a glance shows that both are heard.
    let width = ((small.left() - 24.0 - left - 24.0) / 2.0).clamp(0.0, 170.0);
    let tracks = [(&t.speaker_others, live.call), (&t.speaker_me, live.microphone)];
    for (index, (name, status)) in tracks.into_iter().enumerate() {
        let place = Rect::from_min_size(pos2(left + (width + 24.0) * index as f32, y - 18.0), vec2(width, 36.0));
        if width < 60.0 {
            break;
        }
        let name = line(ui, name, font(11.0, Weight::Medium), palette.secondary, width);
        paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(place.left(), place.top() + 6.0));
        let color = if status.is_some() { palette.foreground } else { palette.border };
        wave(ui, place.with_min_y(place.top() + 14.0), &live.history[index], color);
    }
}

/// Something needs attention. Returns where the rest can begin.
fn banner(app: &mut EchoApp, ui: &mut Ui, area: Rect, warning: &Warning) -> f32 {
    let palette = colors(ui);
    let width = area.width() - 32.0;
    let text = paragraph(ui, warning.text, font(13.0, Weight::Regular), palette.foreground, width - 24.0, 19.0);
    let height = text.size().y + if warning.is_lost { 20.0 } else { 56.0 };
    let place = Rect::from_min_size(area.min + vec2(16.0, 12.0), vec2(width, height));
    ui.painter().rect_filled(place, radius::LG, RECORDING.gamma_multiply(0.14));
    paint(ui.painter(), text, Align2::LEFT_TOP, place.min + vec2(12.0, 10.0));
    widgets::read_aloud(ui, place, "warning", warning.text);
    if warning.is_lost {
        return place.bottom();
    }
    let button = Rect::from_min_size(pos2(place.left() + 12.0, place.bottom() - 38.0), vec2(200.0, 28.0));
    if Button::new(&app.t().open_system_settings, ButtonKind::Outline).small().show_in(ui, button).clicked() {
        app.act(Action::OpenPrivacySettings);
    }
    place.bottom()
}

fn live_text(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let names = app.speaker_names();
    let area = ui.max_rect();
    let Some(talk) = &app.talk else { return };
    let text = &talk.text;
    let is_empty = text.phrases.is_empty() && text.drafts.iter().all(String::is_empty);
    if is_empty && text.problem.is_none() {
        let center = area.center();
        let message = if text.is_ready { &t.live_listening } else { &t.live_loading };
        if !text.is_ready {
            widgets::spinner(ui, center - vec2(0.0, 34.0), 22.0, palette.secondary);
        }
        let width = (area.width() - 48.0).min(340.0);
        let message = widgets::centered(ui, message, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        paint(ui.painter(), message, Align2::CENTER_TOP, center);
        return;
    }
    let note = match (&text.problem, text.behind) {
        (Some(error), _) => Some(fill(&t.live_failed, &[("error", error)])),
        (None, 0) => None,
        (None, seconds) => Some(fill(&t.live_behind, &[("n", &seconds.to_string())])),
    };
    let width = area.width() - 16.0;
    app.live_rows.measure(ui, &text.phrases, width);
    let rows = &app.live_rows;
    ScrollArea::vertical().id_salt("live text").stick_to_bottom(true).auto_shrink(false).show_viewport(
        ui,
        |ui, viewport| {
            const TOP: f32 = 10.0;
            ui.add_space(TOP);
            let place = strip(ui, rows.height());
            let origin = pos2(place.left() + 4.0, place.top());
            for index in rows.visible(viewport.top() - TOP, viewport.bottom() - TOP) {
                let row = rows.place(index, origin);
                rows::draw(ui, row, &text.phrases, index, names, palette.secondary, Found::default());
            }
            let mut last = text.phrases.last().and_then(|phrase| phrase.speaker);
            for speaker in [Speaker::Others, Speaker::Me] {
                let draft = &text.drafts[speaker as usize];
                if !draft.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        ui.vertical(|ui| rows::draft(ui, draft, speaker, names, last != Some(speaker)));
                    });
                    last = Some(speaker);
                }
            }
            if let Some(note) = &note {
                let note = paragraph(ui, note, font(12.0, Weight::Regular), palette.secondary, width - 32.0, 17.0);
                let row = strip(ui, note.size().y + 16.0);
                paint(ui.painter(), note, Align2::LEFT_TOP, row.min + vec2(16.0, 8.0));
            }
            ui.add_space(16.0);
        },
    );
}

const PAD: f32 = 16.0;

fn hints(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    let service = ai::service(&app.settings);
    let head = strip(ui, 48.0);
    let title = line(ui, &t.hints, font(15.0, Weight::Semibold), palette.foreground, 200.0);
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(head.left() + PAD, head.center().y));

    let problem = app.talk.as_ref().and_then(|talk| talk.problem.clone());
    if service.is_none() || problem.is_some() {
        // Nobody is connected, or not any more.
        let text = problem.map_or_else(|| t.hints_no_ai.clone(), |problem| ai::explain(&problem, service, t));
        let width = (area.width() - 2.0 * PAD).min(300.0);
        let text = widgets::centered(ui, &text, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        let center = area.center();
        icon(ui.painter(), center - vec2(0.0, 58.0), icons::SPARKLE, 28.0, IconStyle::Light, palette.secondary);
        let text = paint(ui.painter(), text, Align2::CENTER_TOP, center - vec2(0.0, 30.0));
        let button = Rect::from_center_size(pos2(center.x, text.bottom() + 34.0), vec2(150.0, 34.0));
        if Button::new(&t.connect_ai, ButtonKind::Raised).show_in(ui, button).clicked() {
            app.act(Action::OpenSettings(Some(Section::Ai)));
        }
        return;
    }
    let auto = app.settings.ai.auto_hints;
    let end = pos2(head.right() - PAD, head.center().y);
    if let Some(on) = widgets::switch(ui, end, "auto hints", &t.auto_hints_hint, auto) {
        app.settings.ai.auto_hints = on;
        app.act(Action::SaveSettings);
    }
    let label = line(ui, &t.auto_hints, font(12.0, Weight::Regular), palette.secondary, 120.0);
    paint(ui.painter(), label, Align2::RIGHT_CENTER, end - vec2(46.0, 0.0));

    const FOOT: f32 = 112.0;
    let list = Rect::from_min_max(pos2(area.left(), head.bottom()), pos2(area.right(), area.bottom() - FOOT));
    let foot = Rect::from_min_max(list.left_bottom(), area.max);
    widgets::inside(ui, list, "list", |ui| hint_list(app, ui));
    ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, palette.border));
    widgets::inside(ui, foot.shrink2(vec2(PAD, 14.0)), "ask", |ui| ask(app, ui));
}

/// The newest hint is always at the same place, at the top, so that the eyes find it without looking for it.
fn hint_list(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let service = ai::service(&app.settings);
    let Some(talk) = &app.talk else { return };
    let visible: Vec<(usize, &Hint)> =
        talk.hints.iter().enumerate().rev().filter(|(_, hint)| hint.is_visible()).collect();
    if visible.is_empty() {
        let area = ui.max_rect();
        let text = if app.settings.ai.auto_hints { &t.hints_empty } else { &t.hints_manual };
        let width = (area.width() - 2.0 * PAD).min(300.0);
        let text = widgets::centered(ui, text, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        paint(ui.painter(), text, Align2::CENTER_CENTER, area.center());
        return;
    }
    let mut actions = Vec::new();
    ScrollArea::vertical().id_salt("hints").auto_shrink(false).show(ui, |ui| {
        for (order, (index, hint)) in visible.into_iter().enumerate() {
            let is_newest = order == 0;
            if order == 1 {
                let row = strip(ui, 30.0);
                let label = line(ui, &t.earlier, font(12.0, Weight::Semibold), palette.secondary, 200.0);
                paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left() + PAD, row.center().y + 3.0));
            }
            let frame = Frame::new().outer_margin(Margin { left: 12, right: 12, top: 0, bottom: 8 });
            let frame = frame.inner_margin(Margin::symmetric(14, 12)).corner_radius(radius::LG);
            let frame = if is_newest {
                frame.fill(palette.canvas).stroke(Stroke::new(1.0, palette.border_strong))
            } else {
                frame.fill(palette.surface.gamma_multiply(0.5))
            };
            let shown = ui.push_id(index, |ui| frame.show(ui, |ui| hint_card(ui, hint, is_newest, service, t))).inner;
            if let Some(action) = shown.inner {
                actions.push(action);
            }
        }
        ui.add_space(8.0);
    });
    app.actions.append(&mut actions);
}

fn hint_card(
    ui: &mut Ui,
    hint: &Hint,
    is_newest: bool,
    service: Option<echo_ai::Service>,
    t: &crate::i18n::Strings,
) -> Option<Action> {
    let palette = colors(ui);
    ui.set_width(ui.available_width());
    let title = match &hint.kind {
        Kind::Heard(question) | Kind::Aside(question) => question,
        Kind::Now => &t.what_to_say,
    };
    let time = line(ui, &text::timestamp(hint.at), mono(11.0, Weight::Regular), palette.secondary, 60.0);
    let time_width = time.size().x + 12.0;
    let width = ui.available_width() - time_width;
    let title = paragraph(ui, title, font(12.0, Weight::Medium), palette.secondary, width, 17.0);
    let row = strip(ui, title.size().y.min(51.0));
    paint(&ui.painter().with_clip_rect(row.intersect(ui.clip_rect())), title, Align2::LEFT_TOP, row.min);
    paint(ui.painter(), time, Align2::RIGHT_TOP, row.right_top() + vec2(0.0, 2.0));
    ui.add_space(6.0);

    let mut action = None;
    if !hint.answer.trim().is_empty() {
        markdown::show(ui, hint.answer.trim(), if is_newest { 15.0 } else { 14.0 });
    }
    match &hint.state {
        State::Writing => {
            let row = strip(ui, 20.0);
            widgets::waiting_dots(ui, pos2(row.left() + 3.0, row.center().y + 2.0));
            let stop = Rect::from_center_size(pos2(row.right() - 10.0, row.center().y), Vec2::splat(20.0));
            if icon_button(ui, stop, icons::STOP, 11.0, &t.stop).clicked() {
                action = Some(Action::StopHint);
            }
        }
        State::Done => {
            let row = strip(ui, 20.0);
            let copy = Rect::from_center_size(pos2(row.right() - 10.0, row.center().y + 4.0), Vec2::splat(22.0));
            if icon_button(ui, copy, icons::COPY, 13.0, &t.copy_hint).clicked() {
                ui.ctx().copy_text(hint.answer.trim().to_owned());
            }
        }
        State::Failed(problem) => {
            ui.add_space(if hint.answer.is_empty() { 0.0 } else { 8.0 });
            let width = ui.available_width();
            let text = ai::explain(problem, service, t);
            let text = paragraph(ui, &text, font(13.0, Weight::Regular), palette.destructive_text, width, 19.0);
            let row = strip(ui, text.size().y + 40.0);
            paint(ui.painter(), text, Align2::LEFT_TOP, row.min);
            let button = Rect::from_min_size(pos2(row.left(), row.bottom() - 30.0), vec2(120.0, 28.0));
            let needs_settings = matches!(problem, Problem::NoModel | Problem::WrongKey(_) | Problem::NoAddress);
            let label = if needs_settings { &t.settings } else { &t.try_again };
            if Button::new(label, ButtonKind::Outline).small().show_in(ui, button).clicked() {
                let settings = Action::OpenSettings(Some(Section::Ai));
                action = Some(if needs_settings { settings } else { Action::Help(hint.kind.clone()) });
            }
        }
    }
    action
}

fn ask(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let area = ui.max_rect();
    let help = area.with_max_y(area.top() + 38.0);
    if Button::new(&t.hint_now, ButtonKind::Primary).icon(icons::SPARKLE).show_in(ui, help).clicked() {
        app.act(Action::Help(Kind::Now));
    }
    if app.shows_hotkey() {
        let color = colors(ui).background.gamma_multiply(0.6);
        let key = line(ui, hotkey::NAME, font(11.0, Weight::Regular), color, 100.0);
        paint(ui.painter(), key, Align2::RIGHT_CENTER, pos2(help.right() - 12.0, help.center().y));
    }
    let field = area.with_min_y(area.bottom() - 38.0);
    let send = Rect::from_center_size(pos2(field.right() - 19.0, field.center().y), Vec2::splat(30.0));
    let Some(talk) = &mut app.talk else { return };
    let typed = widgets::input(ui, field.with_max_x(send.left() - 6.0), "question", &mut talk.question, &t.ask_in_call);
    let enter = typed.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    let clicked = icon_button(ui, send, icons::PAPER_PLANE_RIGHT, 16.0, &t.send).clicked();
    if (enter || clicked) && !talk.question.trim().is_empty() {
        let question = std::mem::take(&mut talk.question);
        app.act(Action::Help(Kind::Aside(question.trim().to_owned())));
        typed.request_focus();
    }
}
