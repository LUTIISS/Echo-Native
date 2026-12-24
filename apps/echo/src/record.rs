//! Recording a call: choosing what to record, and watching that both sides are heard.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use echo_capture::{App, Recorder, TrackStatus};
use echo_core::text;
use egui::{Align2, Color32, Rect, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::{Action, Call, EchoApp};
use crate::call_screen;
use crate::sidebar;
use crate::theme::{RECORDING, Weight, colors, font, mono, radius};
use crate::widgets::{self, Button, ButtonKind, line, paint, paragraph, pulse};

/// What can be recorded right now. Apps come and go, so the list is kept fresh while the screen is open.
#[derive(Default)]
pub struct Sources {
    pub apps: Vec<App>,
    pub microphones: Vec<String>,
    /// Why the last recording did not start.
    pub error: Option<String>,
    /// The system does not let Echo use the microphone.
    pub is_denied: bool,
    loading: Option<Receiver<(Vec<App>, Vec<String>)>>,
    loaded: Option<Instant>,
    /// Tests show a fixed list.
    pub frozen: bool,
}

impl Sources {
    /// Asks again what can be recorded, if the last answer is old. Whoever shows the list calls this.
    pub(crate) fn refresh(&mut self, ui: &Ui) {
        const EVERY: Duration = Duration::from_secs(2);
        if self.frozen {
            return;
        }
        match self.loading.as_ref().map(Receiver::try_recv) {
            Some(Ok((apps, microphones))) => {
                (self.apps, self.microphones) = (apps, microphones);
                (self.loading, self.loaded) = (None, Some(Instant::now()));
            }
            Some(Err(TryRecvError::Disconnected)) => (self.loading, self.loaded) = (None, Some(Instant::now())),
            Some(Err(TryRecvError::Empty)) => {}
            None if self.loaded.is_none_or(|loaded| loaded.elapsed() > EVERY) => {
                let (sender, receiver) = mpsc::channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let apps = echo_capture::apps().unwrap_or_else(|error| {
                        log::warn!("cannot list apps: {error:#}");
                        Vec::new()
                    });
                    let _ = sender.send((apps, echo_capture::microphones()));
                    ctx.request_repaint();
                });
                self.loading = Some(receiver);
            }
            None => {}
        }
        ui.ctx().request_repaint_after(EVERY);
    }
}

/// A running call as the interface sees it.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub elapsed: Duration,
    pub call: Option<TrackStatus>,
    pub microphone: Option<TrackStatus>,
    /// Loudness of the last seconds, oldest first: the call and the microphone.
    pub history: [VecDeque<f32>; 2],
    /// When `history` last grew.
    pub sampled: Duration,
}

impl Live {
    const BARS: usize = 64;

    pub fn update(&mut self, recorder: &Recorder) {
        (self.elapsed, self.call, self.microphone) = (recorder.elapsed(), recorder.call(), recorder.microphone());
        if self.elapsed.saturating_sub(self.sampled) < Duration::from_millis(80) {
            return;
        }
        self.sampled = self.elapsed;
        for (history, status) in self.history.iter_mut().zip([self.call, self.microphone]) {
            history.push_back(status.map_or(0.0, |status| status.level));
            while history.len() > Self::BARS {
                history.pop_front();
            }
        }
    }
}

/// The name of an app by its [`App::id`], for the time when it is not running.
pub fn app_name(id: &str) -> String {
    Path::new(id).file_stem().map_or_else(|| id.to_owned(), |name| name.to_string_lossy().into_owned())
}

/// What the other side of a call can be recorded from: the whole computer, and every app that runs, with a word
/// about the ones that play something right now. The form of a call offers these, and so does a call that runs.
pub(crate) fn call_sources(app: &EchoApp) -> Vec<(Option<String>, String, Option<String>)> {
    let t = app.t();
    let mut sources = vec![(None, t.whole_system.clone(), None)];
    let apps = app.sources.apps.iter();
    sources.extend(
        apps.map(|app| (Some(app.id.clone()), app.name.clone(), app.is_playing.then(|| t.playing_now.clone()))),
    );
    // The app from the last call stays chosen even if it has not been started yet.
    if let Some(chosen) = app.settings.call_app.clone().filter(|id| app.sources.apps.iter().all(|app| app.id != *id)) {
        sources.push((Some(chosen.clone()), app_name(&chosen), None));
    }
    sources
}

const WIDTH: f32 = 460.0;
/// Four rows of choices.
const CARD: f32 = 60.5 * 4.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    match (&app.live, &app.call) {
        (Some(_), _) if app.talk.is_some() => call_screen::show(app, ui),
        (Some(_), _) => running(app, ui),
        (None, Some(Call::Starting(..) | Call::Stopping(..))) => {
            let center = ui.max_rect().center();
            widgets::spinner(ui, center - vec2(0.0, 30.0), 28.0, colors(ui).secondary);
            let text = line(ui, &app.t().preparing, font(15.0, Weight::Regular), colors(ui).secondary, WIDTH);
            paint(ui.painter(), text, Align2::CENTER_CENTER, center + vec2(0.0, 10.0));
            if matches!(app.call, Some(Call::Starting(..))) {
                // The first time macOS holds the recording back until its question is answered.
                let hint = line(ui, &app.t().allow_in_dialog, font(12.0, Weight::Regular), colors(ui).secondary, WIDTH);
                paint(ui.painter(), hint, Align2::CENTER_CENTER, center + vec2(0.0, 36.0));
            }
        }
        _ => idle(app, ui),
    }
}

fn idle(app: &mut EchoApp, ui: &mut Ui) {
    app.sources.refresh(ui);
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    let x = area.center().x;
    let hint = paragraph(ui, &t.record_hint, font(15.0, Weight::Regular), palette.secondary, WIDTH, 23.0);
    let denied = app.sources.is_denied;
    // Why the last try did not begin. It stands under everything else.
    let problem = app.sources.error.as_ref().map(|error| {
        let message = if denied { t.microphone_denied.clone() } else { format!("{}. {error}", t.recording_failed) };
        widgets::centered(ui, &message, font(12.0, Weight::Medium), palette.destructive_text, WIDTH, 17.0)
    });
    let form = 28.0 + 12.0 + hint.size().y + 28.0 + CARD + 20.0 + 44.0;
    let button = if denied { 40.0 } else { 0.0 };
    let below = 14.0 + 17.0 + problem.as_ref().map_or(0.0, |problem| 14.0 + problem.size().y + button);
    // In the middle of the screen, unless that leaves no room for what stands under the button. Below the bar with
    // the modes the screen is lower, and the way out of a failed start must not end up under the edge of the window.
    let middle = area.center().y - (form + 40.0) / 2.0;
    let mut y = middle.min(area.bottom() - 16.0 - form - below).max(area.top() + 16.0);

    let title = line(ui, &t.record_title, font(20.0, Weight::Semibold), palette.foreground, WIDTH);
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(x - WIDTH / 2.0, y + 14.0));
    y += 40.0;
    y = paint(ui.painter(), hint, Align2::LEFT_TOP, pos2(x - WIDTH / 2.0, y)).bottom() + 28.0;

    let card = Rect::from_min_size(pos2(x - WIDTH / 2.0, y), vec2(WIDTH, CARD));
    ui.painter().rect_filled(card, radius::LG, palette.card);
    let row = |index: f32| Rect::from_min_size(card.min + vec2(0.0, 60.5 * index), vec2(WIDTH, 60.0));
    let field = |row: Rect| {
        Rect::from_min_max(
            pos2(row.left() + 170.0, row.center().y - 16.0),
            pos2(row.right() - 16.0, row.center().y + 16.0),
        )
    };
    let can_write = app.tools.live.is_some() && app.tools.model.is_some();
    // Without the model the switch cannot be turned on, and people should not have to guess why.
    let needs_model = app.tools.model.is_none();
    for (index, label) in [&t.call_sound, &t.microphone, &t.project, &t.live_text].into_iter().enumerate() {
        let row = row(index as f32);
        let explained = index == 3 && needs_model;
        let label =
            line(ui, label, font(15.0, Weight::Regular), palette.foreground, if index == 3 { 340.0 } else { 150.0 });
        let lift = if explained { 9.0 } else { 0.0 };
        paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left() + 16.0, row.center().y - lift));
        if explained {
            let reason = line(ui, &t.live_text_needs_model, font(12.0, Weight::Regular), palette.secondary, 340.0);
            paint(ui.painter(), reason, Align2::LEFT_CENTER, pos2(row.left() + 16.0, row.center().y + 11.0));
        }
        if index > 0 {
            let divider = row.shrink2(vec2(16.0, 0.0)).x_range();
            ui.painter().hline(divider, row.top(), Stroke::new(1.0, palette.card_divider));
        }
    }

    let apps = call_sources(app);
    if let Some(chosen) = widgets::combo(ui, field(row(0.0)), "call app", &app.settings.call_app, &apps) {
        app.settings.call_app = chosen;
        app.act(Action::SaveSettings);
    }
    let mut microphones = vec![(None, t.microphone_default.clone(), None)];
    microphones.extend(app.sources.microphones.iter().map(|name| (Some(name.clone()), name.clone(), None)));
    microphones.push((Some(String::new()), t.do_not_record.clone(), None));
    if let Some(chosen) = widgets::combo(ui, field(row(1.0)), "microphone", &app.settings.microphone, &microphones) {
        app.settings.microphone = chosen;
        app.act(Action::SaveSettings);
    }
    let mut projects = vec![(None, t.no_project.clone(), None)];
    projects.extend(
        sidebar::tree(app)
            .into_iter()
            .map(|(folder, depth)| (Some(folder.id), format!("{}{}", "    ".repeat(depth), folder.name), None)),
    );
    // The folder of the last call may have been deleted.
    let project = app.settings.call_folder.clone().filter(|id| app.meta.folder(id).is_some());
    if let Some(chosen) = widgets::combo(ui, field(row(2.0)), "project", &project, &projects) {
        app.settings.call_folder = chosen;
        app.act(Action::SaveSettings);
    }
    let end = pos2(card.right() - 16.0, row(3.0).center().y);
    let label = if needs_model { format!("{}. {}", t.live_text, t.live_text_needs_model) } else { t.live_text.clone() };
    if let Some(on) = widgets::switch(ui, end, "live text", &label, app.settings.live_text && can_write)
        && can_write
    {
        app.settings.live_text = on;
        app.act(Action::SaveSettings);
    }

    y = card.bottom() + 20.0;
    let start = Rect::from_min_size(pos2(card.left(), y), vec2(WIDTH, 44.0));
    if Button::new(&t.start_recording, ButtonKind::Primary).large().record_dot(RECORDING).show_in(ui, start).clicked() {
        app.act(Action::StartRecording);
    }
    let consent = line(ui, &t.ask_consent, font(12.0, Weight::Regular), palette.secondary, WIDTH);
    let consent = paint(ui.painter(), consent, Align2::CENTER_TOP, pos2(x, start.bottom() + 14.0));
    // The one thing on this screen that the others in the call depend on. It is said aloud as well.
    widgets::read_aloud(ui, consent, "consent", &t.ask_consent);
    y = consent.bottom();
    if let Some(message) = problem {
        let place = paint(ui.painter(), message.clone(), Align2::CENTER_TOP, pos2(x, y + 14.0));
        widgets::read_aloud(ui, place, "error", message.text());
        let bottom = place.bottom();
        let button = Rect::from_center_size(pos2(x, bottom + 26.0), vec2(200.0, 28.0));
        let button =
            denied.then(|| Button::new(&t.open_system_settings, ButtonKind::Outline).small().show_in(ui, button));
        if button.is_some_and(|button| button.clicked()) {
            app.act(Action::OpenPrivacySettings);
        }
    }
}

fn running(app: &mut EchoApp, ui: &mut Ui) {
    let Some(live) = app.live.clone() else { return };
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    let x = area.center().x;
    let warning = warning(app, &live);
    let mut y = area.center().y - (24.0 + 76.0 + 24.0 + 145.0 + 24.0 + 40.0) / 2.0;

    let label = line(ui, &t.recording, font(15.0, Weight::Medium), palette.foreground, WIDTH);
    let left = x - (label.size().x + 18.0) / 2.0;
    ui.painter().circle_filled(pos2(left + 5.0, y + 12.0), 5.0, pulse(ui, RECORDING));
    paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(left + 18.0, y + 12.0));
    y += 24.0;
    let clock = line(ui, &clock(live.elapsed), mono(56.0, Weight::Regular), palette.foreground, WIDTH);
    paint(ui.painter(), clock, Align2::CENTER_CENTER, pos2(x, y + 38.0));
    y += 76.0 + 24.0;

    let card = Rect::from_min_size(pos2(x - WIDTH / 2.0, y), vec2(WIDTH, 145.0));
    ui.painter().rect_filled(card, radius::LG, palette.card);
    ui.painter().hline(
        card.shrink2(vec2(16.0, 0.0)).x_range(),
        card.center().y,
        Stroke::new(1.0, palette.card_divider),
    );
    let source = app.settings.call_app.as_deref().map_or_else(|| t.whole_system.clone(), app_name);
    let microphone = app.settings.microphone.clone().unwrap_or_else(|| t.microphone_default.clone());
    let tracks = [(&t.speaker_others, source, live.call), (&t.speaker_me, microphone, live.microphone)];
    for (index, (who, what, status)) in tracks.into_iter().enumerate() {
        let row = Rect::from_min_size(card.min + vec2(0.0, 72.5 * index as f32), vec2(WIDTH, 72.0));
        let who = line(ui, who, font(15.0, Weight::Medium), palette.foreground, 150.0);
        paint(ui.painter(), who, Align2::LEFT_CENTER, pos2(row.left() + 16.0, row.center().y - 9.0));
        let what = if status.is_some() { what } else { t.do_not_record.clone() };
        let what = line(ui, &what, font(12.0, Weight::Regular), palette.secondary, 150.0);
        paint(ui.painter(), what, Align2::LEFT_CENTER, pos2(row.left() + 16.0, row.center().y + 11.0));
        let place = Rect::from_min_max(
            pos2(row.left() + 182.0, row.top() + 14.0),
            pos2(row.right() - 16.0, row.bottom() - 14.0),
        );
        wave(ui, place, &live.history[index], if status.is_some() { palette.foreground } else { palette.border });
    }
    y = card.bottom() + 24.0;

    if let Some(warning) = warning {
        let text = paragraph(ui, warning.text, font(13.0, Weight::Regular), palette.foreground, WIDTH - 32.0, 19.0);
        let height = text.size().y + 24.0 + if warning.is_lost { 0.0 } else { 40.0 };
        let place = Rect::from_min_size(pos2(card.left(), y), vec2(WIDTH, height));
        ui.painter().rect_filled(place, radius::LG, RECORDING.gamma_multiply(0.14));
        paint(ui.painter(), text, Align2::LEFT_TOP, place.min + vec2(16.0, 12.0));
        widgets::read_aloud(ui, place, "warning", warning.text);
        let button = Rect::from_min_size(pos2(place.left() + 16.0, place.bottom() - 40.0), vec2(200.0, 28.0));
        let button = (!warning.is_lost)
            .then(|| Button::new(&t.open_system_settings, ButtonKind::Outline).small().show_in(ui, button));
        if button.is_some_and(|button| button.clicked()) {
            app.act(Action::OpenPrivacySettings);
        }
        y = place.bottom() + 20.0;
    }
    let stop = Rect::from_min_size(pos2(card.left(), y), vec2(WIDTH, 44.0));
    if Button::new(&t.stop_recording, ButtonKind::Destructive).large().show_in(ui, stop).clicked() {
        app.act(Action::StopRecording);
    }
}

/// Something that has to be done about the recording right now.
pub struct Warning {
    pub text: &'static str,
    /// A track cannot be written any more. Otherwise a permission may be missing.
    pub is_lost: bool,
}

/// Tells when a side of the call is not recorded any more, or has not been heard at all.
pub fn warning(app: &EchoApp, live: &Live) -> Option<Warning> {
    // People may be talking about something else at first. After this long, silence is suspicious.
    const PATIENCE: Duration = Duration::from_secs(8);
    let t = app.t();
    let tracks = [live.call, live.microphone];
    if tracks.iter().flatten().any(|track| track.lost) {
        return Some(Warning { text: &t.track_lost, is_lost: true });
    }
    let silent = |track: Option<TrackStatus>| live.elapsed > PATIENCE && track.is_some_and(|track| !track.heard);
    let text = if silent(live.call) {
        &t.call_silent
    } else if silent(live.microphone) {
        &t.microphone_silent
    } else {
        return None;
    };
    Some(Warning { text, is_lost: false })
}

pub fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds < 3600 {
        return text::timestamp(seconds as f64);
    }
    format!("{}:{}", seconds / 3600, text::timestamp((seconds % 3600) as f64))
}

/// The last seconds of a track as bars, like the ones in the logo. The newest is on the right.
pub fn wave(ui: &Ui, rect: Rect, history: &VecDeque<f32>, color: Color32) {
    const STEP: f32 = 4.0;
    let count = (rect.width() / STEP) as usize;
    for index in 0..count {
        let level = history.len().checked_sub(count - index).and_then(|at| history.get(at)).copied().unwrap_or(0.0);
        let height = 2.0 + (rect.height() - 2.0) * loudness(level);
        let center = pos2(rect.right() - (count - index) as f32 * STEP + STEP / 2.0, rect.center().y);
        let shade = if level > 0.0 { color } else { color.gamma_multiply(0.25) };
        ui.painter().rect_filled(Rect::from_center_size(center, Vec2::new(2.0, height)), 1.0, shade);
    }
}

/// Loudness as people hear it: from -54 dB to full scale.
fn loudness(level: f32) -> f32 {
    if level <= 0.0 { 0.0 } else { (1.0 + 20.0 * level.log10() / 54.0).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_shows_hours_only_when_there_are_some() {
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
        assert_eq!(clock(Duration::from_secs(3600 + 754)), "1:12:34");
    }

    #[test]
    fn quiet_speech_is_visible_and_silence_is_flat() {
        assert_eq!(loudness(0.0), 0.0);
        assert!(loudness(0.02) > 0.3, "a quiet voice");
        assert_eq!(loudness(1.0), 1.0);
    }

    #[test]
    fn an_app_that_is_not_running_still_has_a_name() {
        assert_eq!(app_name("/Applications/zoom.us.app"), "zoom.us");
        assert_eq!(app_name("chrome.exe"), "chrome");
    }
}
