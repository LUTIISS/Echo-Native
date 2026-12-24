//! "Диктовка" in the window: the mode where dictation is switched on, tried and looked back at, and its section
//! in the settings.
//!
//! The engine in `mod.rs` knows no window. This file tells it what the settings say, lets it work in every step of
//! the window, and draws what it says. Whatever the user does here is a [`Change`], carried out by
//! `EchoApp::apply` like every other action.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use echo_capture::Microphone;
use echo_core::dictation::{Dictated, Fate};
use echo_core::settings::DictationGesture;
use echo_keys::memory::Verdict;
use echo_keys::permission::{self, Permission, State as Allowed};
use echo_keys::watch::{Gesture, Modifier, Side, Trigger};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Context, CursorIcon, Galley, Rect, ScrollArea, Ui, Vec2, pos2, vec2};

use super::bubble::{self, PILL, Picture, Sign};
use super::{Around, Options, Phase};
use crate::app::{Action, EchoApp, Mode, View, strip};
use crate::hotkey::Key;
use crate::i18n::{Language, Strings, fill};
use crate::settings_window::{card, field};
use crate::theme::{IconStyle, Weight, colors, font, icons, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, icon, line, paint, paragraph, row_icon_button};

/// Between the edge of the screen and what stands on it.
const PAD: f32 = 24.0;
/// The screen is a column, and this is as wide as it gets: longer lines are hard to read.
const WIDEST: f32 = 760.0;
/// Between two cards.
const GAP: f32 = 12.0;
/// Inside a card, between its edge and what stands in it.
const INSIDE: f32 = 16.0;
/// How often the system is asked what it allows, while somebody looks at the screen.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// A text of the history is cut to this many lines until it is clicked.
const FOLDED: usize = 3;
/// How wide the list of the gestures is in the settings. A test holds every name in every language against it.
pub const GESTURES: f32 = 300.0;

/// What the system says when it is asked about dictation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Looked {
    /// Echo may press keys in other programs.
    pub may_type: bool,
    /// Echo is told about the keys while another program is in front.
    pub hears_keys: bool,
    /// Whether the speech model fits into the memory that is left. `None` when there is no model, or the system
    /// does not tell.
    pub memory: Option<Verdict>,
}

/// What the user does about dictation in the window. Carried out by [`apply`].
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The switch, in the mode or in the settings.
    Enable(bool),
    /// The ordinary key combination was pressed: a dictation begins, or the one that listens ends.
    Toggle,
    /// Escape, while the window of Echo is in front.
    Cancel,
    /// A text of the history goes to the clipboard, by the id of its entry.
    Copy(String),
    Remove(String),
    /// Shows a long text whole, or cuts it short again.
    Unfold(String),
    /// "Очистить": a question first.
    AskToClear,
    /// The answer to that question.
    Clear(bool),
    /// The system is asked for what it does not allow yet, with its own question.
    AskPermission,
    OpenSystemSettings,
}

/// What the screen of the mode remembers between two pictures.
pub struct Screen {
    /// What has been typed or dictated into the field to try it in.
    pub tried: String,
    /// The texts of the history that are shown whole.
    unfolded: HashSet<String>,
    asks_to_clear: bool,
    /// The field wants the cursor: the mode has just been opened, or dictation has just been switched on.
    wants_cursor: bool,
    was_shown: bool,
    /// What the system said at the last look. Until its first answer nothing is said to be missing.
    pub looked: Option<Looked>,
    looking: Option<Receiver<Looked>>,
    looked_at: Option<Instant>,
    /// Asks the system what it allows and whether a model of so many bytes fits, on a thread of its own. Tests
    /// answer in its place.
    pub looks: Arc<dyn Fn(u64) -> Looked + Send + Sync>,
    /// Has the system show its question about this permission. Tests only write down what was asked for.
    pub asks: Box<dyn Fn(Permission)>,
    /// Opens the page of the system's settings where this permission is given.
    pub opens: Box<dyn Fn(Permission)>,
    /// This system has permissions for keys to give. A Mac has.
    pub has_permissions: bool,
    /// The keys are called and drawn as on a Mac. Elsewhere as on Windows.
    pub mac: bool,
    /// The time zone of the times in the history. `None` is the one of the system.
    pub zone: Option<jiff::tz::TimeZone>,
}

impl Default for Screen {
    /// A screen that asks nothing of the system: everything counts as allowed, and its buttons do nothing. The
    /// window that is started for a user gets the real questions with [`Screen::use_system`].
    fn default() -> Self {
        Self {
            tried: String::new(),
            unfolded: HashSet::new(),
            asks_to_clear: false,
            wants_cursor: false,
            was_shown: false,
            looked: None,
            looking: None,
            looked_at: None,
            looks: Arc::new(|_| Looked { may_type: true, hears_keys: true, memory: None }),
            asks: Box::new(|_| {}),
            opens: Box::new(|_| {}),
            has_permissions: cfg!(target_os = "macos"),
            mac: cfg!(target_os = "macos"),
            zone: None,
        }
    }
}

impl Screen {
    /// From now on the system itself is asked: what it allows, for its question, and for the page of its settings.
    pub fn use_system(&mut self) {
        self.looks = Arc::new(|model| Looked {
            may_type: permission::state(Permission::Typing) == Allowed::Allowed,
            hears_keys: permission::state(Permission::Watching) == Allowed::Allowed,
            memory: (model > 0).then(|| echo_keys::memory::read().ok()).flatten().map(|memory| memory.verdict(model)),
        });
        self.asks = Box::new(|missing| {
            // The question of the system may take its time, and the window does not wait for it.
            std::thread::spawn(move || permission::ask(missing));
        });
        self.opens = Box::new(|missing| {
            std::thread::spawn(move || {
                if let Err(error) = permission::open_settings(missing) {
                    log::warn!("the settings of the system did not open: {error:#}");
                }
            });
        });
    }

    /// Asks the system once a second what it allows, on a thread of its own, and takes its answer when it is there.
    /// Only called while the screen is drawn: nobody is asked for a screen that nobody looks at.
    fn look(&mut self, ctx: &Context, model: Option<&Path>) {
        if let Some(looking) = &self.looking {
            match looking.try_recv() {
                Ok(looked) => (self.looked, self.looking) = (Some(looked), None),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.looking = None,
            }
        }
        let is_due = self.looked_at.is_none_or(|at| at.elapsed() >= LOOK_EVERY);
        if self.looking.is_none() && is_due {
            let (answer, looking) = mpsc::channel();
            let (looks, model, ctx) = (self.looks.clone(), model.map(Path::to_owned), ctx.clone());
            std::thread::spawn(move || {
                let size = model.and_then(|model| std::fs::metadata(model).ok()).map_or(0, |file| file.len());
                let _ = answer.send(looks(size));
                ctx.request_repaint();
            });
            (self.looking, self.looked_at) = (Some(looking), Some(Instant::now()));
        }
        ctx.request_repaint_after(LOOK_EVERY);
    }
}

/// What to ask the system for when something is missing: one thing, so that it shows one question and not two on
/// top of each other. Whoever may press keys in other programs is told about their keys as well, so that comes
/// first, and the narrower permission to listen is asked for only when it is all that is missing.
pub fn wanted(looked: Looked) -> Option<Permission> {
    if !looked.may_type {
        Some(Permission::Typing)
    } else if !looked.hears_keys {
        Some(Permission::Watching)
    } else {
        None
    }
}

/// Where the engine keeps the history and the sound of a dictation that is being said: next to the settings. A
/// window without settings on disk is a test, and gets a folder of its own that nothing is written to until
/// somebody dictates.
pub fn folder(settings: Option<&Path>) -> PathBuf {
    static WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    settings.and_then(Path::parent).map_or_else(
        || {
            let number = WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::env::temp_dir().join(format!("echo-dictation-{}-{number}", std::process::id()))
        },
        Path::to_owned,
    )
}

// The gesture

/// The gestures that this system offers, the usual one first. Windows opens a menu for a lonely Alt and Start for
/// the Windows key, and its right Alt is a key for typing, so only Control is left there.
pub fn offered(mac: bool) -> &'static [DictationGesture] {
    use DictationGesture::{ControlTwice, HoldGlobe, HoldRightCommand, HoldRightControl, HoldRightOption, OptionTwice};
    if mac {
        &[OptionTwice, ControlTwice, HoldRightOption, HoldRightCommand, HoldGlobe]
    } else {
        &[ControlTwice, HoldRightControl]
    }
}

/// The gesture of the settings, or the usual one when they name none, or one that this system does not offer.
pub fn gesture(app: &EchoApp) -> DictationGesture {
    let offered = offered(app.dictation_screen.mac);
    app.settings.dictation.gesture.filter(|gesture| offered.contains(gesture)).unwrap_or(offered[0])
}

/// What the engine listens for.
pub fn trigger(gesture: DictationGesture) -> Trigger {
    match gesture {
        DictationGesture::OptionTwice => Trigger::double_tap(Modifier::Option),
        DictationGesture::ControlTwice => Trigger::double_tap(Modifier::Control),
        DictationGesture::HoldRightOption => Trigger::hold(Modifier::Option).on(Side::Right),
        DictationGesture::HoldRightCommand => Trigger::hold(Modifier::Command).on(Side::Right),
        DictationGesture::HoldGlobe => Trigger::hold(Modifier::Globe),
        DictationGesture::HoldRightControl => Trigger::hold(Modifier::Control).on(Side::Right),
    }
}

/// The key of a gesture in words, as it stands in a sentence: "Option", "правый Option", "клавишу с глобусом".
pub fn key_name(gesture: DictationGesture, t: &Strings, mac: bool) -> String {
    let (option, control, command) = if mac { ("Option", "Control", "Command") } else { ("Alt", "Ctrl", "Win") };
    let right = |key: &str| fill(&t.key_right, &[("key", key)]);
    match gesture {
        DictationGesture::OptionTwice => option.to_owned(),
        DictationGesture::ControlTwice => control.to_owned(),
        DictationGesture::HoldRightOption => right(option),
        DictationGesture::HoldRightCommand => right(command),
        DictationGesture::HoldRightControl => right(control),
        DictationGesture::HoldGlobe => t.key_globe.clone(),
    }
}

/// The gesture in words: "Дважды Option", "Удерживать правый Option".
pub fn gesture_name(gesture: DictationGesture, t: &Strings, mac: bool) -> String {
    let words = if trigger(gesture).gesture == Gesture::DoubleTap { &t.dictation_twice } else { &t.dictation_hold };
    fill(words, &[("key", &key_name(gesture, t, mac))])
}

/// What to do, in one sentence.
fn how(gesture: DictationGesture, t: &Strings, mac: bool) -> String {
    let words =
        if trigger(gesture).gesture == Gesture::DoubleTap { &t.dictation_how_twice } else { &t.dictation_how_hold };
    fill(words, &[("key", &key_name(gesture, t, mac))])
}

// The engine and the window

/// What the settings say, in the words of the engine.
pub fn options(app: &EchoApp, dark: bool) -> Options {
    let settings = &app.settings.dictation;
    Options {
        enabled: settings.enabled,
        triggers: vec![trigger(gesture(app))],
        shortcut: app.key_name(Key::Dictation),
        paste: settings.paste,
        // The microphone of calls. A call can do without one, a dictation cannot: then the one of the system.
        microphone: match app.settings.microphone.as_deref() {
            None | Some("") => Microphone::Default,
            Some(name) => Microphone::Named(name.to_owned()),
        },
        spoken: app.settings.language.clone(),
        use_gpu: app.settings.use_gpu,
        strip: settings.strip,
        language: app.language,
        dark,
    }
}

/// One step of dictation, in every step of the window: also while the window is covered, which is where it is
/// while somebody dictates into another program.
pub fn follow(app: &mut EchoApp, ctx: &Context) {
    let wanted = options(app, ctx.global_style().visuals.dark_mode);
    if wanted != *app.dictation.options() {
        app.dictation.configure(wanted);
    }
    let around = Around { now: Instant::now(), call: app.call.is_some(), tools: &app.tools };
    app.dictation.work(&around);
    if let Some(soon) = app.dictation.again_in() {
        ctx.request_repaint_after(soon);
    }
    if app.mode != Mode::Dictation {
        app.dictation_screen.was_shown = false;
    }
}

/// Escape throws away a dictation that is being said or written down, while the window of Echo is in front.
pub fn escape(app: &mut EchoApp, ui: &Ui) {
    let is_going = matches!(app.dictation.state().phase, Phase::Opening | Phase::Listening | Phase::Writing);
    if is_going && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        app.act(Action::Dictation(Change::Cancel));
    }
}

/// Carries out what the user has done. Called by `EchoApp::apply` and by nobody else.
pub fn apply(app: &mut EchoApp, change: Change, ctx: &Context) {
    let screen = &mut app.dictation_screen;
    match change {
        Change::Enable(on) => {
            app.settings.dictation.enabled = on;
            screen.wants_cursor = on;
            app.act(Action::SaveSettings);
        }
        Change::Toggle => app.dictation.toggle(),
        Change::Cancel => app.dictation.cancel(),
        Change::Copy(id) => {
            if let Some(item) = app.dictation.history.items().iter().find(|item| item.id == id) {
                ctx.copy_text(item.text.clone());
            }
        }
        Change::Remove(id) => {
            screen.unfolded.remove(&id);
            if let Err(error) = app.dictation.history.remove(&id) {
                log::error!("a dictation was not removed from the history: {error:#}");
            }
        }
        Change::Unfold(id) => {
            if !screen.unfolded.remove(&id) {
                screen.unfolded.insert(id);
            }
        }
        Change::AskToClear => screen.asks_to_clear = true,
        Change::Clear(is_meant) => {
            screen.asks_to_clear = false;
            if is_meant {
                screen.unfolded.clear();
                if let Err(error) = app.dictation.history.clear() {
                    log::error!("the history of dictations was not cleared: {error:#}");
                }
            }
        }
        Change::AskPermission => {
            if let Some(missing) = screen.looked.and_then(wanted) {
                (screen.asks)(missing);
            }
            // The answer of the user may come at any moment: look again at once.
            screen.looked_at = None;
        }
        Change::OpenSystemSettings => {
            if let Some(missing) = screen.looked.and_then(wanted) {
                (screen.opens)(missing);
            }
        }
    }
}

// The mode

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let is_on = app.settings.dictation.enabled;
    if is_on {
        // Not before dictation is switched on: until then Echo does nothing about it, not even ask.
        let model = app.tools.model.clone();
        app.dictation_screen.look(ui.ctx(), model.as_deref());
    }
    if !std::mem::replace(&mut app.dictation_screen.was_shown, true) {
        app.dictation_screen.wants_cursor = true;
    }
    ScrollArea::vertical().id_salt("dictation").auto_shrink(false).show(ui, |ui| {
        head(app, ui);
        if is_on {
            missing(app, ui);
            permissions(app, ui);
            state(app, ui);
            history(app, ui);
        } else {
            switched_off(app, ui);
        }
        ui.add_space(PAD);
    });
    if app.dictation_screen.asks_to_clear {
        let t = app.t();
        let answer =
            widgets::confirm(ui, &t.dictation_clear_title, &t.dictation_clear_text, &t.cancel, &t.dictation_clear);
        if let Some(is_meant) = answer {
            app.act(Action::Dictation(Change::Clear(is_meant)));
        }
    }
}

/// A strip of the screen, as wide as the column and in the middle.
fn band(ui: &mut Ui, height: f32) -> Rect {
    let place = strip(ui, height);
    let width = (place.width() - 2.0 * PAD).clamp(0.0, WIDEST);
    Rect::from_center_size(place.center(), vec2(width, height))
}

/// Paints words and gives them a place for whoever listens to the screen.
fn say(ui: &Ui, words: std::sync::Arc<Galley>, align: Align2, at: egui::Pos2, id: impl egui::AsIdSalt) -> Rect {
    let said = words.text().to_owned();
    let place = paint(ui.painter(), words, align, at);
    widgets::read_aloud(ui, place, id, &said);
    place
}

fn head(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let row = band(ui, 72.0);
    let title = line(ui, &t.mode_dictation, font(22.0, Weight::Bold), palette.foreground, row.width() - 120.0);
    say(ui, title, Align2::LEFT_CENTER, pos2(row.left(), row.center().y + 6.0), "title");
    let end = pos2(row.right(), row.center().y + 6.0);
    let is_on = app.settings.dictation.enabled;
    if let Some(on) = widgets::switch(ui, end, "dictation", &t.dictation_enabled, is_on) {
        app.act(Action::Dictation(Change::Enable(on)));
    }
}

/// Dictation is off: what it is, what to do, and the button that switches it on.
fn switched_off(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let mac = app.dictation_screen.mac;
    let width = band(ui, 0.0).width();
    let about = paragraph(ui, &t.dictation_about, font(15.0, Weight::Regular), palette.foreground, width, 23.0);
    let how = how(gesture(app), t, mac);
    let how = paragraph(ui, &how, font(15.0, Weight::Regular), palette.secondary, width, 23.0);
    let place = band(ui, about.size().y + 8.0 + how.size().y + 20.0 + 36.0);
    let about = say(ui, about, Align2::LEFT_TOP, place.min, "about");
    let how = say(ui, how, Align2::LEFT_TOP, about.left_bottom() + vec2(0.0, 8.0), "how");
    let button = Button::new(&t.dictation_turn_on, ButtonKind::Primary).large();
    let button_place = Rect::from_min_size(how.left_bottom() + vec2(0.0, 20.0), vec2(button.width(ui), 36.0));
    if button.show_in(ui, button_place).clicked() {
        app.act(Action::Dictation(Change::Enable(true)));
    }
}

/// A card with a sign, words that wrap, and buttons under them. Returns which button was clicked.
fn notice(ui: &mut Ui, id: &str, sign: (&str, egui::Color32), words: &[String], buttons: &[&str]) -> Option<usize> {
    const SIGN: f32 = 18.0;
    let palette = colors(ui);
    let width = band(ui, 0.0).width();
    let room = width - 2.0 * INSIDE - SIGN - 10.0;
    let lines: Vec<_> = words
        .iter()
        .enumerate()
        .map(|(index, words)| {
            let (color, weight) =
                if index == 0 { (palette.foreground, Weight::Medium) } else { (palette.secondary, Weight::Regular) };
            paragraph(ui, words, font(14.0, weight), color, room, 21.0)
        })
        .collect();
    let text: f32 = lines.iter().map(|line| line.size().y + 4.0).sum::<f32>() - 4.0;
    let below = if buttons.is_empty() { 0.0 } else { 12.0 + 30.0 };
    let place = band(ui, text + below + 2.0 * INSIDE);
    ui.painter().rect_filled(place, radius::LG, palette.card);
    let inner = place.shrink(INSIDE);
    icon(ui.painter(), pos2(inner.left() + SIGN / 2.0, inner.top() + 10.0), sign.0, SIGN, IconStyle::Bold, sign.1);
    let mut top = inner.top();
    for (index, line) in lines.into_iter().enumerate() {
        let said = say(ui, line, Align2::LEFT_TOP, pos2(inner.left() + SIGN + 10.0, top), (id, index));
        top = said.bottom() + 4.0;
    }
    let mut clicked = None;
    let mut left = inner.left() + SIGN + 10.0;
    for (index, label) in buttons.iter().enumerate() {
        let kind = if index == 0 { ButtonKind::Primary } else { ButtonKind::Outline };
        let button = Button::new(label, kind).on_card();
        let button_place = Rect::from_min_size(pos2(left, inner.bottom() - 30.0), vec2(button.width(ui), 30.0));
        left = button_place.right() + 8.0;
        if button.show_in(ui, button_place).clicked() {
            clicked = Some(index);
        }
    }
    ui.add_space(GAP);
    clicked
}

/// What is missing for a dictation, said before the first one fails: the speech model, or the memory for it.
fn missing(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    // The sign and the colour that the bubble has for a dictation that did not begin.
    let warning = (icons::WARNING, colors(ui).found_mark_current);
    let has_model = app.tools.live.is_some() && app.tools.vad.is_some() && app.tools.model.is_some();
    if !has_model {
        let media = Mode::Media.name(t);
        let words = fill(&t.dictation_needs_model, &[("mode", media)]);
        let open = fill(&t.dictation_open_mode, &[("mode", media)]);
        if notice(ui, "no model", warning, &[words], &[&open]).is_some() {
            // The place for new files, whatever was open in that mode: the button that downloads the model is there.
            app.act(Action::Show(View::Media));
        }
    } else if !app.dictation.has_model()
        && app.dictation_screen.looked.is_some_and(|looked| looked.memory == Some(Verdict::No))
    {
        // A model that is loaded already is what has filled the memory, and nobody asks whether it would fit again.
        notice(ui, "no memory", warning, std::slice::from_ref(&t.dictation_low_memory), &[]);
    }
}

/// What the system does not allow yet, and what works meanwhile. Only where a system has such permissions, and
/// gone as soon as they are given.
fn permissions(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let Some(looked) = app.dictation_screen.looked.filter(|_| app.dictation_screen.has_permissions) else { return };
    if looked.may_type && looked.hears_keys {
        return;
    }
    let mut words = vec![t.dictation_permission_title.clone()];
    if !looked.hears_keys {
        let keys = app.key_name(Key::Dictation);
        let instead = keys.map(|keys| format!(" {}", fill(&t.dictation_use_keys, &[("keys", &keys)])));
        words.push(format!("{}{}", t.dictation_no_gesture, instead.unwrap_or_default()));
    }
    if !looked.may_type {
        words.push(t.dictation_no_typing.clone());
    }
    let key = (icons::KEYBOARD, colors(ui).secondary);
    match notice(ui, "permission", key, &words, &[&t.dictation_ask, &t.open_system_settings]) {
        Some(0) => app.act(Action::Dictation(Change::AskPermission)),
        Some(_) => app.act(Action::Dictation(Change::OpenSystemSettings)),
        None => {}
    }
}

/// The gesture as key signs, what dictation is doing right now, and a field to try it in.
fn state(app: &mut EchoApp, ui: &mut Ui) {
    const FIELD: f32 = 96.0;
    let t = app.t();
    let palette = colors(ui);
    let mac = app.dictation_screen.mac;
    let gesture = gesture(app);
    let place = band(ui, 2.0 * INSIDE + PILL.y + 14.0 + 18.0 + 8.0 + FIELD);
    ui.painter().rect_filled(place, radius::LG, palette.card);
    let inner = place.shrink(INSIDE);

    // The first row: the key, the gesture in words, and at its right end what the bubble shows.
    let row = Rect::from_min_size(inner.min, vec2(inner.width(), PILL.y));
    let sign = Sign::of(trigger(gesture));
    let after =
        bubble::sign_at(ui, pos2(row.left(), row.center().y), &sign, mac).map_or(row.left(), |cap| cap.right() + 10.0);
    let name = gesture_name(gesture, t, mac);
    let name = line(ui, &name, font(15.0, Weight::Medium), palette.foreground, row.right() - PILL.x - 16.0 - after);
    say(ui, name, Align2::LEFT_CENTER, pos2(after, row.center().y), "gesture");
    let now = app.dictation.state();
    if now.phase == Phase::Idle {
        let waits = line(ui, &t.dictation_idle, font(14.0, Weight::Regular), palette.secondary, PILL.x);
        say(ui, waits, Align2::RIGHT_CENTER, pos2(row.right(), row.center().y), "state");
    } else {
        let picture = Picture {
            phase: now.phase,
            strip: false,
            level: now.level,
            seconds: now.seconds,
            sign: app.dictation.options().shortcut.clone().filter(|_| !now.hears_gesture).map_or(sign, Sign::Words),
            language: app.language.code().to_owned(),
            dark: ui.visuals().dark_mode,
        };
        let pill = Rect::from_min_size(pos2(row.right() - PILL.x, row.top()), PILL);
        bubble::draw(ui, pill, &picture, mac);
        // Whatever it shows, it will show something else soon.
        widgets::keep_moving(ui);
    }

    // The field: the cursor is put there, and the text arrives like in any other program.
    let label = line(ui, &t.dictation_try, font(13.0, Weight::Medium), palette.secondary, inner.width());
    let label = say(ui, label, Align2::LEFT_TOP, pos2(inner.left(), row.bottom() + 14.0), "try");
    let field = Rect::from_min_max(pos2(inner.left(), label.bottom() + 8.0), inner.max);
    let tried = widgets::text_area(ui, field, "dictation try", &mut app.dictation_screen.tried, &t.dictation_try_hint);
    // The cursor is put there when the mode opens, and again whenever nothing else in the window has it: this is
    // the one place of the screen where a text can arrive. Not behind a window that lies above the screen.
    let is_covered =
        app.settings_section.is_some() || app.project_window.is_some() || app.dictation_screen.asks_to_clear;
    let is_free = ui.memory(|memory| memory.focused().is_none());
    if !is_covered && (std::mem::take(&mut app.dictation_screen.wants_cursor) || is_free) {
        tried.request_focus();
    }
    ui.add_space(GAP);
}

/// When a dictation was said, in the words of this language.
fn when(item: &Dictated, zone: Option<&jiff::tz::TimeZone>, language: Language) -> String {
    let Ok(time) = item.created_at.parse::<jiff::Timestamp>() else { return String::new() };
    let time = time.to_zoned_datetime(zone.cloned().unwrap_or_else(jiff::tz::TimeZone::system));
    format!("{}, {}", language.date(time.date()), time.strftime("%H:%M"))
}

/// A text of the history: whole, or cut to a few lines.
fn folded(ui: &Ui, text: &str, width: f32, rows: usize) -> std::sync::Arc<Galley> {
    let format = TextFormat {
        font_id: font(14.0, Weight::Regular),
        color: colors(ui).foreground,
        line_height: Some(21.0),
        ..TextFormat::default()
    };
    let wrap = TextWrapping { max_width: width.max(1.0), max_rows: rows, ..TextWrapping::default() };
    ui.painter().layout_job(LayoutJob { wrap, ..LayoutJob::single_section(text.trim_end().to_owned(), format) })
}

/// What was dictated, newest first: each text with its time and what became of it, a way to copy it and a way to
/// remove it.
fn history(app: &mut EchoApp, ui: &mut Ui) {
    const BUTTON: Vec2 = Vec2::splat(26.0);
    let t = app.t();
    let palette = colors(ui);
    let head = band(ui, 44.0);
    let title = line(ui, &t.dictation_history, font(13.0, Weight::Semibold), palette.secondary, head.width() - 120.0);
    say(ui, title, Align2::LEFT_CENTER, pos2(head.left() + 4.0, head.center().y + 4.0), "history");
    let items = app.dictation.history.items();
    let mut changes = Vec::new();
    if items.is_empty() {
        let width = band(ui, 0.0).width() - 2.0 * INSIDE;
        let words =
            paragraph(ui, &t.dictation_history_empty, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        let place = band(ui, words.size().y + 2.0 * INSIDE);
        ui.painter().rect_filled(place, radius::LG, palette.card);
        say(ui, words, Align2::LEFT_TOP, place.min + Vec2::splat(INSIDE), "empty");
        return;
    }
    let clear = Button::new(&t.dictation_clear, ButtonKind::Quiet).small();
    let clear_place =
        Rect::from_min_size(pos2(head.right() - clear.width(ui), head.center().y - 9.0), vec2(clear.width(ui), 26.0));
    if clear.show_in(ui, clear_place).clicked() {
        changes.push(Change::AskToClear);
    }
    let (screen, language) = (&app.dictation_screen, app.language);
    for item in items {
        let width = band(ui, 0.0).width() - 2.0 * INSIDE - 2.0 * BUTTON.x - 16.0;
        let is_whole = screen.unfolded.contains(&item.id);
        let words = folded(ui, &item.text, width, if is_whole { usize::MAX } else { FOLDED });
        let is_long = words.elided || is_whole;
        let place = band(ui, words.size().y + 8.0 + 16.0 + 2.0 * 12.0);
        ui.painter().rect_filled(place, radius::LG, palette.card);
        let inner = place.shrink2(vec2(INSIDE, 12.0));
        let said = Rect::from_min_size(inner.min, words.size());
        // A long text opens by a click and folds by another one. A short one is only read.
        if is_long {
            let whole = clickable(ui, said, ("text", &item.id), &item.text).on_hover_cursor(CursorIcon::PointingHand);
            if whole.clicked() {
                changes.push(Change::Unfold(item.id.clone()));
            }
        } else {
            widgets::read_aloud(ui, said, ("text", &item.id), &item.text);
        }
        paint(ui.painter(), words, Align2::LEFT_TOP, said.min);
        let fate = match item.fate {
            Fate::Inserted => &t.dictation_was_inserted,
            Fate::Copied => &t.dictation_was_copied,
            Fate::Kept => &t.dictation_was_kept,
        };
        let about = format!("{} · {fate}", when(item, screen.zone.as_ref(), language));
        let about = line(ui, &about, font(12.0, Weight::Regular), palette.secondary, width);
        say(ui, about, Align2::LEFT_TOP, said.left_bottom() + vec2(0.0, 8.0), ("about", &item.id));
        let remove = Rect::from_min_size(pos2(inner.right() - BUTTON.x, inner.top() - 2.0), BUTTON);
        let copy = remove.translate(vec2(-BUTTON.x - 4.0, 0.0));
        if row_icon_button(ui, copy, &item.id, icons::COPY, 15.0, &t.copy).clicked() {
            changes.push(Change::Copy(item.id.clone()));
        }
        if row_icon_button(ui, remove, &item.id, icons::TRASH, 15.0, &t.delete).clicked() {
            changes.push(Change::Remove(item.id.clone()));
        }
        ui.add_space(6.0);
    }
    for change in changes {
        app.act(Action::Dictation(change));
    }
}

// The settings

/// The section of the settings: the switch, the gesture, and how the text is put in. What the speech is, and
/// which microphone hears it, is said where calls say it.
pub fn settings(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let mac = app.dictation_screen.mac;
    let gestures: Vec<_> =
        offered(mac).iter().map(|gesture| (*gesture, gesture_name(*gesture, t, mac), None)).collect();
    let rows = [t.dictation_enabled.as_str(), &t.dictation_gesture, &t.dictation_paste, &t.dictation_strip];
    card(ui, &rows, |ui, index, place| {
        let end = pos2(place.right(), place.center().y);
        match index {
            0 => {
                let is_on = app.settings.dictation.enabled;
                if let Some(on) = widgets::switch(ui, end, "dictation enabled", &t.dictation_enabled, is_on) {
                    app.act(Action::Dictation(Change::Enable(on)));
                }
            }
            1 => {
                // "Удерживать клавишу с глобусом" is longer than what the usual field of a setting has room for.
                let list = field(place).with_min_x(place.right() - GESTURES);
                if let Some(chosen) = widgets::combo(ui, list, "dictation gesture", &gesture(app), &gestures) {
                    app.settings.dictation.gesture = Some(chosen);
                    app.act(Action::SaveSettings);
                }
            }
            2 => {
                let is_on = app.settings.dictation.paste;
                if let Some(on) = widgets::switch(ui, end, "dictation paste", &t.dictation_paste, is_on) {
                    app.settings.dictation.paste = on;
                    app.act(Action::SaveSettings);
                }
            }
            _ => {
                let is_on = app.settings.dictation.strip;
                if let Some(on) = widgets::switch(ui, end, "dictation strip", &t.dictation_strip, is_on) {
                    app.settings.dictation.strip = on;
                    app.act(Action::SaveSettings);
                }
            }
        }
    });
    let palette = colors(ui);
    let note = &t.dictation_like_calls;
    let words = paragraph(ui, note, font(12.0, Weight::Regular), palette.secondary, ui.available_width() - 8.0, 17.0);
    let row = strip(ui, words.size().y + 4.0);
    say(ui, words, Align2::LEFT_TOP, pos2(row.left() + 4.0, row.top()), "like calls");
}
