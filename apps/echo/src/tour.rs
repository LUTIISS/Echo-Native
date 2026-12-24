//! The tour of the window, "Знакомство": seven short stops for somebody who has just put the first steps aside.
//!
//! The real window lies under a dark veil. An opening in the veil shows the thing a stop speaks about, the mode of
//! that thing is open behind it, and a card beside the opening says what it is good for. The stops are data:
//! [`STOPS`]. Where their things are on the screen is told by what draws them, with [`mark`]: the rail and the tabs
//! in `frame.rs`, the project chooser in `chooser.rs`. No place is written down here a second time.
//!
//! Nothing here changes what the window shows. The buttons of the card and the keys push an [`Action::Tour`], and
//! `EchoApp::apply` begins the tour, moves it and ends it.

use std::collections::VecDeque;
use std::time::Duration;

use echo_core::settings::Navigation;
use echo_keys::watch::Gesture;
use egui::emath::{GuiRounding as _, easing};
use egui::{
    Align2, Area, Color32, Event, EventFilter, Frame, Id, Key, Modal, Modifiers, Order, Rect, Sense, Shadow, Stroke,
    StrokeKind, Ui, UiKind, Vec2, pos2, vec2,
};

use crate::app::{Action, EchoApp, Mode};
use crate::dictation::{self, Phase};
use crate::hotkey;
use crate::i18n::{Strings, fill};
use crate::record;
use crate::theme::{RECORDING, VEIL, VEIL_EDGE, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, Feedback, Tile, line, paint, paragraph};

/// What a stop points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The project chooser: at the head of the list, or in the bar with the modes.
    Chooser,
    /// The place of a mode, in the rail or in the bar.
    Mode(Mode),
}

/// What a card says under its heading.
enum Words {
    Plain(fn(&Strings) -> &String),
    /// A picture of the control bar, and the keys of the whole computer as this system calls them.
    Bar,
    /// With the gesture that the settings have chosen.
    Dictation,
}

/// One stop of the tour.
pub struct Stop {
    /// The mode that is open behind the veil. `None` leaves the one in which the tour began.
    pub mode: Option<Mode>,
    /// What the opening shows. Nothing, for a thing that is not in this window.
    pub spots: &'static [Spot],
    heading: fn(&Strings) -> String,
    words: Words,
}

/// The stops, in their order. A mode is called what the rail calls it, so the card and the opening say the same.
pub const STOPS: [Stop; 7] = [
    Stop {
        mode: None,
        spots: &[Spot::Chooser],
        heading: |t| t.project.clone(),
        words: Words::Plain(|t| &t.tour_project),
    },
    Stop {
        mode: Some(Mode::Live),
        spots: &[Spot::Mode(Mode::Live)],
        heading: |t| t.mode_live.clone(),
        words: Words::Plain(|t| &t.tour_live),
    },
    // The control bar is a window of its own, above the others, and only during a call: there is nothing to
    // point at here, so the card shows it.
    Stop { mode: Some(Mode::Live), spots: &[], heading: |t| t.tour_bar_title.clone(), words: Words::Bar },
    Stop {
        mode: Some(Mode::Records),
        spots: &[Spot::Mode(Mode::Records)],
        heading: |t| t.mode_records.clone(),
        words: Words::Plain(|t| &t.tour_records),
    },
    Stop {
        mode: Some(Mode::Media),
        spots: &[Spot::Mode(Mode::Media)],
        heading: |t| t.mode_media.clone(),
        words: Words::Plain(|t| &t.tour_media),
    },
    Stop {
        mode: Some(Mode::Overview),
        spots: &[Spot::Mode(Mode::Overview), Spot::Mode(Mode::Chat)],
        heading: |t| fill(&t.tour_both, &[("first", &t.mode_overview), ("second", &t.mode_chat)]),
        words: Words::Plain(|t| &t.tour_overview_chat),
    },
    Stop {
        mode: Some(Mode::Dictation),
        spots: &[Spot::Mode(Mode::Dictation)],
        heading: |t| t.mode_dictation.clone(),
        words: Words::Dictation,
    },
];

/// What is done to the tour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Asked for in the settings.
    Begin,
    Next,
    Back,
    /// Skipped, or brought to its end.
    End,
}

/// The tour while it is shown.
pub struct Tour {
    at: usize,
    /// The mode in which it began, and whether the list was folded away. Both come back when it ends.
    pub before: (Mode, bool),
    /// It began by itself, after the first steps: it ends where work begins, and says where it is found again.
    pub is_first: bool,
    /// Where the things of the stops are, as they were last drawn.
    places: Vec<(Spot, Rect)>,
    shown: Option<Shown>,
}

/// What the last picture showed of the tour.
#[derive(Clone, Copy)]
struct Shown {
    stop: usize,
    /// Where the opening belongs, and the card that stands beside it.
    opening: Option<Rect>,
    card: Rect,
    /// The opening as it was painted, on its way from `from` since `since`.
    painted: Option<Rect>,
    from: Option<Rect>,
    since: f64,
}

impl Tour {
    pub fn new(mode: Mode, is_list_folded: bool, is_first: bool) -> Self {
        Self { at: 0, before: (mode, is_list_folded), is_first, places: Vec::new(), shown: None }
    }

    /// The stop that is shown, counted from 0.
    pub fn at(&self) -> usize {
        self.at
    }

    pub fn stop(&self) -> &'static Stop {
        &STOPS[self.at]
    }

    pub fn is_at_the_end(&self) -> bool {
        self.at + 1 == STOPS.len()
    }

    /// Goes on to the next stop, or back to the one before. `false` at either end, where there is none.
    pub fn go(&mut self, on: bool) -> bool {
        let to = if on { self.at + 1 } else { self.at.wrapping_sub(1) };
        let is_there = to < STOPS.len();
        if is_there {
            self.at = to;
        }
        is_there
    }

    /// The mode that is open behind the veil.
    pub fn mode(&self) -> Mode {
        self.stop().mode.unwrap_or(self.before.0)
    }

    /// Whether the stop points at something in the list of recordings: the project chooser stands at its head
    /// while the modes are on the left.
    pub fn needs_list(&self, navigation: Navigation) -> bool {
        navigation == Navigation::Left && self.stop().spots.contains(&Spot::Chooser)
    }

    /// Where the opening of the last picture belongs. `None` for a stop without one.
    pub fn opening(&self) -> Option<Rect> {
        self.shown.and_then(|shown| shown.opening)
    }

    /// Where the card stood in the last picture.
    pub fn card(&self) -> Option<Rect> {
        self.shown.map(|shown| shown.card)
    }

    /// The opening as the last picture painted it: on its way for a moment after the stop has changed.
    pub fn painted(&self) -> Option<Rect> {
        self.shown.and_then(|shown| shown.painted)
    }

    /// The place that the stop points at, with a little air around it. `None` if it points at nothing in this
    /// window, or at something that is not drawn in it, or not in it as a whole.
    fn aim(&self, window: Rect) -> Option<Rect> {
        let mut place: Option<Rect> = None;
        for spot in self.stop().spots {
            let (_, marked) = self.places.iter().find(|(marked, _)| marked == spot)?;
            place = Some(place.map_or(*marked, |place| place.union(*marked)));
        }
        Some(place.filter(|place| window.contains_rect(*place))?.expand(AIR).intersect(window))
    }
}

/// Tells the tour where something it may point at has just been drawn. Without a tour nobody listens.
pub fn mark(app: &mut EchoApp, spot: Spot, place: Rect) {
    if let Some(tour) = &mut app.tour {
        tour.places.retain(|(marked, _)| *marked != spot);
        tour.places.push((spot, place));
    }
}

/// Before anything of the window is drawn, the tour takes the keys, so that nothing behind the veil can.
pub fn before_the_screens(app: &mut EchoApp, ui: &Ui) {
    if app.tour.is_none() {
        return;
    }
    // Escape throws a dictation away while one listens or writes. It is meant for that one first.
    let is_dictating = matches!(app.dictation.state().phase, Phase::Opening | Phase::Listening | Phase::Writing);
    let step = ui.input_mut(|input| {
        let mut pressed = |key| input.consume_key(Modifiers::NONE, key);
        let skipped = !is_dictating && pressed(Key::Escape);
        let (on, back) = (pressed(Key::ArrowRight), pressed(Key::ArrowLeft));
        // No other key is meant for anything behind the veil. Enter, the space bar and Tab stay: they belong to
        // the buttons of the card. Letters need a field with the cursor in it, and the cursor cannot leave the card.
        let is_for_the_card = |key: &Key| matches!(key, Key::Enter | Key::Space | Key::Tab | Key::Escape);
        input.events.retain(|event| !matches!(event, Event::Key { key, .. } if !is_for_the_card(key)));
        // A file that is dropped on the window is taken, as the tour itself says. The tour ends before that.
        if skipped || !input.raw.dropped_files.is_empty() {
            Some(Step::End)
        } else if on {
            Some(Step::Next)
        } else {
            back.then_some(Step::Back)
        }
    });
    if let Some(step) = step {
        app.act(Action::Tour(step));
    }
}

/// The card, as wide as it always is.
const CARD: f32 = 340.0;
const PAD: f32 = 20.0;
const INNER: f32 = CARD - 2.0 * PAD;
/// Between the opening and the card, and between the card and the edges of the window.
const GAP: f32 = 12.0;
/// Between the thing in the opening and the veil.
const AIR: f32 = 4.0;
/// The opening is on its way from stop to stop for this long, in seconds.
const GLIDE: f64 = 0.2;
/// The head of the control bar in the picture of it, and a row with a key.
const BAR: f32 = 48.0;
const KEY_ROW: f32 = 24.0;
const BUTTONS: f32 = 32.0;

/// On which side of the opening the card stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Right,
    Left,
    Below,
    Above,
}

/// The sides in the order in which they are tried. Beside a rail that runs down the window the card stands to
/// its right, and under a bar that runs across it.
fn sides(navigation: Navigation) -> [Side; 4] {
    match navigation {
        Navigation::Left => [Side::Right, Side::Left, Side::Below, Side::Above],
        Navigation::Top => [Side::Below, Side::Above, Side::Right, Side::Left],
    }
}

/// Where the card stands: beside the opening, on the first of `sides` that has room for it, never over the
/// opening and never outside `room`. Without an opening, or without room on any side, in the middle.
fn card_place(room: Rect, opening: Option<Rect>, size: Vec2, sides: [Side; 4]) -> Rect {
    let middle = Rect::from_center_size(room.center(), size);
    let Some(opening) = opening else { return middle };
    // Along the edge of the opening the card begins where the opening does, as far as the room lets it.
    let x = opening.left().min(room.right() - size.x).max(room.left());
    let y = opening.top().min(room.bottom() - size.y).max(room.top());
    let beside = |side: Side| {
        let corner = match side {
            Side::Right => pos2(opening.right() + GAP, y),
            Side::Left => pos2(opening.left() - GAP - size.x, y),
            Side::Below => pos2(x, opening.bottom() + GAP),
            Side::Above => pos2(x, opening.top() - GAP - size.y),
        };
        let card = Rect::from_min_size(corner, size);
        room.contains_rect(card).then_some(card)
    };
    let card = sides.into_iter().find_map(beside).unwrap_or(middle);
    // On whole points, so that its edges are sharp.
    Rect::from_min_size(card.min.round(), size)
}

/// The opening on its way: this far from one place to the other. One that appears grows out of its middle, and
/// one that goes shrinks into it.
fn between(from: Option<Rect>, to: Option<Rect>, amount: f32) -> Option<Rect> {
    let point = |place: Rect| Rect::from_center_size(place.center(), Vec2::ZERO);
    let (from, to) = match (from, to) {
        (None, None) => return None,
        (Some(from), None) => (from, point(from)),
        (None, Some(to)) => (point(to), to),
        (Some(from), Some(to)) => (from, to),
    };
    Some(Rect::from_min_max(from.min.lerp(to.min, amount), from.max.lerp(to.max, amount)))
}

/// The veil over the whole window, around a round opening.
fn veil(ui: &Ui, window: Rect, opening: Option<Rect>) {
    let painter = ui.painter();
    // On whole dots of the screen: the pieces of the veil have to meet without a seam and without lying on each
    // other, because the veil lets the window through and would be twice as dark where two pieces did.
    let opening = opening.map(|opening| opening.round_to_pixels(ui.pixels_per_point()).intersect(window));
    let Some(opening) = opening.filter(|opening| opening.width() >= 1.0 && opening.height() >= 1.0) else {
        painter.rect_filled(window, 0, VEIL);
        return;
    };
    // Four rectangles around the opening.
    let (above, below) = (window.with_max_y(opening.top()), window.with_min_y(opening.bottom()));
    let beside = Rect::from_min_max(pos2(window.left(), opening.top()), pos2(window.right(), opening.bottom()));
    for piece in [above, below, beside.with_max_x(opening.left()), beside.with_min_x(opening.right())] {
        painter.rect_filled(piece, 0, VEIL);
    }
    // And in each corner of the opening the piece that makes it round: a ring around the middle of the corner's
    // curve, as much of it as lies in the corner.
    let corner = f32::from(radius::WINDOW).min(opening.width() / 2.0).min(opening.height() / 2.0);
    let inner = opening.shrink(corner);
    let corners = [
        (inner.left_top(), opening.left_top()),
        (inner.right_top(), opening.right_top()),
        (inner.left_bottom(), opening.left_bottom()),
        (inner.right_bottom(), opening.right_bottom()),
    ];
    for (middle, tip) in corners {
        // From the curve of the corner out to beyond its tip, which is 1.41 times as far from the middle.
        let ring = Stroke::new(corner * 0.5, VEIL);
        painter.with_clip_rect(Rect::from_two_pos(middle, tip)).circle_stroke(middle, corner * 1.25, ring);
    }
    painter.rect_stroke(opening, corner, Stroke::new(1.0, VEIL_EDGE), StrokeKind::Outside);
}

/// What a card says, in the language of the window.
struct Said {
    place: String,
    heading: String,
    words: String,
    /// Under a picture of the control bar: a sentence about the keys, and what each of them does with its name.
    bar: Option<(String, Vec<(String, String)>)>,
    /// What a pointer that rests on the way out is told: where the tour is found again.
    again: String,
}

impl Said {
    fn of(app: &EchoApp, tour: &Tour) -> Self {
        let t = app.t();
        let stop = tour.stop();
        let (number, all) = ((tour.at + 1).to_string(), STOPS.len().to_string());
        let (words, bar) = match &stop.words {
            Words::Plain(words) => (words(t).clone(), None),
            Words::Bar => {
                let keys = [
                    (hotkey::Key::Record, &t.tour_key_record),
                    (hotkey::Key::Hint, &t.tour_key_hint),
                    (hotkey::Key::Microphone, &t.microphone),
                    (hotkey::Key::Bar, &t.tour_key_bar),
                ];
                // A key that does nothing right now is not promised: it is switched off, or another program has it.
                let keys: Vec<(String, String)> =
                    keys.into_iter().filter_map(|(key, does)| Some((does.clone(), app.key_name(key)?))).collect();
                let about_keys = if keys.is_empty() {
                    fill(&t.tour_bar_keys_off, &[("section", &t.keys_section)])
                } else {
                    t.tour_bar_keys.clone()
                };
                (t.tour_bar.clone(), Some((about_keys, keys)))
            }
            Words::Dictation => {
                let gesture = dictation::screen::gesture(app);
                let is_tapped = dictation::screen::trigger(gesture).gesture == Gesture::DoubleTap;
                let words = if is_tapped { &t.tour_dictation_twice } else { &t.tour_dictation_hold };
                let key = dictation::screen::key_name(gesture, t, app.dictation_screen.mac);
                (fill(words, &[("key", &key)]), None)
            }
        };
        Self {
            place: fill(&t.tour_place, &[("n", &number), ("all", &all)]),
            heading: (stop.heading)(t),
            words,
            bar,
            again: again(t),
        }
    }
}

/// Where the tour is found again, in the words of the window.
pub fn again(t: &Strings) -> String {
    fill(&t.tour_again, &[("settings", &t.settings), ("section", &t.about_section)])
}

/// Draws the veil and the card above everything else in the window.
pub fn show(app: &mut EchoApp, ui: &Ui) {
    let Some(tour) = &app.tour else { return };
    let t = app.t();
    let palette = colors(ui);
    let said = Said::of(app, tour);
    let (at, before, is_at_the_end) = (tour.at, tour.shown, tour.is_at_the_end());
    let window = ui.ctx().content_rect();
    let opening = tour.aim(window);

    // What the card says is laid out first: how high that is decides where the card has room.
    let quiet = |words: &str| paragraph(ui, words, font(14.0, Weight::Regular), palette.secondary, INNER, 21.0);
    let heading = paragraph(ui, &said.heading, font(17.0, Weight::Semibold), palette.foreground, INNER, 22.0);
    let words = quiet(&said.words);
    let about_keys = said.bar.as_ref().map(|(about, keys)| (quiet(about), about, keys));
    let extra = about_keys.as_ref().map_or(0.0, |(about, _, keys)| {
        let rows = if keys.is_empty() { 0.0 } else { 8.0 + KEY_ROW * keys.len() as f32 };
        14.0 + BAR + 14.0 + about.size().y + rows
    });
    let height = PAD + 16.0 + 6.0 + heading.size().y + 8.0 + words.size().y + extra + 20.0 + BUTTONS + PAD;
    let card = card_place(window.shrink(GAP), opening, vec2(CARD, height.ceil()), sides(app.settings.navigation));

    // The opening sets out from where the last picture had it when the stop has changed. A window that changes
    // its size takes the opening along at once.
    let now = ui.input(|input| input.time);
    let (from, since) = match before {
        Some(shown) if shown.stop != at => (shown.painted, now),
        Some(shown) => (shown.from, shown.since),
        None => (opening, f64::NEG_INFINITY),
    };
    let moved = ((now - since) / GLIDE).clamp(0.0, 1.0) as f32;
    // Only the eye follows the movement. The card is where it belongs from the first picture on, and so is every
    // button on it.
    let painted = if moved < 1.0 { between(from, opening, easing::cubic_out(moved)) } else { opening };
    if moved < 1.0 {
        widgets::keep_moving(ui);
    }

    // A layer above the screens, as a question has it: nothing under it takes the pointer or the focus. It
    // stands where the card is and has a name, so whoever listens to the screen hears what has come over the window.
    let id = Id::unique("tour");
    let area = Area::new(id).kind(UiKind::Modal).sense(Sense::hover()).order(Order::Foreground);
    let area = area.fixed_pos(card.min).accessible_name(&t.tour_title);
    let layer = Modal::new(id).area(area).frame(Frame::NONE).backdrop_color(Color32::TRANSPARENT);
    let step = layer.show(ui.ctx(), |ui| {
        ui.allocate_exact_size(card.size(), Sense::hover());
        veil(ui, window, painted);
        // The shadow is short: the opening is twelve points away, and nothing may darken what it shows.
        let shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(70) };
        ui.painter().add(shadow.as_shape(card, radius::WINDOW));
        let edge = Stroke::new(1.0, palette.border_strong);
        ui.painter().rect(card, radius::WINDOW, palette.surface_raised, edge, StrokeKind::Inside);

        let left = card.left() + PAD;
        let mut top = card.top() + PAD;
        // Everything on the card is painted, so each part is given a place for whoever listens to the screen.
        let say = |ui: &Ui, galley, id: &str, text: &str, top: f32| {
            let place = paint(ui.painter(), galley, Align2::LEFT_TOP, pos2(left, top));
            widgets::read_aloud(ui, place, id, text);
            place.bottom()
        };
        let place = line(ui, &said.place, font(12.0, Weight::Medium), palette.secondary, INNER);
        say(ui, place, "place", &said.place, top);
        top += 16.0 + 6.0;
        top = say(ui, heading, "heading", &said.heading, top) + 8.0;
        top = say(ui, words, "words", &said.words, top);
        if let Some((about, about_words, keys)) = about_keys {
            top += 14.0;
            bar_picture(ui, Rect::from_min_size(pos2(left, top), vec2(INNER, BAR)));
            top += BAR + 14.0;
            top = say(ui, about, "about keys", about_words, top);
            if !keys.is_empty() {
                top += 8.0;
            }
            for (index, (does, key)) in keys.iter().enumerate() {
                let row = Rect::from_min_size(pos2(left, top), vec2(INNER, KEY_ROW));
                let key_name = line(ui, key, mono(12.0, Weight::Medium), palette.foreground, INNER);
                let name = paint(ui.painter(), key_name, Align2::RIGHT_CENTER, row.right_center());
                let room = name.left() - 12.0 - row.left();
                let does_what = line(ui, does, font(13.0, Weight::Regular), palette.foreground, room);
                paint(ui.painter(), does_what, Align2::LEFT_CENTER, row.left_center());
                // Both are painted. Whoever listens hears them as one: what the key does, and what to press.
                let both = fill(&t.named_value, &[("name", does), ("value", key)]);
                widgets::read_aloud(ui, row, ("key", index), &both);
                top += KEY_ROW;
            }
        }

        // The way out on the left, quiet. The way on is the last button on the right, where the eye ends.
        let buttons = Rect::from_min_size(pos2(left, card.bottom() - PAD - BUTTONS), vec2(INNER, BUTTONS));
        let mut step = None;
        let mut ids = Vec::new();
        if !is_at_the_end {
            let skip = line(ui, &t.tour_skip, font(13.0, Weight::Regular), palette.secondary, INNER / 2.0);
            let place = Rect::from_min_size(buttons.min, vec2(skip.size().x, BUTTONS));
            let skip = widgets::link(ui, place, "skip", skip, &said.again);
            ids.push(skip.id);
            if skip.clicked() {
                step = Some(Step::End);
            }
        }
        let (label, forward) = if is_at_the_end { (&t.tour_start, Step::End) } else { (&t.tour_next, Step::Next) };
        let next = Button::new(label, ButtonKind::Primary).dialog();
        let next_place = buttons.with_min_x(buttons.right() - next.width(ui));
        if at > 0 {
            let back = Button::new(&t.back, ButtonKind::Outline).dialog().on_card();
            let place = Rect::from_min_max(
                pos2(next_place.left() - 8.0 - back.width(ui), buttons.top()),
                pos2(next_place.left() - 8.0, buttons.bottom()),
            );
            let back = back.show_in(ui, place);
            ids.push(back.id);
            if back.clicked() {
                step = Some(Step::Back);
            }
        }
        let next = next.show_in(ui, next_place);
        ids.push(next.id);
        // Whoever comes to the button with the keys, or listens to the screen, hears the whole stop there.
        let whole = format!("{}. {} {}", said.heading, said.words, said.place);
        ui.ctx().accesskit_node_builder(next.id, |node| node.set_description(whole));
        if next.clicked() {
            step = Some(forward);
        }

        // The focus stands on the way on, and stays on the card.
        let focused = ui.memory(|memory| memory.focused());
        if !focused.is_some_and(|focused| ids.contains(&focused)) {
            next.request_focus();
        }
        // The arrows walk through the stops and Escape ends the tour. Neither of them is egui's to move the
        // focus with, or to take it away.
        let kept = EventFilter { horizontal_arrows: true, escape: true, ..EventFilter::default() };
        ui.memory_mut(|memory| ids.iter().for_each(|id| memory.set_focus_lock_filter(*id, kept)));
        step
    });

    if let Some(tour) = &mut app.tour {
        tour.shown = Some(Shown { stop: at, opening, card, painted, from, since });
    }
    if let Some(step) = step.inner {
        app.act(Action::Tour(step));
    }
}

/// The head of the control bar as a call has it, to be looked at: the sign of recording, the time, the sound,
/// and its four buttons. Drawn with what the bar is drawn with, so it looks like the real one in either theme.
fn bar_picture(ui: &Ui, place: Rect) {
    const GAP: f32 = 8.0;
    let palette = colors(ui);
    let shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(56) };
    ui.painter().add(shadow.as_shape(place, radius::LG));
    let edge = Stroke::new(1.0, palette.border_strong);
    ui.painter().rect(place, radius::LG, palette.chrome, edge, StrokeKind::Inside);
    let y = place.center().y;
    ui.painter().circle_filled(pos2(place.left() + 14.0 + 4.0, y), 4.0, RECORDING);
    let time = record::clock(Duration::from_secs(12 * 60 + 48));
    let time = line(ui, &time, mono(15.0, Weight::Semibold), palette.foreground, 120.0);
    let time = paint(ui.painter(), time, Align2::LEFT_CENTER, pos2(place.left() + 14.0 + 8.0 + GAP, y));
    let sound: VecDeque<f32> = [0.02, 0.07, 0.3, 0.12, 0.5, 0.2, 0.06, 0.35, 0.7, 0.16].into();
    record::wave(
        ui,
        Rect::from_min_size(pos2(time.right() + GAP + 4.0, y - 8.0), vec2(40.0, 16.0)),
        &sound,
        palette.foreground,
    );
    // From the right end, as in the bar: stop, open, hint, microphone.
    let tiles = [
        Tile::pictured(ButtonKind::Destructive, None),
        Tile::pictured(ButtonKind::Raised, Some(icons::CARET_DOWN)),
        Tile::pictured(ButtonKind::Primary, Some(icons::SPARKLE)),
        Tile::pictured(ButtonKind::Raised, Some(icons::MICROPHONE)),
    ];
    let at_rest = Feedback { hover: 0.0, press: 0.0 };
    for (index, tile) in tiles.iter().enumerate() {
        let right = place.right() - 8.0 - index as f32 * (Tile::SIZE + GAP);
        let rect =
            Rect::from_min_max(pos2(right - Tile::SIZE, y - Tile::SIZE / 2.0), pos2(right, y + Tile::SIZE / 2.0));
        tile.paint(ui, rect, &at_rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Rect = Rect::from_min_max(pos2(12.0, 12.0), pos2(708.0, 468.0));
    const SIZE: Vec2 = vec2(CARD, 220.0);

    fn placed(opening: Rect, navigation: Navigation) -> Rect {
        card_place(ROOM, Some(opening), SIZE, sides(navigation))
    }

    #[test]
    fn the_card_stands_beside_the_opening_where_there_is_room_and_never_over_it_or_outside_the_window() {
        // A mode in the rail, at the left edge: to its right, beginning at its upper edge.
        let rail = Rect::from_min_max(pos2(2.0, 62.0), pos2(66.0, 120.0));
        let card = placed(rail, Navigation::Left);
        assert_eq!((card.left(), card.top()), (rail.right() + GAP, rail.top()));
        // The lowest mode of a low window: still to its right, and moved up until it is inside.
        let low = Rect::from_min_max(pos2(2.0, 400.0), pos2(66.0, 458.0));
        let card = placed(low, Navigation::Left);
        assert_eq!((card.left(), card.bottom()), (low.right() + GAP, ROOM.bottom()));
        // A tab in the bar across the top: under it, beginning at its left edge.
        let tab = Rect::from_min_max(pos2(200.0, 6.0), pos2(270.0, 42.0));
        let card = placed(tab, Navigation::Top);
        assert_eq!((card.left(), card.top()), (tab.left(), tab.bottom() + GAP));
        // The chooser at the right end of that bar: under it, and moved left until it is inside.
        let chooser = Rect::from_min_max(pos2(560.0, 6.0), pos2(700.0, 42.0));
        let card = placed(chooser, Navigation::Top);
        assert_eq!((card.right(), card.top()), (ROOM.right(), chooser.bottom() + GAP));
        // Something at the right edge has no room to its right: the card goes to its left.
        let right = Rect::from_min_max(pos2(640.0, 100.0), pos2(704.0, 160.0));
        assert_eq!(placed(right, Navigation::Left).right(), right.left() - GAP);
        // Something at the lower edge has no room under it: the card goes above.
        let foot = Rect::from_min_max(pos2(200.0, 420.0), pos2(300.0, 464.0));
        assert_eq!(placed(foot, Navigation::Top).bottom(), foot.top() - GAP);
        for opening in [rail, low, tab, chooser, right, foot] {
            for navigation in [Navigation::Left, Navigation::Top] {
                let card = placed(opening, navigation);
                assert!(ROOM.contains_rect(card), "{opening:?} {navigation:?}: {card:?}");
                assert!(!card.intersects(opening), "{opening:?} {navigation:?}: {card:?}");
            }
        }
        // Nothing to point at, or an opening that leaves no room on any side: in the middle of the window.
        assert_eq!(card_place(ROOM, None, SIZE, sides(Navigation::Left)).center(), ROOM.center());
        assert_eq!(placed(ROOM.shrink(40.0), Navigation::Left).center(), ROOM.center());
    }

    #[test]
    fn an_opening_that_appears_grows_out_of_its_middle_and_one_that_goes_shrinks_into_it() {
        let here = Rect::from_min_max(pos2(0.0, 0.0), pos2(40.0, 20.0));
        let there = Rect::from_min_max(pos2(100.0, 100.0), pos2(180.0, 140.0));
        assert_eq!(between(Some(here), Some(there), 0.0), Some(here));
        assert_eq!(between(Some(here), Some(there), 1.0), Some(there));
        let halfway = between(Some(here), Some(there), 0.5).unwrap();
        assert_eq!((halfway.min, halfway.max), (pos2(50.0, 50.0), pos2(110.0, 80.0)));
        let going = between(Some(here), None, 0.5).unwrap();
        assert_eq!((going.center(), going.size()), (here.center(), here.size() / 2.0));
        let coming = between(None, Some(there), 0.25).unwrap();
        assert_eq!((coming.center(), coming.size()), (there.center(), there.size() / 4.0));
        assert_eq!(between(None, None, 0.5), None);
    }

    /// The tour goes through all the stops and stops at both ends. What a stop opens and points at is data, and
    /// this is what the data has to say.
    #[test]
    fn the_stops_open_the_mode_they_speak_about_and_point_at_its_place() {
        let mut tour = Tour::new(Mode::Media, true, false);
        let mut seen = Vec::new();
        loop {
            seen.push((tour.mode(), tour.stop().spots.to_vec()));
            if !tour.go(true) {
                break;
            }
        }
        let mode = |mode: Mode| vec![Spot::Mode(mode)];
        assert_eq!(
            seen,
            [
                // The chooser is there in every mode, so the mode in which the tour began stays open.
                (Mode::Media, vec![Spot::Chooser]),
                (Mode::Live, mode(Mode::Live)),
                // The control bar belongs to a call, and is not in this window.
                (Mode::Live, vec![]),
                (Mode::Records, mode(Mode::Records)),
                (Mode::Media, mode(Mode::Media)),
                (Mode::Overview, vec![Spot::Mode(Mode::Overview), Spot::Mode(Mode::Chat)]),
                (Mode::Dictation, mode(Mode::Dictation)),
            ]
        );
        assert!(tour.is_at_the_end() && tour.at() == 6);
        assert!(!tour.go(true) && tour.at() == 6, "there is nothing after the last stop");
        while tour.go(false) {}
        assert!(tour.at() == 0 && !tour.go(false), "and nothing before the first");
        // Every mode of the window is spoken about, so a new one does not go unmentioned.
        for mode in Mode::ALL {
            assert!(STOPS.iter().any(|stop| stop.spots.contains(&Spot::Mode(mode))), "{mode:?}");
        }
        // The list is needed for the chooser at its head, and only while the modes are on the left.
        assert!(tour.needs_list(Navigation::Left) && !tour.needs_list(Navigation::Top));
        tour.go(true);
        assert!(!tour.needs_list(Navigation::Left));
    }
}
