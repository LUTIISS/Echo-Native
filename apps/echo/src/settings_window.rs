//! The settings window, laid over the content.

use echo_core::settings::Navigation;
use egui::{Align2, Color32, Frame, Id, Modal, Rect, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::ai_settings;
use crate::app::{Action, EchoApp, strip};
use crate::bar::Hiding;
use crate::hotkey::Key;
use crate::i18n::{Language, SPOKEN, fill};
use crate::theme::{Weight, colors, font, icons, mono, radius};
use crate::tour;
use crate::widgets::{self, Button, ButtonKind, clickable, icon_button, line, paint, paragraph};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    /// The keys that work while another program is in front.
    Keys,
    /// Dictation into any program: its switch, its gesture, and how the text is put in.
    Dictation,
    Ai,
    Storage,
    System,
    About,
}

const SIZE: Vec2 = vec2(720.0, 560.0);

pub fn show(app: &mut EchoApp, ui: &Ui) {
    let Some(section) = app.settings_section else { return };
    let palette = colors(ui);
    let id = Id::unique("settings");
    let frame = Frame::new()
        .fill(palette.canvas)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(radius::XL)
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(128) });
    let area = Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 60.0));
    let modal = Modal::new(id).area(area).frame(frame).backdrop_color(Color32::from_black_alpha(153));
    let shown = modal.show(ui.ctx(), |ui| {
        let (window, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
        window_content(app, ui, window, section);
    });
    if shown.should_close() {
        app.act(Action::OpenSettings(None));
    }
}

fn window_content(app: &mut EchoApp, ui: &mut Ui, window: Rect, section: Section) {
    let t = app.t();
    let palette = colors(ui);
    let title_bar = window.with_max_y(window.top() + 49.0);
    let title = line(ui, &t.settings_title, font(15.0, Weight::Semibold), palette.foreground, 400.0);
    paint(ui.painter(), title, Align2::CENTER_CENTER, title_bar.center());
    let close = Rect::from_center_size(pos2(title_bar.right() - 28.0, title_bar.center().y), Vec2::splat(24.0));
    if icon_button(ui, close, icons::X, 14.0, &t.close).clicked() {
        app.act(Action::OpenSettings(None));
    }
    ui.painter().hline(window.x_range(), title_bar.bottom(), Stroke::new(1.0, palette.border));

    let body = window.with_min_y(title_bar.bottom() + 0.5);
    let (menu, content) = body.split_left_right_at_x(body.left() + 170.0);
    let corner = egui::CornerRadius { sw: radius::XL, ..egui::CornerRadius::ZERO };
    ui.painter().rect_filled(menu, corner, palette.chrome);
    ui.painter().vline(menu.right(), menu.y_range(), Stroke::new(1.0, palette.border));
    let sections = [
        (Section::General, &t.general_section),
        (Section::Keys, &t.keys_section),
        (Section::Dictation, &t.mode_dictation),
        (Section::Ai, &t.ai_section),
        (Section::Storage, &t.storage_section),
        (Section::System, &t.system_section),
        (Section::About, &t.about_section),
    ];
    for (index, (target, label)) in sections.into_iter().enumerate() {
        let row = Rect::from_min_size(menu.min + vec2(0.0, 12.0 + 36.0 * index as f32), vec2(menu.width(), 36.0));
        let response = clickable(ui, row, ("section", label), label);
        let active = target == section;
        if active || response.hovered() {
            ui.painter().rect_filled(row, 0, if active { palette.highlight } else { palette.surface });
        }
        let (weight, color) =
            if active { (Weight::Semibold, palette.foreground) } else { (Weight::Regular, palette.secondary) };
        let label = line(ui, label, font(13.0, weight), color, row.width() - 40.0);
        paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left() + 20.0, row.center().y));
        if response.clicked() {
            app.act(Action::OpenSettings(Some(target)));
        }
    }

    let content = content.shrink(16.0);
    widgets::inside(ui, content, "section", |ui| {
        let heading = sections.iter().find(|(target, _)| *target == section).map_or("", |(_, label)| label.as_str());
        heading_row(ui, heading);
        match section {
            Section::General => general(app, ui),
            Section::Keys => keys(app, ui),
            Section::Dictation => crate::dictation::screen::settings(app, ui),
            Section::Ai => ai_settings::show(app, ui),
            Section::Storage => storage(app, ui),
            Section::System => system(app, ui),
            Section::About => about(app, ui),
        }
    });
}

/// Returns where the words stand.
fn heading_row(ui: &mut Ui, text: &str) -> Rect {
    let row = strip(ui, 26.0);
    let text = line(ui, text, font(13.0, Weight::Semibold), colors(ui).foreground, row.width());
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(row.left() + 4.0, row.top() + 8.0))
}

/// A card with one row per entry. `row` draws the right side of a row, and gets its place.
pub fn card(ui: &mut Ui, labels: &[&str], mut row: impl FnMut(&mut Ui, usize, Rect)) {
    const ROW: f32 = 50.0;
    let palette = colors(ui);
    let card = strip(ui, ROW * labels.len() as f32 + 8.0);
    ui.painter().rect_filled(card, radius::LG, palette.card);
    for (index, label) in labels.iter().enumerate() {
        let place =
            Rect::from_min_size(card.min + vec2(16.0, 4.0 + ROW * index as f32), vec2(card.width() - 32.0, ROW));
        if index > 0 {
            ui.painter().hline(place.x_range(), place.top(), Stroke::new(1.0, palette.card_divider));
        }
        let name = line(ui, label, font(15.0, Weight::Regular), palette.foreground, place.width() - 210.0);
        let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(place.left(), place.center().y));
        // What the control at the right end is for. Painted alone, it would be silent for a screen reader.
        widgets::read_aloud(ui, name, ("setting", index), label);
        row(ui, index, place);
    }
    ui.add_space(10.0);
}

fn value(ui: &Ui, place: Rect, text: &str, color: Color32) {
    let text = line(ui, text, font(15.0, Weight::Regular), color, 230.0);
    paint(ui.painter(), text, Align2::RIGHT_CENTER, pos2(place.right(), place.center().y));
}

pub fn field(place: Rect) -> Rect {
    Rect::from_min_max(
        pos2(place.right() - 200.0, place.center().y - 16.0),
        pos2(place.right(), place.center().y + 16.0),
    )
}

fn general(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let languages: Vec<_> =
        Language::ALL.iter().map(|(language, _, name)| (*language, (*name).to_owned(), None)).collect();
    let mut spoken = vec![(None, t.auto_detect.clone(), None)];
    spoken.extend(SPOKEN.iter().map(|(code, name)| (Some((*code).to_owned()), (*name).to_owned(), None)));
    card(ui, &[&t.interface_language, &t.transcription_language, &t.navigation], |ui, index, place| {
        if index == 0 {
            if let Some(language) = widgets::combo(ui, field(place), "interface language", &app.language, &languages) {
                app.language = language;
                app.settings.ui_language = Some(language.code().to_owned());
                app.act(Action::SaveSettings);
            }
        } else if index == 1 {
            if let Some(code) = widgets::combo(ui, field(place), "spoken language", &app.settings.language, &spoken) {
                app.settings.language = code;
                app.act(Action::SaveSettings);
            }
        } else {
            // Where the modes of the window are chosen: in a rail on the left, or in a bar across the top.
            let is_left = app.settings.navigation == Navigation::Left;
            if let Some(left) = either(ui, field(place), is_left, &t.navigation_left, &t.navigation_top) {
                app.settings.navigation = if left { Navigation::Left } else { Navigation::Top };
                app.act(Action::SaveSettings);
            }
        }
    });
    shared_screen(app, ui);
}

/// The keys that work while another program is in front: one switch for all of them, what each of them does, and
/// in words which of them another program holds.
fn keys(app: &mut EchoApp, ui: &mut Ui) {
    const ROW: f32 = 44.0;
    let t = app.t();
    let palette = colors(ui);
    card(ui, &[&t.keys_anywhere], |ui, _, place| {
        let end = pos2(place.right(), place.center().y);
        if let Some(on) = widgets::switch(ui, end, "global keys", &t.keys_anywhere, app.settings.global_keys) {
            app.settings.global_keys = on;
            app.act(Action::SaveSettings);
        }
    });
    let does = [&t.key_hint, &t.key_record, &t.key_microphone, &t.key_bar, &t.key_dictation];
    let list = strip(ui, ROW * does.len() as f32 + 8.0);
    ui.painter().rect_filled(list, radius::LG, palette.card);
    for (index, (key, does)) in Key::ALL.into_iter().zip(does).enumerate() {
        let place =
            Rect::from_min_size(list.min + vec2(16.0, 4.0 + ROW * index as f32), vec2(list.width() - 32.0, ROW));
        if index > 0 {
            ui.painter().hline(place.x_range(), place.top(), Stroke::new(1.0, palette.card_divider));
        }
        // A key that does nothing right now is there, and quiet.
        let color = if app.keys.works(key) { palette.foreground } else { palette.secondary };
        let name = line(ui, &key.name(), mono(13.0, Weight::Medium), color, 150.0);
        let name = paint(ui.painter(), name, Align2::RIGHT_CENTER, pos2(place.right(), place.center().y));
        let room = name.left() - 16.0 - place.left();
        let words = line(ui, does, font(15.0, Weight::Regular), color, room);
        paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(place.left(), place.center().y));
        // Both are painted. Whoever listens hears them as one: what the key does, and what to press.
        let said = fill(&t.named_value, &[("name", does), ("value", &key.name())]);
        widgets::read_aloud(ui, place, ("key", index), &said);
    }
    ui.add_space(10.0);
    for (index, key) in app.keys.taken.iter().enumerate() {
        let note = fill(&t.key_taken, &[("key", &key.name())]);
        let words =
            paragraph(ui, &note, font(12.0, Weight::Regular), palette.secondary, ui.available_width() - 8.0, 17.0);
        let row = strip(ui, words.size().y + 4.0);
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, pos2(row.left() + 4.0, row.top()));
        widgets::read_aloud(ui, place, ("taken", index), &note);
    }
}

/// What Echo asks of the system while a screen is shared: to leave out the control bar of a call, and the window
/// of Echo. Where the system shows them anyway, there is only the switch for the bar, off until the user says
/// otherwise, and a note about what the others see.
fn shared_screen(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let is_kept = app.hiding == Hiding::Kept;
    ui.add_space(6.0);
    // The name of the section is also in the list on the left. This one is nowhere else, so it is said.
    let heading = heading_row(ui, &t.screen_sharing);
    widgets::read_aloud(ui, heading, "shared screen", &t.screen_sharing);
    // The window of Echo is a setting of its own only where asking for it does something.
    let rows = [t.hide_bar.as_str(), &t.hide_window];
    card(ui, &rows[..if is_kept { 2 } else { 1 }], |ui, index, place| {
        let end = pos2(place.right(), place.center().y);
        if index == 0 {
            if let Some(on) = widgets::switch(ui, end, "hide bar", &t.hide_bar, app.hides_bar()) {
                app.settings.bar.hidden = Some(on);
                app.act(Action::SaveSettings);
            }
        } else if let Some(on) = widgets::switch(ui, end, "hide window", &t.hide_window, app.settings.hide_window) {
            app.settings.hide_window = on;
            app.act(Action::SaveSettings);
        }
    });
    if !is_kept {
        let note = &t.bar_shown_anyway;
        let words =
            paragraph(ui, note, font(12.0, Weight::Regular), colors(ui).secondary, ui.available_width() - 8.0, 17.0);
        let row = strip(ui, words.size().y);
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, row.min + vec2(4.0, 0.0));
        widgets::read_aloud(ui, place, "shown anyway", note);
    }
}

fn storage(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let place = strip(ui, 152.0);
    ui.painter().rect_filled(place, radius::LG, palette.card);
    let inner = place.shrink2(vec2(16.0, 12.0));
    let label = line(ui, &t.transcripts_and_media, font(15.0, Weight::Regular), palette.foreground, inner.width());
    paint(ui.painter(), label, Align2::LEFT_CENTER, inner.min + vec2(0.0, 12.0));
    let path = app.library.root().to_string_lossy().into_owned();
    let path = line(ui, &path, mono(12.0, Weight::Regular), palette.secondary, inner.width());
    paint(ui.painter(), path, Align2::LEFT_CENTER, inner.min + vec2(0.0, 33.0));
    let buttons = Rect::from_min_size(inner.min + vec2(0.0, 48.0), vec2(inner.width(), 28.0));
    widgets::inside(ui, buttons, "storage", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(&t.reveal_in_file_manager, ButtonKind::Outline).small().show(ui).clicked() {
                app.act(Action::Reveal(app.library.root().to_owned()));
            }
            // A running call belongs to the library in which it was begun.
            let change = Button::new(&t.change, ButtonKind::Outline).small().enabled(app.call.is_none());
            if change.show(ui).clicked() {
                app.act(Action::ChooseLibrary);
            }
        });
    });
    ui.painter().hline(inner.x_range(), inner.top() + 88.0, Stroke::new(1.0, palette.card_divider));
    let row = Rect::from_min_size(inner.min + vec2(0.0, 92.0), vec2(inner.width(), 36.0));
    let label = line(ui, &t.storage_used, font(15.0, Weight::Regular), palette.foreground, 300.0);
    paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left(), row.center().y));
    value(ui, row, &app.library_size.map_or_else(|| "…".into(), size), palette.secondary);
}

fn system(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let name = |path: &Option<std::path::PathBuf>| {
        path.as_ref().and_then(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned())
    };
    let found = |path: &Option<std::path::PathBuf>| path.as_ref().map(|_| t.found.clone());
    let tools = &app.tools;
    let state =
        [found(&tools.ffmpeg), found(&tools.whisper), found(&tools.live), name(&tools.model), found(&tools.vad)].map(
            |value| match value {
                Some(value) => (value, palette.secondary),
                None => (t.not_found.clone(), palette.destructive_text),
            },
        );
    let labels = [&t.acceleration_mode, "ffmpeg", "whisper-cli", "whisper-live", &t.model, &t.speech_detection];
    card(ui, &labels, |ui, index, place| {
        if let Some((text, color)) = index.checked_sub(1).map(|index| &state[index]) {
            return value(ui, place, text, *color);
        }
        let switch = Rect::from_min_max(
            pos2(place.right() - 120.0, place.center().y - 14.0),
            pos2(place.right(), place.center().y + 14.0),
        );
        if let Some(gpu) = either(ui, switch, app.settings.use_gpu, &t.acceleration_gpu, &t.acceleration_cpu) {
            app.settings.use_gpu = gpu;
            app.act(Action::SaveSettings);
        }
    });
}

/// Two choices side by side. `true` is the left one.
fn either(ui: &Ui, rect: Rect, current: bool, left: &str, right: &str) -> Option<bool> {
    let palette = colors(ui);
    ui.painter().rect_stroke(rect, radius::MD, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
    let (first, second) = rect.split_left_right_at_fraction(0.5);
    let mut chosen = None;
    for (place, label, value) in [(first, left, true), (second, right, false)] {
        let response = clickable(ui, place, ("either", label), label);
        let active = value == current;
        if active {
            ui.painter().rect_filled(place.shrink(2.0), radius::SM, palette.foreground);
        }
        let color = if active { palette.background } else { palette.secondary };
        let label = line(ui, label, font(12.0, Weight::Semibold), color, place.width());
        paint(ui.painter(), label, Align2::CENTER_CENTER, place.center());
        if response.clicked() && !active {
            chosen = Some(value);
        }
    }
    chosen
}

fn about(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let values = [env!("CARGO_PKG_VERSION"), "whisper.cpp, ffmpeg, Silero VAD, egui"];
    card(ui, &[&t.version, &t.third_party_software, &t.log_file, &t.steps_title, &t.tour_title], |ui, index, place| {
        if let Some(text) = values.get(index) {
            return value(ui, place, text, palette.secondary);
        }
        let button = Rect::from_min_max(
            pos2(place.right() - 140.0, place.center().y - 14.0),
            pos2(place.right(), place.center().y + 14.0),
        );
        if index == 4 {
            // The tour once more, for whoever has skipped it or wants another look. It lies over the whole
            // window, so it waits until a call is over. The button is there meanwhile, and says why it does nothing.
            let is_free = app.call.is_none() && app.live.is_none();
            let show = Button::new(&t.tour_show, ButtonKind::Outline).small().enabled(is_free).show_in(ui, button);
            let show = if is_free { show } else { widgets::hover_text(show, &t.not_during_call) };
            if show.clicked() {
                app.act(Action::Tour(tour::Step::Begin));
            }
        } else if index == 3 {
            // The first steps once more, for whoever has put them aside too early. They take the whole window and
            // look at the devices, so they wait until a call is over.
            let is_free = app.call.is_none() && app.live.is_none();
            let open = Button::new(&t.steps_open, ButtonKind::Outline).small().enabled(is_free).show_in(ui, button);
            let open = if is_free { open } else { open.on_hover_text(&t.not_during_call) };
            if open.clicked() {
                app.act(Action::ShowSetup);
            }
        } else if Button::new(&t.show_log, ButtonKind::Outline).small().show_in(ui, button).clicked()
            && let Some(file) = crate::logger::file()
        {
            app.act(Action::Reveal(file.to_owned()));
        }
    });
}

fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut amount = bytes as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < UNITS.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{amount:.1} {}", UNITS[unit]) }
}
