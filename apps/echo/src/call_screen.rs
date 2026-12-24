//! A running call with its text on the left and hints on the right.

use std::collections::VecDeque;

use echo_ai::chat::Problem;
use echo_core::{Speaker, text};
use egui::{
    Align2, CursorIcon, FontId, Frame, Key, Margin, Modifiers, PointerButton, Rect, Response, Role, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::ai::{self, Purpose};
use crate::app::{Action, EchoApp, Follow, Hinting, strip};
use crate::bar::{self, Hiding};
use crate::find::Found;
use crate::hotkey;
use crate::i18n::{Strings, fill};
use crate::markdown;
use crate::microphone::{MuteControl, Wish};
use crate::record::{self, Live, Warning, clock, warning, wave};
use crate::rows;
use crate::settings_window::Section;
use crate::talk::{Hint, Kind, Known, State, Talk};
use crate::theme::{IconStyle, RECORDING, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, MenuItem, Tile, icon, icon_button, line, paint, paragraph, pulse};

const HEADER: f32 = 64.0;
/// The hints take two fifths of the screen of a call, as far as these limits allow.
const PANEL: std::ops::RangeInclusive<f32> = 330.0..=460.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let Some(live) = app.live.clone() else { return };
    let area = ui.max_rect();
    let (head, body) = area.split_top_bottom_at_y(area.top() + HEADER);
    header(app, ui, head, &live);
    let palette = colors(ui);
    ui.painter().hline(area.x_range(), head.bottom(), Stroke::new(1.0, palette.border));
    // What the call has to say about its microphone and its sound, in a strip of its own under the header.
    let said = remarks(app);
    let body = if said.is_empty() {
        body
    } else {
        let bottom = show_remarks(ui, body.shrink2(vec2(20.0, 0.0)).with_min_y(body.top() + 10.0), &said, 13.0);
        ui.painter().hline(area.x_range(), bottom + 0.5, Stroke::new(1.0, palette.border));
        body.with_min_y(bottom + 1.0)
    };

    let panel = (area.width() * 0.4).clamp(*PANEL.start(), *PANEL.end());
    let (left, right) = body.split_left_right_at_x(body.right() - panel);
    let left = match warning(app, &live) {
        Some(warning) => left.with_min_y(banner(app, ui, left, &warning, PAD)),
        None => left,
    };
    widgets::inside(ui, left, "live text", |ui| live_text(app, ui));
    ui.painter().rect_filled(right, 0, palette.chrome);
    ui.painter().vline(right.left(), right.y_range(), Stroke::new(1.0, palette.border));
    widgets::inside(ui, right, "hints", |ui| hints(app, ui));
    shortcut(app, ui);
}

/// The same call as a narrow strip above all other windows, for the time when the browser is in front. Its head
/// says that the recording runs, asks for a hint and stops the call. Opened, it shows the hints under the head.
pub fn bar(app: &mut EchoApp, ui: &mut Ui) {
    let Some(live) = app.live.clone() else { return };
    let palette = colors(ui);
    ui.painter().rect_filled(ui.max_rect(), 0, palette.chrome);
    // As wide as the bar is, whatever the system has made of the window: how high the bar has to be must not
    // depend on that.
    let window = ui.max_rect().with_max_x(ui.max_rect().left() + bar::WIDTH);
    // Whoever looks only at the bar has to know that a side of the call is not recorded any more.
    let lost = warning(app, &live).filter(|warning| warning.is_lost);
    let is_open = app.settings.bar.expanded;
    // Escape closes the bar, unless something else is closed by it first: a menu, or a field that is typed in.
    // egui takes the cursor out of a field before anything is drawn, so the field is asked about the last picture.
    let typing = ui.scope_id().with("typing");
    let was_typing = ui.data(|data| data.get_temp::<bool>(typing)).unwrap_or(false);
    let is_busy = egui::Popup::is_any_open(ui.ctx()) || was_typing;
    if is_open && !is_busy && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        // A list that is open is what Escape closes first.
        match open_list(ui) {
            Some(_) => set_open_list(ui, None),
            None => app.act(Action::ExpandBar(false)),
        }
    }
    if !is_open {
        set_open_list(ui, None);
    }
    let head = window.with_max_y(window.top() + bar::HEAD);
    bar_head(app, ui, head, &live, lost.as_ref());
    let bottom = if is_open { bar_body(app, ui, head, lost.as_ref()) } else { head.bottom() };
    let is_typing = ui.ctx().text_edit_focused();
    ui.data_mut(|data| data.insert_temp(typing, is_typing));
    // Around everything, also where the ground of a screen behind the bar is as dark as the bar.
    ui.painter().rect_stroke(window, 0, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
    // The window is as high as what it shows, and is told when that has changed. What the bar shows does not
    // depend on how high the window is now, so this comes to rest after one step.
    app.act(Action::FitBar((bottom - window.top()).ceil()));
    shortcut(app, ui);
}

/// The head of the bar, from the left: the sign of recording, the time, the sound of the call, and the buttons.
/// Everything up to the first button is the handle that the window is moved by.
fn bar_head(app: &mut EchoApp, ui: &Ui, head: Rect, live: &Live, lost: Option<&Warning>) {
    const LEFT: f32 = 14.0;
    const RIGHT: f32 = 8.0;
    const GAP: f32 = 8.0;
    const DOT: f32 = 8.0;
    let t = app.t();
    let palette = colors(ui);
    let y = head.center().y;
    let is_open = app.settings.bar.expanded;
    let can_answer = app.hinting() == Hinting::Ready;
    let has_news = !is_open && app.bar.as_ref().is_some_and(|bar| bar.has_news);
    // The buttons, counted from the right end.
    let tile = |index: f32| {
        let right = head.right() - RIGHT - index * (Tile::SIZE + GAP);
        Rect::from_min_max(pos2(right - Tile::SIZE, y - Tile::SIZE / 2.0), pos2(right, y + Tile::SIZE / 2.0))
    };
    let (stop, toggle, hint) = (tile(0.0), tile(1.0), tile(2.0));
    // The microphone stands before the hint, and in its place where nobody can be asked.
    let microphone = if can_answer { tile(3.0) } else { hint };
    let first = microphone;

    // The handle comes before the buttons, so the Tab key reaches it first.
    let handle = Rect::from_min_max(head.min, pos2(first.left() - GAP / 2.0, head.bottom()));
    let response = ui.interact(handle, ui.scope_id().with("handle"), Sense::click_and_drag());
    let response = response.on_hover_cursor(CursorIcon::Grab);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &t.not_on_top));
    let hover = widgets::feedback(ui, &response).hover;
    let ground = handle.shrink2(vec2(4.0, 6.0));
    ui.painter().rect_filled(ground, radius::MD, palette.highlight.gamma_multiply(0.6 * hover));
    if response.has_focus() {
        ui.painter().rect_stroke(ground, radius::MD, Stroke::new(2.0, palette.secondary), StrokeKind::Inside);
    }
    if response.drag_started_by(PointerButton::Primary) {
        // The system takes over from here: it moves the window along with the pointer.
        app.act(Action::MoveBar);
    } else if response.clicked() {
        app.act(Action::SetBar(false));
    }

    ui.painter().circle_filled(pos2(head.left() + LEFT + DOT / 2.0, y), DOT / 2.0, pulse(ui, RECORDING));
    let clock = clock(live.elapsed);
    let time = line(ui, &clock, mono(15.0, Weight::Semibold), palette.foreground, 120.0);
    let time = paint(ui.painter(), time, Align2::LEFT_CENTER, pos2(head.left() + LEFT + DOT + GAP, y));
    // Painted, so it is said as well. It lies on the handle, which goes on taking the clicks.
    widgets::read_aloud(ui, time, "time", &format!("{}, {clock}", t.recording));
    let sound = Rect::from_min_size(pos2(time.right() + GAP + 4.0, y - 8.0), vec2(40.0, 16.0));
    match lost {
        // The sound of a side that is not recorded any more would say that all is well.
        Some(warning) => {
            let sign = Rect::from_center_size(pos2(sound.left() + 9.0, y), Vec2::splat(18.0));
            icon(ui.painter(), sign.center(), icons::WARNING, 16.0, IconStyle::Fill, RECORDING);
            if !is_open {
                // Open, the bar says it in words under the head.
                widgets::hover_text(widgets::read_aloud(ui, sign, "lost", warning.text), warning.text);
            }
        }
        None => {
            // One wave for both sides: the louder of the two in every bar.
            let both = live.history[0].iter().zip(&live.history[1]);
            let louder: VecDeque<f32> = both.map(|(call, microphone)| call.max(*microphone)).collect();
            let is_recorded = live.call.is_some() || live.microphone.is_some();
            wave(ui, sound, &louder, if is_recorded { palette.foreground } else { palette.border });
        }
    }
    // After the warning sign, which lies on the handle: of two hover texts under one pointer egui shows the one
    // that is asked for first, and the sign has more to say.
    widgets::hover_text(response, &t.bar_handle);

    microphone_tile(app, ui, microphone);
    if can_answer {
        // The key that asks from any other program, for whoever does not know it yet.
        let key = with_key(app, &t.hint_now, hotkey::Key::Hint);
        let (kind, glyph) = (ButtonKind::Primary, Some(icons::SPARKLE));
        let (enabled, alarm) = (true, false);
        let ask = Tile { id: "hint", kind, glyph, label: &t.hint_now, hint: &key, has_news: false, enabled, alarm };
        if ask.show(ui, hint).clicked() {
            app.act(Action::Help(Kind::Now));
        }
    }
    let (arrow, label) = match (is_open, has_news) {
        (true, _) => (icons::CARET_UP, &t.bar_collapse),
        (false, true) => (icons::CARET_DOWN, &t.bar_expand_news),
        (false, false) => (icons::CARET_DOWN, &t.bar_expand),
    };
    let (kind, glyph, enabled, alarm) = (ButtonKind::Raised, Some(arrow), true, false);
    let open = Tile { id: "open", kind, glyph, label, hint: label, has_news, enabled, alarm };
    if open.show(ui, toggle).clicked() {
        app.act(Action::ExpandBar(!is_open));
    }
    // In full: an answer that is being written has a small "Stop" of its own, and this one ends the recording.
    let (kind, label) = (ButtonKind::Destructive, &t.stop_call);
    let (enabled, alarm) = (true, false);
    let end = Tile { id: "stop", kind, glyph: None, label, hint: label, has_news: false, enabled, alarm };
    if end.show(ui, stop).clicked() {
        app.act(Action::StopRecording);
    }
}

/// What a button is called towards a pointer that rests on it: its name, and the key that does the same from any
/// program, while that key works.
fn with_key(app: &EchoApp, name: &str, key: hotkey::Key) -> String {
    app.key_name(key).map_or_else(|| name.to_owned(), |key| format!("{name} ({key})"))
}

/// What an open bar shows keeps this far from its sides, as the head does on the left.
const BAR_SIDE: f32 = 14.0;
/// The field for a question in the bar: one line.
const BAR_FIELD: f32 = 32.0;
/// Above and under that field.
const BAR_FIELD_AIR: f32 = 10.0;
/// The row with the switch.
const BAR_ROW: f32 = 40.0;

/// What an open bar shows under its head, from the top: the warning, the hints with the field for a question, and
/// the switch that keeps the bar out of a shared screen. A line divides them. Returns where the last one ends.
fn bar_body(app: &mut EchoApp, ui: &mut Ui, head: Rect, lost: Option<&Warning>) -> f32 {
    let palette = colors(ui);
    let mut y = head.bottom();
    let divide = |ui: &Ui, y: &mut f32| {
        ui.painter().hline(head.x_range(), *y + 0.5, Stroke::new(1.0, palette.border));
        *y += 1.0;
    };
    if let Some(warning) = lost {
        divide(ui, &mut y);
        let area = Rect::from_min_max(pos2(head.left(), y), pos2(head.right(), f32::INFINITY));
        y = banner(app, ui, area, warning, BAR_SIDE) + 12.0;
    }
    let hide = bar_hide_height(app, ui, head.width());
    let said = remarks(app);
    let rows = bar_rows_height(ui, head.width(), &said);
    match (open_list(ui), app.hinting()) {
        // The bar is too small for a menu that hangs over it. So a list stands where the hints stand, for as
        // long as it is open.
        (Some(which), _) => {
            divide(ui, &mut y);
            // Like the hints, a list has what the highest bar leaves it, and is scrolled beyond that.
            let room = bar::MAX_HEIGHT - (y - head.top()) - 1.0 - rows - 1.0 - hide;
            y = bar_list(app, ui, head.with_min_y(y), which, room);
        }
        // A call that nobody helps with has no hints to show, and nothing to ask.
        (None, Hinting::Nobody) => {}
        (None, Hinting::Broken(problem)) => {
            divide(ui, &mut y);
            y = bar_problem(app, ui, head.with_min_y(y), &problem);
        }
        (None, Hinting::Ready) => {
            divide(ui, &mut y);
            // Whatever else the bar shows keeps its place, and the hints take what the highest bar has left.
            let (field, line) = (BAR_FIELD + 2.0 * BAR_FIELD_AIR, 1.0);
            let room = bar::MAX_HEIGHT - (y - head.top()) - line - field - line - rows - line - hide;
            y = bar_hints(app, ui, head.with_min_y(y), room.max(2.0 * BAR_FIELD));
            // A line here as well: hints that are scrolled end at it, and do not run into the field.
            divide(ui, &mut y);
            let size = vec2(head.width() - 2.0 * BAR_SIDE, BAR_FIELD);
            let field = Rect::from_min_size(pos2(head.left() + BAR_SIDE, y + BAR_FIELD_AIR), size);
            question_field(app, ui, field);
            y = field.bottom() + BAR_FIELD_AIR;
        }
    }
    divide(ui, &mut y);
    bar_rows(app, ui, head.with_min_y(y), &said);
    y += rows;
    divide(ui, &mut y);
    bar_hide(app, ui, head.with_min_y(y));
    y + hide
}

/// A row of the bar with a word and what is chosen for it.
const BAR_CHOICE: f32 = 36.0;
/// Above the first of those rows and under the last.
const BAR_CHOICE_AIR: f32 = 6.0;

/// One of the two things that a running call lets the user choose anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chooses {
    /// The microphone that every program gets.
    Microphone,
    /// What the other side of the call is recorded from.
    Source,
}

/// An entry of such a list.
struct Choice {
    label: String,
    /// A quiet word at its right end: an app that plays something right now.
    note: Option<String>,
    is_current: bool,
    action: Action,
}

impl Chooses {
    const BOTH: [Self; 2] = [Self::Microphone, Self::Source];

    fn word(self, t: &Strings) -> &str {
        match self {
            Self::Microphone => &t.microphone,
            Self::Source => &t.call_sound,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Microphone => "choose microphone",
            Self::Source => "choose call sound",
        }
    }

    fn sign(self) -> &'static str {
        match self {
            Self::Microphone => icons::MICROPHONE,
            Self::Source => icons::SPEAKER_HIGH,
        }
    }

    /// What is chosen now, and whether another choice is on its way.
    fn value(self, app: &EchoApp) -> (String, bool) {
        let t = app.t();
        match self {
            Self::Microphone => {
                let chosen = app.microphone.default_input().map(|input| input.name.clone());
                // Until the system has said which one it is.
                let name = chosen.unwrap_or_else(|| t.microphone_default.clone());
                (name, app.microphone.is_choosing() || app.is_following(false))
            }
            Self::Source => {
                let chosen = record::call_sources(app).into_iter().find(|(id, ..)| *id == app.settings.call_app);
                (chosen.map_or_else(|| t.whole_system.clone(), |(_, name, _)| name), app.is_following(true))
            }
        }
    }

    fn choices(self, app: &EchoApp) -> Vec<Choice> {
        match self {
            Self::Microphone => {
                let inputs = app.microphone.known.iter().flat_map(|known| &known.inputs);
                let choice = |input: &crate::microphone::Input| Choice {
                    label: input.name.clone(),
                    note: None,
                    is_current: input.is_default,
                    action: Action::UseMicrophone(input.id.clone()),
                };
                inputs.map(choice).collect()
            }
            Self::Source => {
                let choice = |(id, label, note): (Option<String>, String, Option<String>)| Choice {
                    label,
                    note,
                    is_current: id == app.settings.call_app,
                    action: Action::UseCallSource(id),
                };
                record::call_sources(app).into_iter().map(choice).collect()
            }
        }
    }

    /// What has to be said under the list: where the choice reaches beyond Echo, or why there is nothing to choose.
    fn note(self, app: &EchoApp) -> Option<&str> {
        let t = app.t();
        match self {
            Self::Microphone if app.microphone.known.as_ref().is_some_and(|known| known.inputs.is_empty()) => {
                Some(&t.no_microphone)
            }
            Self::Microphone => Some(&t.microphone_for_all),
            Self::Source => None,
        }
    }
}

/// The entries of a list, one under the other. Returns the entry that was clicked.
fn show_choices(ui: &mut Ui, choices: Vec<Choice>) -> Option<Choice> {
    let mut clicked = None;
    for choice in choices {
        let mark = choice.is_current.then_some(icons::CHECK);
        let note = choice.note.as_deref().filter(|_| !choice.is_current);
        let item = MenuItem { selected: choice.is_current, trailing: mark, note, ..MenuItem::new(&choice.label) };
        if item.show(ui) {
            clicked = Some(choice);
        }
    }
    clicked
}

/// Does what an entry of a list stands for. The one that is chosen already asks for nothing: a click on it only
/// closes the list.
fn choose(app: &mut EchoApp, choice: Choice) {
    if !choice.is_current {
        app.act(choice.action);
    }
}

/// Which list of the bar is open. The bar keeps it for as long as it is open itself.
fn open_list(ui: &Ui) -> Option<Chooses> {
    ui.data(|data| data.get_temp::<Option<Chooses>>(egui::Id::unique("list of the bar"))).flatten()
}

fn set_open_list(ui: &Ui, list: Option<Chooses>) {
    ui.data_mut(|data| data.insert_temp(egui::Id::unique("list of the bar"), list));
}

/// One of the two lists, between the head of the bar and the rows, in no more than `room` points. Returns where
/// it ends.
fn bar_list(app: &mut EchoApp, ui: &mut Ui, area: Rect, which: Chooses, room: f32) -> f32 {
    /// As many entries as can be seen at once, where the bar has the room. More than that are scrolled.
    const SEEN: f32 = 6.0;
    const ENTRY: f32 = 28.0;
    /// The word above the entries, and the air under them.
    const TITLE: f32 = 28.0;
    const AIR: f32 = 6.0;
    let t = app.t();
    let palette = colors(ui);
    if which == Chooses::Source {
        // Apps come and go while the call runs.
        app.sources.refresh(ui);
    }
    let title = line(ui, which.word(t), font(11.0, Weight::Semibold), palette.secondary, area.width());
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(area.left() + BAR_SIDE, area.top() + 16.0));
    // What has to be said under the entries keeps its room, and the entries are scrolled in what is left: two of
    // them at the least.
    let width = area.width() - 2.0 * BAR_SIDE;
    let note = which
        .note(app)
        .map(|note| (paragraph(ui, note, font(12.0, Weight::Regular), palette.secondary, width, 17.0), note));
    let said = note.as_ref().map_or(0.0, |(words, _)| words.size().y + 10.0);
    let seen = ((room - TITLE - AIR - said) / ENTRY).floor().clamp(2.0, SEEN);
    let choices = which.choices(app);
    let height = ENTRY * (choices.len() as f32).min(seen);
    let list = Rect::from_min_size(pos2(area.left() + 4.0, area.top() + TITLE), vec2(area.width() - 8.0, height));
    let mut chosen = None;
    widgets::inside(ui, list, ("choices", which.id()), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| chosen = show_choices(ui, choices));
    });
    let mut y = list.bottom() + AIR;
    if let Some((words, note)) = note {
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, pos2(area.left() + BAR_SIDE, y));
        widgets::read_aloud(ui, place, "about the choice", note);
        y = place.bottom() + 10.0;
    }
    if let Some(choice) = chosen {
        choose(app, choice);
        set_open_list(ui, None);
    }
    y
}

/// How high the two rows are, with what the call has to say under them.
fn bar_rows_height(ui: &Ui, width: f32, said: &[Remark]) -> f32 {
    let words = remarks_height(ui, width - 2.0 * BAR_SIDE, said, 12.5);
    2.0 * BAR_CHOICE_AIR + 2.0 * BAR_CHOICE + if said.is_empty() { 0.0 } else { words + 4.0 }
}

/// The microphone that every program gets and what the call is recorded from, each with a button that opens its
/// list. Under them, in words, whatever went wrong with either and what the user should know about the microphone.
fn bar_rows(app: &mut EchoApp, ui: &mut Ui, area: Rect, said: &[Remark]) {
    let t = app.t();
    let palette = colors(ui);
    let open = open_list(ui);
    let mut y = area.top() + BAR_CHOICE_AIR;
    for which in Chooses::BOTH {
        let row = Rect::from_min_size(pos2(area.left() + BAR_SIDE, y), vec2(area.width() - 2.0 * BAR_SIDE, BAR_CHOICE));
        let word = line(ui, which.word(t), font(13.0, Weight::Regular), palette.secondary, 120.0);
        let word = paint(ui.painter(), word, Align2::LEFT_CENTER, row.left_center());
        let is_open = open == Some(which);
        let arrow = if is_open { icons::CARET_UP } else { icons::CARET_DOWN };
        let (value, is_working) = which.value(app);
        // The word of the row is only painted, so the button is called by both.
        let name = fill(&t.named_value, &[("name", which.word(t)), ("value", &value)]);
        let button =
            Button::new(&value, ButtonKind::Raised).small().opens(arrow, is_working).known_as(which.id(), &name);
        let width = button.width(ui).min(row.right() - word.right() - 12.0);
        let place = Rect::from_min_max(
            pos2(row.right() - width, row.center().y - 14.0),
            pos2(row.right(), row.center().y + 14.0),
        );
        if button.show_in(ui, place).clicked() {
            set_open_list(ui, (!is_open).then_some(which));
        }
        y = row.bottom();
    }
    if !said.is_empty() {
        let place = Rect::from_min_max(
            pos2(area.left() + BAR_SIDE, y + BAR_CHOICE_AIR),
            pos2(area.right() - BAR_SIDE, f32::INFINITY),
        );
        show_remarks(ui, place, said, 12.5);
    }
}

/// Something that a call has to say in words about its microphone or about what it is recorded from.
struct Remark {
    text: String,
    /// Something could not be done. Otherwise it is only good to know.
    is_problem: bool,
}

/// What the call has to say right now, what went wrong first.
fn remarks(app: &EchoApp) -> Vec<Remark> {
    let t = app.t();
    let mut said = Vec::new();
    if let Some((wish, error)) = &app.microphone.problem {
        let words = match wish {
            Wish::Off => &t.mute_failed,
            Wish::On => &t.unmute_failed,
            Wish::Choose => &t.choose_microphone_failed,
        };
        said.push(Remark { text: fill(words, &[("error", error)]), is_problem: true });
    }
    if let Some((follow, error)) = &app.call_problem {
        let words = match follow {
            Follow::Microphone => &t.microphone_change_failed,
            Follow::Source(_) => &t.source_change_failed,
        };
        said.push(Remark { text: fill(words, &[("error", error)]), is_problem: true });
    }
    if app.microphone.was_brought_back {
        said.push(Remark { text: t.muted_again.clone(), is_problem: false });
    }
    if app.microphone.is_off_by_volume() {
        said.push(Remark { text: t.muted_by_volume.clone(), is_problem: false });
    }
    said
}

/// How far one remark keeps from the next.
const REMARK_AIR: f32 = 8.0;

fn remark_words(ui: &Ui, width: f32, remark: &Remark, size: f32) -> std::sync::Arc<egui::Galley> {
    let palette = colors(ui);
    let color = if remark.is_problem { palette.destructive_text } else { palette.secondary };
    paragraph(ui, &remark.text, font(size, Weight::Regular), color, width, (size * 1.45).round())
}

fn remarks_height(ui: &Ui, width: f32, said: &[Remark], size: f32) -> f32 {
    said.iter().map(|remark| remark_words(ui, width, remark, size).size().y + REMARK_AIR).sum()
}

/// Writes them one under the other from the top of `area`, as wide as it is. Returns where the last one ends,
/// with the air under it.
fn show_remarks(ui: &Ui, area: Rect, said: &[Remark], size: f32) -> f32 {
    let mut y = area.top();
    for (index, remark) in said.iter().enumerate() {
        let words = remark_words(ui, area.width(), remark, size);
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, pos2(area.left(), y));
        // Painted, so it is said as well: a failure that nobody hears of is a microphone that stays on.
        widgets::read_aloud(ui, place, ("remark", index), &remark.text);
        y = place.bottom() + REMARK_AIR;
    }
    y
}

/// The button for the microphone of the whole system: the microphone, or the crossed microphone on the tone of a
/// warning when nobody hears it. Where the system cannot switch it, the button is there and says why.
fn microphone_tile(app: &mut EchoApp, ui: &Ui, place: Rect) {
    let t = app.t();
    let is_off = app.microphone.is_off();
    let name = if is_off { &t.unmute_microphone } else { &t.mute_all };
    let obstacle = match app.microphone.known.as_ref().map(|known| known.default_input()) {
        Some(None) => Some(&t.no_microphone),
        Some(Some(input)) if input.mute == MuteControl::Missing => Some(&t.mute_missing),
        // Not known yet, or it can be switched.
        _ => None,
    };
    let (label, hint) = match obstacle {
        Some(why) => (format!("{name}. {why}"), format!("{name}. {why}")),
        None => (name.clone(), with_key(app, name, hotkey::Key::Microphone)),
    };
    let glyph = Some(if is_off { icons::MICROPHONE_SLASH } else { icons::MICROPHONE });
    let (kind, enabled) = (ButtonKind::Raised, obstacle.is_none());
    let tile =
        Tile { id: "microphone", kind, glyph, label: &label, hint: &hint, has_news: false, enabled, alarm: is_off };
    if tile.show(ui, place).clicked() {
        app.act(Action::ToggleMicrophone);
    }
}

/// Nobody can answer: why, and the way to the settings where that is repaired. Returns where it ends.
fn bar_problem(app: &mut EchoApp, ui: &Ui, area: Rect, problem: &Problem) -> f32 {
    let t = app.t();
    let palette = colors(ui);
    let text = ai::explain(problem, ai::service(&app.settings), t);
    let width = area.width() - 2.0 * BAR_SIDE;
    let words = paragraph(ui, &text, font(12.5, Weight::Regular), palette.secondary, width, 18.0);
    let place = paint(ui.painter(), words, Align2::LEFT_TOP, area.min + vec2(BAR_SIDE, 12.0));
    widgets::read_aloud(ui, place, "problem", &text);
    let connect = Button::new(&t.connect_ai, ButtonKind::Raised).small();
    let button = Rect::from_min_size(pos2(place.left(), place.bottom() + 10.0), vec2(connect.width(ui), 28.0));
    if connect.show_in(ui, button).clicked() {
        app.act(Action::OpenSettings(Some(Section::Ai)));
    }
    button.bottom() + 12.0
}

/// The hints of the bar, the newest first, as high as they are and at most `room`. Before the first one, a word
/// about how to ask. Returns where they end.
fn bar_hints(app: &mut EchoApp, ui: &mut Ui, area: Rect, room: f32) -> f32 {
    let t = app.t();
    let palette = colors(ui);
    let service = ai::service(&app.settings);
    let Some(talk) = &app.talk else { return area.top() };
    let visible: Vec<(usize, &Hint)> =
        talk.hints.iter().enumerate().rev().filter(|(_, hint)| hint.is_visible()).collect();
    if visible.is_empty() {
        let text = match app.key_name(hotkey::Key::Hint) {
            _ if talk.is_looking() => t.hints_looking.clone(),
            _ if app.settings.ai.auto_hints => t.bar_listening.clone(),
            Some(key) => fill(&t.bar_empty_key, &[("key", &key)]),
            None => t.bar_empty.clone(),
        };
        let width = area.width() - 2.0 * BAR_SIDE;
        let words = paragraph(ui, &text, font(12.5, Weight::Regular), palette.secondary, width, 18.0);
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, area.min + vec2(BAR_SIDE, 12.0));
        widgets::read_aloud(ui, place, "no hints", &text);
        return place.bottom() + 12.0;
    }
    let look =
        HintLook { question: font(12.5, Weight::Regular), question_line: 18.0, answer: 14.0, answer_line: Some(20.0) };
    let mut actions = Vec::new();
    let list = area.with_max_y(area.top() + room);
    let shown = widgets::inside(ui, list, "hints", |ui| {
        ScrollArea::vertical().id_salt("hints").max_height(room).auto_shrink([false, true]).show(ui, |ui| {
            for (order, (index, hint)) in visible.into_iter().enumerate() {
                if order > 0 {
                    let line = strip(ui, 1.0).shrink2(vec2(BAR_SIDE, 0.0));
                    ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, palette.border));
                }
                // Flat, as the rows of a list are: the bar is too narrow for cards.
                let frame = Frame::new().inner_margin(Margin::symmetric(BAR_SIDE as i8, 12));
                let shown = ui.push_id(index, |ui| frame.show(ui, |ui| hint_card(ui, hint, &look, service, t))).inner;
                if let Some(action) = shown.inner {
                    actions.push(action);
                }
            }
        })
    });
    app.actions.append(&mut actions);
    // As high as what is in the list, up to where it is scrolled.
    area.top() + shown.content_size.y.min(room)
}

/// What stands under the switch of the bar where the system cannot be relied on, set for a bar this wide.
fn bar_hide_note(app: &EchoApp, ui: &Ui, width: f32) -> Option<std::sync::Arc<egui::Galley>> {
    let text = &app.t().bar_shown_anyway;
    let width = width - 2.0 * BAR_SIDE;
    (app.hiding != Hiding::Kept)
        .then(|| paragraph(ui, text, font(11.5, Weight::Regular), colors(ui).secondary, width, 16.0))
}

/// How high the last part of the bar is: the row with the switch, and the note under it.
fn bar_hide_height(app: &EchoApp, ui: &Ui, width: f32) -> f32 {
    BAR_ROW + bar_hide_note(app, ui, width).map_or(0.0, |note| note.size().y + 12.0)
}

/// The switch that asks the system to keep the bar out of a shared screen. It says what Echo asks for, and where
/// the system does not do it, a note under it says what the others see.
fn bar_hide(app: &mut EchoApp, ui: &Ui, area: Rect) {
    let t = app.t();
    let palette = colors(ui);
    let row = area.with_max_y(area.top() + BAR_ROW);
    let y = row.center().y;
    icon(
        ui.painter(),
        pos2(row.left() + BAR_SIDE + 8.0, y),
        icons::EYE_SLASH,
        16.0,
        IconStyle::Bold,
        palette.secondary,
    );
    let switch = widgets::Switch::new(&t.hide_from_sharing, app.hides_bar());
    let (turned, switch) = switch.show(ui, pos2(row.right() - BAR_SIDE, y), "hide");
    if let Some(on) = turned {
        // From here on it is what the user has said, on this system and on any other.
        app.settings.bar.hidden = Some(on);
        app.act(Action::SaveSettings);
    }
    // After the sign, and clear of the switch.
    let left = row.left() + BAR_SIDE + 16.0 + 8.0;
    let room = switch.left() - 10.0 - left;
    let words = line(ui, &t.hide_from_sharing, font(12.5, Weight::Regular), palette.secondary, room);
    paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(left, y));
    if let Some(note) = bar_hide_note(app, ui, area.width()) {
        let place = paint(ui.painter(), note, Align2::LEFT_TOP, pos2(row.left() + BAR_SIDE, row.bottom()));
        widgets::read_aloud(ui, place, "shown anyway", &t.bar_shown_anyway);
    }
}

fn shortcut(app: &mut EchoApp, ui: &Ui) {
    let help = egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
    // A window above the call keeps the keys: nothing is asked behind it.
    let is_covered = app.settings_section.is_some() || app.project_window.is_some();
    if !is_covered && ui.input_mut(|input| input.consume_shortcut(&help)) {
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
        app.act(Action::SetBar(true));
    }
    let silence = Rect::from_center_size(pos2(small.left() - 8.0 - Tile::SIZE / 2.0, y), Vec2::splat(Tile::SIZE));
    microphone_tile(app, ui, silence);
    // What the call is recorded from and the microphone that every program gets, each with its list. They take
    // what the two sides of the call leave them. Where that is not enough for both names, the microphone is its
    // sign alone: its button stands right next to it. In a window narrower still, so is the sound of the call,
    // and a name that is too long ends in an ellipsis. The pointer and the screen reader are told all of it.
    let mut right = silence.left() - 12.0;
    // What is chosen for each, what the button is called in full, and whether another choice is on its way.
    let both = Chooses::BOTH.map(|which| {
        let (value, is_working) = which.value(app);
        let name = fill(&t.named_value, &[("name", which.word(t)), ("value", &value)]);
        (which, value, name, is_working)
    });
    let natural = |which: Chooses, label: &str| header_choice(which, label).width(ui).min(250.0);
    let sign = natural(Chooses::Microphone, "");
    let [microphone, sound] = [natural(both[0].0, &both[0].1), natural(both[1].0, &both[1].1)];
    // Each wave needs 80 points for the name above it.
    let room = right - left - 2.0 * (80.0 + 24.0) - 8.0;
    let widths = if microphone + sound <= room {
        [(true, microphone), (true, sound)]
    } else if room - sign >= 110.0 {
        [(false, sign), (true, sound.min(room - sign))]
    } else {
        [(false, sign), (false, sign)]
    };
    let mut chosen = None;
    for ((which, value, name, is_working), (is_named, width)) in both.into_iter().zip(widths) {
        let label = if is_named { value.as_str() } else { "" };
        let button = header_choice(which, label).opens(icons::CARET_DOWN, is_working).known_as(which.id(), &name);
        let place = Rect::from_min_max(pos2(right - width, y - 14.0), pos2(right, y + 14.0));
        let response = widgets::hover_text(button.show_in(ui, place), &name);
        if which == Chooses::Source && egui::Popup::is_id_open(ui.ctx(), widgets::popover_id(&response)) {
            // Apps come and go while the call runs.
            app.sources.refresh(ui);
        }
        widgets::dropdown(&response, 280.0, |ui| {
            if let Some(choice) = show_choices(ui, which.choices(app)) {
                chosen = Some(choice);
                // A click closes a menu by itself. The Enter key does not.
                ui.close();
            }
            if let Some(note) = which.note(app) {
                widgets::menu_divider(ui);
                widgets::menu_note(ui, note);
            }
        });
        right = place.left() - 8.0;
    }
    if let Some(choice) = chosen {
        choose(app, choice);
    }
    // Both sides of the call, so that a glance shows that both are heard.
    let width = ((right - 16.0 - left - 24.0) / 2.0).clamp(0.0, 170.0);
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

/// The button of a choice in the header of a call: its sign, what is chosen, and an arrow.
fn header_choice(which: Chooses, label: &str) -> Button<'_> {
    Button::new(label, ButtonKind::Raised).small().icon(which.sign()).opens(icons::CARET_DOWN, false)
}

/// Something needs attention. `side` is how far it keeps from the edges of `area`. Returns where the rest can
/// begin.
fn banner(app: &mut EchoApp, ui: &mut Ui, area: Rect, warning: &Warning, side: f32) -> f32 {
    let palette = colors(ui);
    let width = area.width() - 2.0 * side;
    let text = paragraph(ui, warning.text, font(13.0, Weight::Regular), palette.foreground, width - 24.0, 19.0);
    let height = text.size().y + if warning.is_lost { 20.0 } else { 56.0 };
    let place = Rect::from_min_size(area.min + vec2(side, 12.0), vec2(width, height));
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
        let words = widgets::centered(ui, &text, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        let center = area.center();
        icon(ui.painter(), center - vec2(0.0, 58.0), icons::SPARKLE, 28.0, IconStyle::Light, palette.secondary);
        let place = paint(ui.painter(), words, Align2::CENTER_TOP, center - vec2(0.0, 30.0));
        // Why there are no hints is what the button under it is for. Painted alone, nobody would hear it.
        widgets::read_aloud(ui, place, "problem", &text);
        let button = Rect::from_center_size(pos2(center.x, place.bottom() + 34.0), vec2(150.0, 34.0));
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
    let top = model_row(app, ui);
    let list = Rect::from_min_max(pos2(area.left(), top), pos2(area.right(), area.bottom() - FOOT));
    let foot = Rect::from_min_max(list.left_bottom(), area.max);
    widgets::inside(ui, list, "list", |ui| hint_list(app, ui));
    ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, palette.border));
    widgets::inside(ui, foot.shrink2(vec2(PAD, 14.0)), "ask", |ui| ask(app, ui));
}

/// Under the head of the hints: which model writes them, and what it knows besides the call. Returns where the
/// hints themselves begin.
fn model_row(app: &mut EchoApp, ui: &mut Ui) -> f32 {
    /// As high as the button with the name of the model.
    const ROW: f32 = 28.0;
    /// Between the model and what it knows: side by side, and one above the other.
    const GAP: Vec2 = vec2(8.0, 6.0);
    /// What the model knows, on a line of its own.
    const LINE: f32 = 16.0;
    /// Under the row, before the first hint.
    const BELOW: f32 = 12.0;
    let t = app.t();
    let palette = colors(ui);
    let room = ui.available_width() - 2.0 * PAD;
    // The list of the models has their names for people, and it is what the menu offers. Unless the settings were
    // open, nobody has asked for it since Echo was started. So the row asks: once, and in the background.
    if app.ai.state == ai::State::Unknown {
        app.act(Action::CheckAi(None));
    }
    let name = ai::author(&app.settings, Purpose::Hints, &app.ai.state);
    let spoken = fill(&t.hints_model, &[("name", &name)]);
    // With the edge of a card: the first hint lies right under the row, and the usual outline of a button is
    // hardly seen on the ground of the list.
    let button = Button::new(&name, ButtonKind::Raised).small().on_card();
    let button = button.opens(icons::CARET_DOWN, false).known_as("model", &spoken);
    let wanted = button.width(ui);
    // One model, or none at all: there is nothing to choose from, so the name is no button.
    let is_only_one = matches!(&app.ai.state, ai::State::Ready(models) if models.len() < 2);
    let alone = is_only_one.then(|| line(ui, &name, font(12.0, Weight::Medium), palette.secondary, room));
    let width = alone.as_ref().map_or(wanted.min(room), |alone| alone.size().x);
    let known = app.talk.as_ref().and_then(Talk::known);
    let words = known.map(|known| line(ui, &knows(t, known), font(12.0, Weight::Regular), palette.secondary, room));
    // What does not fit next to the model stands under it.
    let is_beside = words.as_ref().is_none_or(|words| width + GAP.x + words.size().x <= room);
    let row = strip(ui, if is_beside { ROW } else { ROW + GAP.y + LINE } + BELOW);
    let model = Rect::from_min_size(row.min + vec2(PAD, 0.0), vec2(width, ROW));

    if let Some(alone) = alone {
        let place = paint(ui.painter(), alone, Align2::LEFT_CENTER, model.left_center());
        widgets::read_aloud(ui, place, "model", &spoken);
    } else {
        let response = button.show_in(ui, model);
        // A try that has failed is made once more when somebody wants to see the list.
        let opens = response.clicked() && !egui::Popup::is_id_open(ui.ctx(), widgets::popover_id(&response));
        if opens && matches!(app.ai.state, ai::State::Broken(_)) {
            app.act(Action::CheckAi(None));
        }
        let current = ai::model(&app.settings, Purpose::Hints);
        let chosen = model_list(app, ui, &response, current.as_deref());
        // The model that writes the hints already stays, and the call goes on with it undisturbed.
        if let Some(model) = chosen.filter(|model| Some(model) != current.as_ref()) {
            ai::choose(&mut app.settings, Purpose::Hints, model);
            // The running call follows the settings, so it goes over to this model.
            app.act(Action::SaveSettings);
        }
        if wanted > room {
            // The whole name, for a pointer that rests on the one that was cut.
            response.on_hover_text(&name);
        }
    }

    if let Some(words) = words {
        let left_center = if is_beside {
            pos2(model.right() + GAP.x, model.center().y)
        } else {
            pos2(model.left(), model.bottom() + GAP.y + LINE / 2.0)
        };
        match app.call_place().map(|place| place.id.clone()) {
            // The window of the project is where its documents are, and where a folder becomes a project.
            Some(folder) => {
                // Easy to hit: as high as the button next to it, or as the line under the button allows.
                let reach = if is_beside { ROW } else { LINE + GAP.y };
                let place = Align2::LEFT_CENTER.anchor_size(left_center, vec2(words.size().x, reach));
                if widgets::link(ui, place, "knows", words, &t.project_knowledge).clicked() {
                    app.act(Action::OpenProject(folder));
                }
            }
            // A call that goes into no folder has nothing to show.
            None => {
                let said = words.text().to_owned();
                let place = paint(ui.painter(), words, Align2::LEFT_CENTER, left_center);
                widgets::read_aloud(ui, place, "knows", &said);
            }
        }
    }
    row.bottom()
}

/// The list under the button with the name of the model: the models of the connection with the one in use marked,
/// or a quiet line that says why there is nothing to choose from yet. Returns the model that was chosen.
fn model_list(app: &EchoApp, ui: &Ui, button: &Response, current: Option<&str>) -> Option<String> {
    const WIDTH: f32 = 240.0;
    let t = app.t();
    let mut chosen = None;
    match &app.ai.state {
        ai::State::Ready(models) if models.len() > ai::SHORT_LIST => {
            // A service may have hundreds of models, and this runs with every picture of a call. So the list is
            // put together only while somebody looks at it.
            let is_wanted = button.clicked() || egui::Popup::is_id_open(ui.ctx(), widgets::popover_id(button));
            let options = if is_wanted { ai::named(models) } else { Vec::new() };
            let name = models.iter().find(|model| Some(model.id.as_str()) == current).map(|model| model.name.as_str());
            let name = name.or(current).unwrap_or_default();
            let align = egui::RectAlign::BOTTOM_START;
            chosen = widgets::search_list(ui, button, 300.0, align, name, &t.ai_find_model, &options);
        }
        ai::State::Ready(models) => widgets::menu_below(button, WIDTH, |ui| {
            for model in models {
                let is_current = current == Some(model.id.as_str());
                let mark = is_current.then_some(icons::CHECK);
                if (MenuItem { selected: is_current, trailing: mark, ..MenuItem::new(&model.name) }).show(ui) {
                    chosen = Some(model.id.clone());
                    // A click closes a menu by itself. The Enter key does not.
                    ui.close();
                }
            }
        }),
        ai::State::Unknown | ai::State::Checking => {
            widgets::menu_below(button, WIDTH, |ui| widgets::menu_note(ui, &t.models_loading));
        }
        // Why there is no list, in the words that the settings use for it.
        ai::State::Broken(problem) => widgets::menu_below(button, WIDTH, |ui| {
            widgets::menu_note(ui, &ai::explain(problem, ai::service(&app.settings), t));
        }),
    }
    chosen
}

/// What the model of a call knows besides the call itself, in words: "знает 12 документов и 6 созвонов".
fn knows(t: &Strings, known: Known) -> String {
    let counted = |text: &str, n: usize| fill(text, &[("n", &n.to_string())]);
    let (documents, calls) = (counted(&t.documents_count, known.documents), counted(&t.calls_count, known.calls));
    match (known.documents, known.calls) {
        (0, 0) => t.knows_only_call.clone(),
        (_, 0) => fill(&t.knows, &[("what", &documents)]),
        (0, _) => fill(&t.knows, &[("what", &calls)]),
        _ => fill(&t.knows_both, &[("documents", &documents), ("calls", &calls)]),
    }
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
        let text = match (talk.is_looking(), app.settings.ai.auto_hints) {
            (true, _) => &t.hints_looking,
            (false, true) => &t.hints_empty,
            (false, false) => &t.hints_manual,
        };
        let width = (area.width() - 2.0 * PAD).min(300.0);
        let words = widgets::centered(ui, text, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
        let place = paint(ui.painter(), words, Align2::CENTER_CENTER, area.center());
        widgets::read_aloud(ui, place, "no hints", text);
        return;
    }
    let is_looking = talk.is_looking();
    let mut actions = Vec::new();
    ScrollArea::vertical().id_salt("hints").auto_shrink(false).show(ui, |ui| {
        if is_looking {
            // Mostly nothing comes of it. A quiet line says that somebody is at work, and the cards stay where they
            // are read: it takes the place of the gap above them.
            let row = strip(ui, 24.0);
            widgets::waiting_dots(ui, pos2(row.left() + PAD + 3.0, row.center().y - 1.0));
            let words = line(ui, &t.hints_looking, font(12.0, Weight::Regular), palette.secondary, row.width() - 60.0);
            let place =
                paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(row.left() + PAD + 32.0, row.center().y - 2.0));
            widgets::read_aloud(ui, place, "looking", &t.hints_looking);
        }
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
            // The newest one is a little larger, and what was asked stands above it in a quiet line.
            let answer = if is_newest { 15.0 } else { 14.0 };
            let look =
                HintLook { question: font(12.0, Weight::Medium), question_line: 17.0, answer, answer_line: None };
            let shown = ui.push_id(index, |ui| frame.show(ui, |ui| hint_card(ui, hint, &look, service, t))).inner;
            if let Some(action) = shown.inner {
                actions.push(action);
            }
        }
        ui.add_space(8.0);
    });
    app.actions.append(&mut actions);
}

/// How a hint is set: in a card of the panel, or flat in the control bar.
struct HintLook {
    question: FontId,
    /// The height of a line of the question.
    question_line: f32,
    /// The size of the answer.
    answer: f32,
    /// The height of its lines, where a mockup names one.
    answer_line: Option<f32>,
}

fn hint_card(
    ui: &mut Ui,
    hint: &Hint,
    look: &HintLook,
    service: Option<echo_ai::Service>,
    t: &Strings,
) -> Option<Action> {
    let palette = colors(ui);
    ui.set_width(ui.available_width());
    let asked = match &hint.kind {
        Kind::Heard(words) | Kind::Noticed(words) | Kind::Aside(words) => words,
        Kind::Now => &t.what_to_say,
    };
    let moment = text::timestamp(hint.at);
    let time = line(ui, &moment, mono(11.0, Weight::Regular), palette.secondary, 60.0);
    let time_width = time.size().x + 12.0;
    let width = ui.available_width() - time_width;
    let title = paragraph(ui, asked, look.question.clone(), palette.secondary, width, look.question_line);
    // A question of many lines shows its first three.
    let row = strip(ui, title.size().y.min(3.0 * look.question_line));
    paint(&ui.painter().with_clip_rect(row.intersect(ui.clip_rect())), title, Align2::LEFT_TOP, row.min);
    let time = paint(ui.painter(), time, Align2::RIGHT_TOP, row.right_top() + vec2(0.0, 2.0));
    // What was asked and when is only painted. Without these a screen reader would find answers to nothing.
    widgets::read_aloud(ui, row.with_max_x(row.left() + width), "question", asked);
    widgets::read_aloud(ui, time, "time", &moment);
    ui.add_space(6.0);

    let mut action = None;
    if !hint.answer.trim().is_empty() {
        match look.answer_line {
            Some(line) => markdown::show_on_lines(ui, hint.answer.trim(), look.answer, line),
            None => markdown::show(ui, hint.answer.trim(), look.answer),
        };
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
    if let Some(name) = app.key_name(hotkey::Key::Hint) {
        let color = colors(ui).background.gamma_multiply(0.6);
        let key = line(ui, &name, font(11.0, Weight::Regular), color, 100.0);
        paint(ui.painter(), key, Align2::RIGHT_CENTER, pos2(help.right() - 12.0, help.center().y));
    }
    question_field(app, ui, area.with_min_y(area.bottom() - 38.0));
}

/// The field for a question that is typed, with the button that sends it at its right end. Enter sends as well.
fn question_field(app: &mut EchoApp, ui: &mut Ui, field: Rect) {
    let t = app.t();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn what_a_model_knows_is_said_in_the_words_of_the_language() {
        let said = |language: Language, documents, calls| knows(language.strings(), Known { documents, calls });
        let russian = |documents, calls| said(Language::Russian, documents, calls);
        assert_eq!(russian(12, 6), "знает 12 документов и 6 созвонов");
        // One, a few and many, as Russian counts them.
        assert_eq!(russian(1, 1), "знает 1 документ и 1 созвон");
        assert_eq!(russian(2, 2), "знает 2 документа и 2 созвона");
        assert_eq!(russian(5, 5), "знает 5 документов и 5 созвонов");
        assert_eq!(russian(21, 11), "знает 21 документ и 11 созвонов");
        assert_eq!(russian(104, 22), "знает 104 документа и 22 созвона");
        // Only what there is has a number.
        assert_eq!(
            [russian(1, 0), russian(2, 0), russian(5, 0)],
            ["знает 1 документ", "знает 2 документа", "знает 5 документов"]
        );
        assert_eq!(
            [russian(0, 1), russian(0, 2), russian(0, 5)],
            ["знает 1 созвон", "знает 2 созвона", "знает 5 созвонов"]
        );
        assert_eq!(russian(0, 0), "знает только этот разговор");

        for (language, words) in [
            (
                Language::English,
                [
                    "knows 12 documents and 6 calls",
                    "knows 1 document and 1 call",
                    "knows 3 documents",
                    "knows 1 call",
                    "knows only this call",
                ],
            ),
            (
                Language::German,
                [
                    "kennt 12 Dokumente und 6 Gespräche",
                    "kennt 1 Dokument und 1 Gespräch",
                    "kennt 3 Dokumente",
                    "kennt 1 Gespräch",
                    "kennt nur dieses Gespräch",
                ],
            ),
            (
                Language::French,
                [
                    "connaît 12 documents et 6 appels",
                    "connaît 1 document et 1 appel",
                    "connaît 3 documents",
                    "connaît 1 appel",
                    "ne connaît que cet appel",
                ],
            ),
        ] {
            let counted =
                [(12, 6), (1, 1), (3, 0), (0, 1), (0, 0)].map(|(documents, calls)| said(language, documents, calls));
            assert_eq!(counted, words);
        }
    }

    /// Where the words do not fit next to the model, they have a line of their own. At its narrowest the panel
    /// leaves that line 298 points, and the words of a project of many years must still be whole there.
    #[test]
    fn what_a_model_knows_fits_on_one_line_of_the_narrowest_panel_in_every_language() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let width = |text: &str| {
            let (text, font) = (text.to_owned(), font(12.0, Weight::Regular));
            ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, egui::Color32::WHITE).size().x)
        };
        let room = PANEL.start() - 2.0 * PAD;
        for (language, code, _) in Language::ALL {
            let t = language.strings();
            // Eights are the widest digits.
            for (documents, calls) in [(8888, 888), (8888, 0), (0, 888), (0, 0)] {
                let words = knows(t, Known { documents, calls });
                assert!(width(&words) <= room, "{code}: {words:?} is {} wide and has {room}", width(&words));
            }
        }
    }
}
