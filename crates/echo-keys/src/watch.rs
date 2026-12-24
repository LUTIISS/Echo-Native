//! Gestures on modifier keys, while any program is in front.
//!
//! A combination with an ordinary key, such as Ctrl+Option+Space, is registered with the system by the `global-hotkey`
//! crate, and so is a single function key. What that crate cannot do is here: a modifier alone. Two gestures are told
//! ([`Gesture`]): two quick taps, and the key held down by itself.
//!
//! [`Recognizer`] decides what is a gesture. It is fed with keys that go down and up and with the time, and knows no
//! system, so the tests feed it made-up keys. `macos.rs` and `windows.rs` feed it the real ones on a thread of their
//! own: see [`start`].
//!
//! `cargo run -p echo-keys --example keys -- --watch` prints the gestures of ten seconds.
//!
//! # What counts as a gesture
//!
//! - **The modifier is pressed alone.** No other key and no button of the mouse is down when it goes down, and none
//!   goes down or up until it is released. Option+E, Alt+Tab, Shift with letters and both modifiers of Ctrl+Option+H
//!   are typing, and nothing is told about them.
//! - **A double tap begins when the second press goes down** and ends when that press comes up. The first press may
//!   last as long as [`Timing::tap`] and no longer, and the second one has to follow within [`Timing::gap`].
//!   [`Event::held`] at the end is the length of the second press, which tells "tapped twice" from "tapped twice and
//!   held".
//! - **A hold begins after [`Timing::hold`]**, not with the press: a modifier that is used for typing is followed by
//!   its key sooner than that, and then nothing begins. [`Event::held`] says how long the key had been down when the
//!   hold began, so an app that keeps the last moments of sound can go back that far.
//! - **[`Phase::Cancelled`] is the end that nobody meant.** Another key or a click came while the gesture was on, so
//!   the user is typing after all. What was heard until then is better thrown away than typed.
//!
//! # What the caller has to know
//!
//! - **An event waits in the channel** until somebody takes it. Nothing here wakes a window: take the events on a
//!   thread that asks the window to draw, or look into the channel wherever the app works without its window.
//! - **A Mac** is listened to with an event tap that only listens: what `CGEvent.h` calls a passive listener, next
//!   to the active filter that may change an event or throw it away. It cannot hold a key back from the program that
//!   the user types into. It needs the permission that [`crate::permission`] calls `Watching`, and [`start`] fails
//!   without it.
//! - **A password field hides the keys** on a Mac, from every program. No gesture is seen until the field lets go:
//!   [`keys_are_hidden`] tells. Terminal has a setting, "Secure Keyboard Entry", that does the same all the time.
//! - **The globe key** (Fn) is told by a Mac's own keyboards only. The system acts on a tap of it as well, unless
//!   "Press globe key to" in the keyboard settings is "Do Nothing".
//! - **Windows** is listened to with Raw Input, which hands out copies of the keys and is not in their way either.
//!   Microsoft's page on the other way, the low-level hook, says so: a hook that is slow holds every key up and is
//!   removed without a word, and "in most cases ... it should monitor raw input instead". Windows lets one window
//!   of a program get the keyboard this way, so Echo's main window stops getting it: winit registers it for device
//!   events, which eframe does not read. Asking winit for those events later (`listen_device_events`) would take the
//!   keyboard away from here.
//! - **On Windows a tap of Alt goes to the menu of the program in front, and the Windows key opens Start.** Control
//!   and Shift do nothing by themselves. The right Alt of a German or French keyboard is AltGr, a key for typing.
//!   Windows presses a Control together with it, and if Raw Input tells that Control as well, the key is never
//!   alone. Nobody has tried.
//! - **A program that runs as administrator** takes no keys from a program that does not, as `SendInput` documents.
//!   Whether its keys are told to such a program is not documented, and nobody has tried: count on no gesture
//!   while it is in front.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::permission::{self, Denied, Permission, State};
use crate::system;

/// A modifier key, by what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    /// Option on a Mac, Alt on Windows.
    Option,
    Control,
    Shift,
    /// Command on a Mac, the Windows key on Windows.
    Command,
    /// Fn, the key with the globe on a Mac's own keyboards. Other keyboards keep it to themselves, and Windows is
    /// never told about it.
    Globe,
}

/// Where on the keyboard a modifier sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

/// What the user does with the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Gesture {
    /// Two quick taps. The second one may be held.
    DoubleTap,
    /// The key held down by itself, for push to talk.
    Hold,
}

/// A gesture that the app wants to hear about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Trigger {
    pub gesture: Gesture,
    pub modifier: Modifier,
    /// `None` takes the key on either side. The globe key counts as a left one.
    pub side: Option<Side>,
}

impl Trigger {
    /// Two taps of a modifier on either side.
    pub const fn double_tap(modifier: Modifier) -> Self {
        Self { gesture: Gesture::DoubleTap, modifier, side: None }
    }

    /// A modifier on either side, held alone.
    pub const fn hold(modifier: Modifier) -> Self {
        Self { gesture: Gesture::Hold, modifier, side: None }
    }

    /// The same gesture, with the key on one side only.
    pub const fn on(self, side: Side) -> Self {
        Self { side: Some(side), ..self }
    }

    fn takes(&self, modifier: Modifier, side: Side) -> bool {
        self.modifier == modifier && self.side.is_none_or(|wanted| wanted == side)
    }
}

/// Option twice, the gesture that dictation starts with unless the user has chosen another.
impl Default for Trigger {
    fn default() -> Self {
        Self::double_tap(Modifier::Option)
    }
}

/// What has happened to a gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The second press of a double tap went down, or a key has been held alone for long enough.
    Began,
    /// The key came up.
    Ended,
    /// Another key came while the gesture was on. See the head of this file.
    Cancelled,
}

/// A gesture has begun or is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub trigger: Trigger,
    pub phase: Phase,
    /// How long the key has been down. When a hold begins, this is the time it had to wait. When a gesture ends,
    /// it is the whole press.
    pub held: Duration,
}

/// How quick a tap is, and how patient a hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// A press that lasts longer is not a tap.
    pub tap: Duration,
    /// The second tap begins this soon after the first one has ended.
    pub gap: Duration,
    /// A key that is held alone counts after this long. Zero begins with the press, and then every Option+E begins
    /// and is cancelled.
    pub hold: Duration,
}

/// From the first press to the second one, the two limits give as much time as a double click gets on both systems,
/// half a second, and a little more. A hold waits as long as keyboards that give one key two jobs wait by default
/// (the "tapping term" of QMK): whoever types Option+E presses the E sooner.
impl Default for Timing {
    fn default() -> Self {
        Self { tap: Duration::from_millis(300), gap: Duration::from_millis(300), hold: Duration::from_millis(200) }
    }
}

/// A key as a system reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A modifier and its side. The globe key is a left one.
    Modifier(Modifier, Side),
    /// Any other key or a button of the mouse. The number only tells one from another.
    Other(u32),
}

/// Which way a key went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Down,
    Up,
}

/// Decides what is a gesture. It is told which key went down or up and when, and answers with the events that follow
/// from that. The time is a span since any moment that stays the same, such as the start of the computer.
pub struct Recognizer {
    triggers: Vec<Trigger>,
    timing: Timing,
    /// Every key that is down, as far as anybody has told.
    down: Vec<Key>,
    press: Option<Press>,
    /// A tap that is over and may be the first of two: its key, and when it came up.
    tap: Option<(Modifier, Side, Duration)>,
}

/// A modifier that went down while nothing else was down. Only such a press can be a gesture.
struct Press {
    modifier: Modifier,
    side: Side,
    since: Duration,
    /// Another key has joined, so this press is typing and nothing else any more.
    spoiled: bool,
    /// A hold is still to begin, once the key has been down for long enough.
    waiting: bool,
    /// The gestures that began with this press and have to end with it.
    begun: Vec<Trigger>,
}

impl Recognizer {
    pub fn new(triggers: &[Trigger], timing: Timing) -> Self {
        Self { triggers: triggers.to_vec(), timing, down: Vec::new(), press: None, tap: None }
    }

    /// A key went down or up. Windows says "down" again and again while a key is held, and that is fed as it comes.
    pub fn feed(&mut self, key: Key, motion: Motion, at: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        // Whatever was due before this key happens before it, also when nobody has asked in time.
        self.advance(at, &mut events);
        match (key, motion) {
            (Key::Modifier(modifier, side), Motion::Down) => self.modifier_down(modifier, side, at, &mut events),
            (Key::Modifier(modifier, side), Motion::Up) => self.modifier_up(modifier, side, at, &mut events),
            (Key::Other(_), Motion::Down) => {
                if !self.down.contains(&key) {
                    self.down.push(key);
                }
                self.typed(at, &mut events);
            }
            (Key::Other(_), Motion::Up) => {
                self.down.retain(|known| *known != key);
                self.typed(at, &mut events);
            }
        }
        events
    }

    /// These modifier keys are down and no others: what a Mac says with every change of one of them. A release that
    /// was never told, because a password field had the keyboard, is made up for here.
    pub fn set_modifiers(&mut self, down: &[(Modifier, Side)], at: Duration) -> Vec<Event> {
        let is_gone = |key: &Key| matches!(key, Key::Modifier(modifier, side) if !down.contains(&(*modifier, *side)));
        let gone: Vec<Key> = self.down.iter().copied().filter(is_gone).collect();
        let mut events = Vec::new();
        for key in gone {
            events.extend(self.feed(key, Motion::Up, at));
        }
        for (modifier, side) in down {
            events.extend(self.feed(Key::Modifier(*modifier, *side), Motion::Down, at));
        }
        events
    }

    /// The moment at which something will happen without a key: a hold begins. Whoever feeds the keys calls
    /// [`Recognizer::wake`] then.
    pub fn deadline(&self) -> Option<Duration> {
        let press = self.press.as_ref().filter(|press| press.waiting)?;
        Some(press.since + self.timing.hold)
    }

    /// Time has passed. Asking too early or too often does no harm.
    pub fn wake(&mut self, now: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        self.advance(now, &mut events);
        events
    }

    /// The keys were out of sight for a while, so nobody knows what is down. What had begun is cancelled.
    pub fn forget(&mut self, at: Duration) -> Vec<Event> {
        let mut events = Vec::new();
        self.typed(at, &mut events);
        self.down.clear();
        self.press = None;
        events
    }

    /// The keys that are down as far as anybody has told. A system that can be asked about a single key checks them
    /// before a new press, and feeds the release of every one that is not down any more.
    pub fn held(&self) -> &[Key] {
        &self.down
    }

    fn modifier_down(&mut self, modifier: Modifier, side: Side, at: Duration, events: &mut Vec<Event>) {
        let key = Key::Modifier(modifier, side);
        if self.down.contains(&key) {
            // The key is held, and Windows says so once more.
            return;
        }
        let alone = self.down.is_empty();
        self.down.push(key);
        // A second key makes a combination of whatever is pressed, and nothing of a tap before it.
        self.spoil(at, events);
        let earlier = self.tap.take();
        if !alone {
            return;
        }
        let mut begun = Vec::new();
        if let Some((first, first_side, ended)) = earlier
            && at.saturating_sub(ended) <= self.timing.gap
        {
            let pairs = self.triggers.iter().filter(|trigger| {
                trigger.gesture == Gesture::DoubleTap
                    && trigger.takes(first, first_side)
                    && trigger.takes(modifier, side)
            });
            begun.extend(pairs.copied());
        }
        events.extend(begun.iter().map(|trigger| Event {
            trigger: *trigger,
            phase: Phase::Began,
            held: Duration::ZERO,
        }));
        // One press is one gesture: the second tap of a pair is not a hold as well.
        let waiting = begun.is_empty() && self.triggers.iter().any(|trigger| is_hold_of(trigger, modifier, side));
        self.press = Some(Press { modifier, side, since: at, spoiled: false, waiting, begun });
        // A hold that waits for nothing begins with the press.
        self.advance(at, events);
    }

    fn modifier_up(&mut self, modifier: Modifier, side: Side, at: Duration, events: &mut Vec<Event>) {
        self.down.retain(|known| *known != Key::Modifier(modifier, side));
        let Some(press) = self.press.take_if(|press| press.modifier == modifier && press.side == side) else {
            // The other key of a combination, or one that was down before anybody listened.
            self.typed(at, events);
            return;
        };
        if press.spoiled {
            return;
        }
        let held = at.saturating_sub(press.since);
        // A short press that began nothing is a tap, and may be the first of two.
        if press.begun.is_empty() && held <= self.timing.tap {
            self.tap = Some((modifier, side, at));
        }
        events.extend(press.begun.into_iter().map(|trigger| Event { trigger, phase: Phase::Ended, held }));
    }

    /// Something that is not a gesture has happened: a key, a click, a second modifier.
    fn typed(&mut self, at: Duration, events: &mut Vec<Event>) {
        self.spoil(at, events);
        self.tap = None;
    }

    fn spoil(&mut self, at: Duration, events: &mut Vec<Event>) {
        let Some(press) = self.press.as_mut().filter(|press| !press.spoiled) else { return };
        press.spoiled = true;
        press.waiting = false;
        let held = at.saturating_sub(press.since);
        events.extend(press.begun.drain(..).map(|trigger| Event { trigger, phase: Phase::Cancelled, held }));
    }

    /// Lets a hold begin when its time has come.
    fn advance(&mut self, now: Duration, events: &mut Vec<Event>) {
        let Some(press) = self.press.as_mut().filter(|press| press.waiting) else { return };
        if now < press.since + self.timing.hold {
            return;
        }
        press.waiting = false;
        let (modifier, side, held) = (press.modifier, press.side, now.saturating_sub(press.since));
        for trigger in self.triggers.iter().filter(|trigger| is_hold_of(trigger, modifier, side)) {
            press.begun.push(*trigger);
            events.push(Event { trigger: *trigger, phase: Phase::Began, held });
        }
    }
}

fn is_hold_of(trigger: &Trigger, modifier: Modifier, side: Side) -> bool {
    trigger.gesture == Gesture::Hold && trigger.takes(modifier, side)
}

/// What a Mac says when a modifier key changes, in an event of the kind `kCGEventFlagsChanged`.
#[cfg(any(target_os = "macos", test))]
pub(crate) mod mac {
    use super::{Modifier, Side};

    /// A modifier with its bits in the flags of an event and the numbers of its two keys. The first bit says that
    /// one of the keys is down. The next two say which: `IOLLEvent.h` of IOKit calls them device dependent, and a
    /// keyboard sets them. The numbers are the virtual key codes of `Events.h`.
    const KEYS: [(Modifier, u64, u64, u64, u16, u16); 4] = [
        (Modifier::Shift, 0x2_0000, 0x2, 0x4, 56, 60),
        (Modifier::Control, 0x4_0000, 0x1, 0x2000, 59, 62),
        (Modifier::Option, 0x8_0000, 0x20, 0x40, 58, 61),
        (Modifier::Command, 0x10_0000, 0x8, 0x10, 55, 54),
    ];
    const GLOBE: u64 = 0x80_0000;
    /// The key code of the globe key.
    const GLOBE_KEY: u16 = 63;

    /// Whether a key code belongs to a modifier that is told here. Caps Lock changes the flags too and is none.
    pub(crate) fn is_modifier(key_code: u16) -> bool {
        key_code == GLOBE_KEY || KEYS.iter().any(|(.., left, right)| key_code == *left || key_code == *right)
    }

    /// The modifier keys that are down after a change. `before` is what was down until now: it is only asked when
    /// the event does not say the side, which is how a program that makes up keys may send it.
    pub(crate) fn modifiers(flags: u64, key_code: u16, before: &[(Modifier, Side)]) -> Vec<(Modifier, Side)> {
        let mut down = Vec::new();
        for (modifier, either, left, right, left_key, right_key) in KEYS {
            if flags & either == 0 {
                continue;
            }
            let (mut is_left, mut is_right) = (flags & left != 0, flags & right != 0);
            if !is_left && !is_right {
                (is_left, is_right) =
                    (before.contains(&(modifier, Side::Left)), before.contains(&(modifier, Side::Right)));
                if key_code == left_key {
                    is_left = !is_left;
                } else if key_code == right_key {
                    is_right = !is_right;
                }
                // The event says that one of the two is down. If that is not the key that has just changed, it is
                // the other one.
                if !is_left && !is_right {
                    (is_left, is_right) = (key_code != left_key, key_code == left_key);
                }
            }
            if is_left {
                down.push((modifier, Side::Left));
            }
            if is_right {
                down.push((modifier, Side::Right));
            }
        }
        if flags & GLOBE != 0 {
            down.push((Modifier::Globe, Side::Left));
        }
        down
    }
}

/// What Windows says about a key through Raw Input, in a `RAWKEYBOARD`.
#[cfg(any(windows, test))]
pub(crate) mod win {
    use std::time::Duration;

    use super::{Key, Modifier, Motion, Side};

    /// `RI_KEY_BREAK`: the key came up.
    const BREAK: u16 = 1;
    /// `RI_KEY_E0`: the code of the key has a prefix, which is how the right Control and the right Alt differ from
    /// the left ones.
    const E0: u16 = 2;
    /// `RI_KEY_E1`: the other prefix. Only Pause has it, and its code is the one of Control.
    const E1: u16 = 4;
    /// `KEYBOARD_OVERRUN_MAKE_CODE`: more keys are down than the keyboard can tell.
    const OVERRUN: u16 = 0xFF;
    const RIGHT_SHIFT: u16 = 0x36;

    /// The key of a report, and which way it went. `None` for what the documentation of `RAWKEYBOARD` tells a
    /// program to leave out: an overrun, and the made-up halves of keys that send two codes, which have no virtual
    /// key.
    pub(crate) fn key(virtual_key: u16, make_code: u16, flags: u16) -> Option<(Key, Motion)> {
        if make_code == OVERRUN || virtual_key == 0 || virtual_key >= 0xFF {
            return None;
        }
        let motion = if flags & BREAK != 0 { Motion::Up } else { Motion::Down };
        let by_prefix = if flags & E0 != 0 { Side::Right } else { Side::Left };
        let key = match virtual_key {
            // VK_SHIFT. Both Shift keys come without a prefix, and their codes tell them apart.
            0x10 => Key::Modifier(Modifier::Shift, if make_code == RIGHT_SHIFT { Side::Right } else { Side::Left }),
            // VK_CONTROL and VK_MENU, which is Alt.
            0x11 if flags & E1 == 0 => Key::Modifier(Modifier::Control, by_prefix),
            0x12 => Key::Modifier(Modifier::Option, by_prefix),
            // VK_LWIN and VK_RWIN.
            0x5B => Key::Modifier(Modifier::Command, Side::Left),
            0x5C => Key::Modifier(Modifier::Command, Side::Right),
            // The names that Windows has for one side, VK_LSHIFT to VK_RMENU, in case it ever uses them here.
            0xA0 => Key::Modifier(Modifier::Shift, Side::Left),
            0xA1 => Key::Modifier(Modifier::Shift, Side::Right),
            0xA2 => Key::Modifier(Modifier::Control, Side::Left),
            0xA3 => Key::Modifier(Modifier::Control, Side::Right),
            0xA4 => Key::Modifier(Modifier::Option, Side::Left),
            0xA5 => Key::Modifier(Modifier::Option, Side::Right),
            other => Key::Other(u32::from(other)),
        };
        Some((key, motion))
    }

    /// The virtual key that Windows can be asked about, to learn whether a key is still down. The globe key has
    /// none.
    pub(crate) fn virtual_key(key: Key) -> Option<u16> {
        match key {
            Key::Modifier(Modifier::Shift, Side::Left) => Some(0xA0),
            Key::Modifier(Modifier::Shift, Side::Right) => Some(0xA1),
            Key::Modifier(Modifier::Control, Side::Left) => Some(0xA2),
            Key::Modifier(Modifier::Control, Side::Right) => Some(0xA3),
            Key::Modifier(Modifier::Option, Side::Left) => Some(0xA4),
            Key::Modifier(Modifier::Option, Side::Right) => Some(0xA5),
            Key::Modifier(Modifier::Command, Side::Left) => Some(0x5B),
            Key::Modifier(Modifier::Command, Side::Right) => Some(0x5C),
            Key::Modifier(Modifier::Globe, _) => None,
            Key::Other(number) => u16::try_from(number).ok().filter(|number| (1..0xFF).contains(number)),
        }
    }

    /// The buttons of the mouse as virtual keys, VK_LBUTTON to VK_XBUTTON2. Raw Input for the mouse belongs to the
    /// window, so the buttons are asked about when a modifier goes down.
    pub(crate) const BUTTONS: [u16; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];

    /// The time of a message. Windows counts it in milliseconds, in a number that starts over after 49 days.
    #[derive(Default)]
    pub(crate) struct Ticks {
        last: Option<u32>,
        passed: u64,
    }

    impl Ticks {
        pub(crate) fn at(&mut self, ticks: u32) -> Duration {
            let last = *self.last.get_or_insert(ticks);
            // A step backwards is a message that was overtaken by a later one, never 49 days that have passed.
            let step = ticks.wrapping_sub(last);
            if step <= u32::MAX / 2 {
                self.passed += u64::from(step);
                self.last = Some(ticks);
            }
            Duration::from_millis(self.passed)
        }
    }
}

/// What the thread of a system holds: the recognizer, the way out for its events, and the two clocks.
///
/// A system stamps every key with the moment it was pressed. That moment is what the recognizer is told, so that a
/// thread that is late, on a computer that is busy with a speech model, still measures a tap as it was. The clock
/// of this program only says how much time has passed since the last key arrived.
pub(crate) struct Feed {
    recognizer: Recognizer,
    out: Sender<Event>,
    /// When the last key was pressed as the system tells it, and when it arrived here.
    last: Option<(Duration, Instant)>,
    is_closed: bool,
}

impl Feed {
    pub(crate) fn new(recognizer: Recognizer, out: Sender<Event>) -> Self {
        Self { recognizer, out, last: None, is_closed: false }
    }

    pub(crate) fn key(&mut self, key: Key, motion: Motion, at: Duration, arrived: Instant) {
        self.last = Some((at, arrived));
        let events = self.recognizer.feed(key, motion, at);
        self.send(events);
    }

    /// A Mac has said that its modifier keys have changed. `key_code` is the key that did it and `flags` are the
    /// flags of the event.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn flags_changed(&mut self, key_code: u16, flags: u64, at: Duration, arrived: Instant) {
        self.last = Some((at, arrived));
        let before: Vec<(Modifier, Side)> = self.recognizer.held().iter().filter_map(as_modifier).collect();
        let events = self.recognizer.set_modifiers(&mac::modifiers(flags, key_code, &before), at);
        self.send(events);
        if !mac::is_modifier(key_code) {
            // Caps Lock, or whatever else changes the flags: a key like any other, and it does not stay down.
            let key = Key::Other(u32::from(key_code));
            self.key(key, Motion::Down, at, arrived);
            self.key(key, Motion::Up, at, arrived);
        }
    }

    /// The keys that are down as far as anybody has told, for a system to check.
    pub(crate) fn held(&self) -> Vec<Key> {
        self.recognizer.held().to_vec()
    }

    /// The system says that a key is not down any more, and nobody has told when it came up.
    pub(crate) fn is_up(&mut self, key: Key) {
        // Not a key that was pressed just now, so the clocks stay as they are.
        if let Some((at, _)) = self.last {
            let events = self.recognizer.feed(key, Motion::Up, at);
            self.send(events);
        }
    }

    /// The system says that a key is down, and nobody has told when it went down: a button of the mouse on Windows.
    #[cfg(any(windows, test))]
    pub(crate) fn is_down(&mut self, key: Key) {
        if let Some((at, _)) = self.last {
            let events = self.recognizer.feed(key, Motion::Down, at);
            self.send(events);
        }
    }

    /// How long the thread may sleep when no key comes. `None`: until one does.
    pub(crate) fn nap(&self, now: Instant) -> Option<Duration> {
        Some(self.recognizer.deadline()?.saturating_sub(self.clock(now)?))
    }

    /// The thread has woken up, for a key or for the time.
    pub(crate) fn woke(&mut self, now: Instant) {
        if let Some(clock) = self.clock(now) {
            let events = self.recognizer.wake(clock);
            self.send(events);
        }
    }

    /// The system has stopped telling the keys for a while.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn lost(&mut self, now: Instant) {
        let events = self.recognizer.forget(self.clock(now).unwrap_or_default());
        self.send(events);
    }

    /// Nobody listens any more, so the thread may end.
    pub(crate) fn is_closed(&self) -> bool {
        self.is_closed
    }

    /// The moment `now` on the clock of the system's keys.
    fn clock(&self, now: Instant) -> Option<Duration> {
        let (at, arrived) = self.last?;
        Some(at + now.saturating_duration_since(arrived))
    }

    fn send(&mut self, events: Vec<Event>) {
        for event in events {
            self.is_closed |= self.out.send(event).is_err();
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn as_modifier(key: &Key) -> Option<(Modifier, Side)> {
    match key {
        Key::Modifier(modifier, side) => Some((*modifier, *side)),
        Key::Other(_) => None,
    }
}

/// Listens for gestures until it is dropped.
pub struct Watcher {
    _system: system::Watching,
}

/// Listens for the gestures from now on, on a thread of its own, and tells them through the channel. Nothing here
/// waits for the receiver: an event that nobody takes stays in the channel. Dropping the [`Watcher`] ends the thread
/// and closes the channel.
///
/// Fails with [`Denied`] when the permission to watch is missing. A Mac would let Echo listen without it, tell it
/// nothing while another program is in front, and might ask the user at a moment that nobody has chosen. See
/// [`crate::permission`].
pub fn start(triggers: &[Trigger], timing: Timing) -> Result<(Watcher, Receiver<Event>)> {
    if permission::state(Permission::Watching) != State::Allowed {
        return Err(Denied(Permission::Watching).into());
    }
    let (out, events) = mpsc::channel();
    let feed = Feed::new(Recognizer::new(triggers, timing), out);
    Ok((Watcher { _system: system::watch(feed)? }, events))
}

/// Whether a password field has the keyboard, so that the system tells no program about the keys and no gesture is
/// seen. Only a Mac hides them. Ask on the main thread: the system does not promise more.
pub fn keys_are_hidden() -> bool {
    system::keys_are_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTION: Key = Key::Modifier(Modifier::Option, Side::Left);
    const RIGHT_OPTION: Key = Key::Modifier(Modifier::Option, Side::Right);
    const CONTROL: Key = Key::Modifier(Modifier::Control, Side::Left);
    const SHIFT: Key = Key::Modifier(Modifier::Shift, Side::Left);
    const GLOBE: Key = Key::Modifier(Modifier::Globe, Side::Left);
    const E: Key = Key::Other(14);
    const TAB: Key = Key::Other(48);
    const MOUSE: Key = Key::Other(0x1_0000);

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn named(trigger: Trigger) -> String {
        let gesture = if trigger.gesture == Gesture::DoubleTap { "double" } else { "hold" };
        let side = match trigger.side {
            None => "",
            Some(Side::Left) => "left ",
            Some(Side::Right) => "right ",
        };
        format!("{gesture} {side}{:?}", trigger.modifier)
    }

    fn told(event: &Event) -> String {
        let phase = match event.phase {
            Phase::Began => "began",
            Phase::Ended => "ended",
            Phase::Cancelled => "cancelled",
        };
        format!("{} {phase} after {}", named(event.trigger), event.held.as_millis())
    }

    /// A keyboard that exists only here. Times are in milliseconds since any moment.
    struct Keys {
        recognizer: Recognizer,
        heard: Vec<String>,
    }

    impl Keys {
        fn with(triggers: &[Trigger]) -> Self {
            Self { recognizer: Recognizer::new(triggers, Timing::default()), heard: Vec::new() }
        }

        fn timed(triggers: &[Trigger], timing: Timing) -> Self {
            Self { recognizer: Recognizer::new(triggers, timing), heard: Vec::new() }
        }

        fn down(&mut self, key: Key, at: u64) -> &mut Self {
            let events = self.recognizer.feed(key, Motion::Down, ms(at));
            self.heard.extend(events.iter().map(told));
            self
        }

        fn up(&mut self, key: Key, at: u64) -> &mut Self {
            let events = self.recognizer.feed(key, Motion::Up, ms(at));
            self.heard.extend(events.iter().map(told));
            self
        }

        /// Down at one moment and up at another.
        fn tap(&mut self, key: Key, from: u64, to: u64) -> &mut Self {
            self.down(key, from).up(key, to)
        }

        /// The thread wakes up, as it does when the recognizer has named a moment.
        fn wake(&mut self, at: u64) -> &mut Self {
            let events = self.recognizer.wake(ms(at));
            self.heard.extend(events.iter().map(told));
            self
        }

        /// What was told since the last look.
        fn heard(&mut self) -> Vec<String> {
            std::mem::take(&mut self.heard)
        }
    }

    fn double_option() -> Keys {
        Keys::with(&[Trigger::default()])
    }

    fn hold_right_option() -> Keys {
        Keys::with(&[Trigger::hold(Modifier::Option).on(Side::Right)])
    }

    #[test]
    fn two_quick_taps_of_option_begin_with_the_second_press_and_end_when_it_comes_up() {
        let mut keys = double_option();
        keys.tap(OPTION, 0, 80);
        assert!(keys.heard().is_empty(), "one tap is nothing yet");
        keys.down(OPTION, 200);
        assert_eq!(keys.heard(), ["double Option began after 0"]);
        keys.up(OPTION, 290);
        assert_eq!(keys.heard(), ["double Option ended after 90"]);
        // And the same again, as often as the user likes.
        keys.tap(OPTION, 5_000, 5_060).tap(OPTION, 5_150, 5_220);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 70"]);
    }

    #[test]
    fn the_second_tap_can_be_held_for_as_long_as_the_user_speaks() {
        let mut keys = double_option();
        keys.tap(OPTION, 0, 80).down(OPTION, 200);
        // Time passes, and nothing but the key coming up ends it.
        keys.wake(1_000).wake(30_000);
        assert_eq!(keys.heard(), ["double Option began after 0"]);
        keys.up(OPTION, 42_200);
        assert_eq!(keys.heard(), ["double Option ended after 42000"], "the length tells a tap from a hold");
    }

    #[test]
    fn a_single_tap_and_a_press_that_is_too_slow_do_nothing() {
        let mut keys = double_option();
        keys.tap(OPTION, 0, 80);
        keys.wake(10_000);
        // A long press and then a quick one: the first was no tap.
        keys.tap(OPTION, 20_000, 20_301).tap(OPTION, 20_400, 20_460);
        assert!(keys.heard().is_empty());
        // The quick one was a tap, though, and is the first of the next pair.
        keys.down(OPTION, 20_600);
        assert_eq!(keys.heard(), ["double Option began after 0"]);
    }

    #[test]
    fn a_press_of_exactly_the_longest_tap_and_a_pause_of_exactly_the_longest_gap_still_count() {
        let mut keys = double_option();
        keys.tap(OPTION, 0, 300).down(OPTION, 600);
        assert_eq!(keys.heard(), ["double Option began after 0"]);
    }

    #[test]
    fn two_taps_too_far_apart_are_two_single_taps() {
        let mut keys = double_option();
        keys.tap(OPTION, 0, 80).tap(OPTION, 381, 450);
        assert!(keys.heard().is_empty(), "the second came 301 ms after the first had ended");
        // A third one soon after the second makes a pair with it.
        keys.tap(OPTION, 600, 650);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 50"]);
        // And a fourth belongs to nothing: the pair is used up.
        keys.tap(OPTION, 700, 750);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn option_with_a_letter_alt_tab_and_shift_while_typing_are_never_a_gesture() {
        let double = [Modifier::Option, Modifier::Shift, Modifier::Control, Modifier::Command].map(Trigger::double_tap);
        let hold = [Modifier::Option, Modifier::Shift, Modifier::Control, Modifier::Command].map(Trigger::hold);
        let mut keys = Keys::with(&[double, hold].concat());
        // Option+E, twice in a row, as for two accents.
        keys.down(OPTION, 0).tap(E, 60, 120).up(OPTION, 150);
        keys.down(OPTION, 250).tap(E, 310, 370).up(OPTION, 400);
        // Alt+Tab, Tab, Tab, with Alt held for seconds.
        keys.down(OPTION, 1_000)
            .tap(TAB, 1_100, 1_150)
            .wake(1_200)
            .tap(TAB, 1_900, 1_950)
            .wake(3_000)
            .up(OPTION, 3_100);
        // A sentence in capitals: Shift is down all the time, and letters come and go.
        keys.down(SHIFT, 5_000).tap(E, 5_050, 5_100).tap(TAB, 5_300, 5_380).wake(6_000).up(SHIFT, 7_000);
        // Two capitals, each with its own press of Shift.
        keys.down(SHIFT, 8_000).tap(E, 8_040, 8_090).up(SHIFT, 8_100);
        keys.down(SHIFT, 8_200).tap(E, 8_240, 8_290).up(SHIFT, 8_300);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_key_or_a_click_between_two_taps_breaks_the_pair() {
        for between in [E, MOUSE] {
            let mut keys = double_option();
            keys.tap(OPTION, 0, 60).tap(between, 100, 140).tap(OPTION, 180, 240);
            assert!(keys.heard().is_empty(), "{between:?}");
            // The tap after it is the first of a new pair.
            keys.down(OPTION, 320);
            assert_eq!(keys.heard(), ["double Option began after 0"]);
        }
        // A key that comes up between the taps was down during the first one, as far as anybody knows.
        let mut keys = double_option();
        keys.tap(OPTION, 0, 60).up(E, 100).tap(OPTION, 180, 240);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_modifier_that_windows_reports_again_and_again_while_it_is_held_is_one_press() {
        let mut keys = Keys::with(&[Trigger::default(), Trigger::hold(Modifier::Control)]);
        // Alt is held: down, and then down again thirty times a second.
        keys.down(OPTION, 0);
        for repeat in 0..40 {
            keys.down(OPTION, 500 + repeat * 33);
        }
        keys.up(OPTION, 2_000);
        assert!(keys.heard().is_empty(), "a held key is not a double tap");
        // A hold is one hold, however often the system says that the key is down.
        keys.down(CONTROL, 3_000);
        for repeat in 0..40 {
            keys.down(CONTROL, 3_500 + repeat * 33);
        }
        keys.up(CONTROL, 5_000);
        assert_eq!(keys.heard(), ["hold Control began after 500", "hold Control ended after 2000"]);
        // And the repeats of the second tap of a pair do not begin it twice.
        keys.tap(OPTION, 6_000, 6_050).down(OPTION, 6_100).down(OPTION, 6_600).down(OPTION, 6_633).up(OPTION, 6_700);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 600"]);
    }

    #[test]
    fn the_two_modifiers_of_a_combination_are_no_gesture_in_whatever_order_they_come_and_go() {
        let both = [Trigger::default(), Trigger::double_tap(Modifier::Control)];
        let holds = [Trigger::hold(Modifier::Option), Trigger::hold(Modifier::Control)];
        let mut keys = Keys::with(&[both, holds].concat());
        // Ctrl+Option+H, the keys of Echo's own hint.
        keys.down(CONTROL, 0).down(OPTION, 40).tap(E, 90, 150).up(OPTION, 180).up(CONTROL, 200);
        // The two alone, quickly, twice: nothing of it is a tap.
        keys.down(CONTROL, 1_000).down(OPTION, 1_030).up(CONTROL, 1_080).up(OPTION, 1_100);
        keys.down(OPTION, 1_200).down(CONTROL, 1_230).up(CONTROL, 1_280).up(OPTION, 1_300);
        // One of them stays down for long after the other has gone. It was not pressed alone.
        keys.down(CONTROL, 2_000).down(OPTION, 2_050).up(CONTROL, 2_100).wake(2_300).wake(4_000).up(OPTION, 4_100);
        assert!(keys.heard().is_empty());
        // Both Option keys at once are a combination as well.
        keys.down(OPTION, 5_000).down(RIGHT_OPTION, 5_020).up(OPTION, 5_060).up(RIGHT_OPTION, 5_080);
        keys.tap(OPTION, 5_200, 5_260);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_second_modifier_ends_what_had_begun_as_cancelled() {
        let mut keys = Keys::with(&[Trigger::default(), Trigger::hold(Modifier::Control)]);
        keys.tap(OPTION, 0, 60).down(OPTION, 150).down(SHIFT, 400);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option cancelled after 250"]);
        keys.up(SHIFT, 500).up(OPTION, 600);
        keys.down(CONTROL, 1_000).wake(1_200).down(OPTION, 1_900);
        assert_eq!(keys.heard(), ["hold Control began after 200", "hold Control cancelled after 900"]);
        // Nothing more is said when the keys come up.
        keys.up(CONTROL, 2_000).up(OPTION, 2_050);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn left_and_right_are_told_apart_where_the_app_asks_for_one_side() {
        let mut keys = Keys::with(&[Trigger::default().on(Side::Right)]);
        keys.tap(OPTION, 0, 60).tap(OPTION, 150, 210);
        keys.tap(OPTION, 1_000, 1_060).tap(RIGHT_OPTION, 1_150, 1_210);
        keys.tap(RIGHT_OPTION, 2_000, 2_060).tap(OPTION, 2_150, 2_210);
        assert!(keys.heard().is_empty(), "both taps have to be on the right");
        keys.tap(RIGHT_OPTION, 3_000, 3_060).tap(RIGHT_OPTION, 3_150, 3_210);
        assert_eq!(keys.heard(), ["double right Option began after 0", "double right Option ended after 60"]);
        // Without a side, either key will do for either tap.
        let mut keys = double_option();
        keys.tap(OPTION, 0, 60).tap(RIGHT_OPTION, 150, 210);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 60"]);
        // Another modifier is another key, however quick.
        keys.tap(OPTION, 1_000, 1_060).tap(CONTROL, 1_150, 1_210).tap(OPTION, 1_300, 1_360);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_modifier_held_alone_begins_after_a_moment_and_ends_when_it_is_released() {
        let mut keys = hold_right_option();
        keys.down(RIGHT_OPTION, 1_000);
        assert!(keys.heard().is_empty());
        assert_eq!(keys.recognizer.deadline(), Some(ms(1_200)), "the thread is told when to look again");
        // Waking up too early changes nothing.
        keys.wake(1_100);
        assert!(keys.heard().is_empty());
        keys.wake(1_200);
        assert_eq!(keys.heard(), ["hold right Option began after 200"]);
        assert_eq!(keys.recognizer.deadline(), None);
        keys.wake(1_500).wake(9_000);
        assert!(keys.heard().is_empty(), "it begins once");
        keys.up(RIGHT_OPTION, 9_400);
        assert_eq!(keys.heard(), ["hold right Option ended after 8400"]);
        // The left key is not the one that was asked for.
        keys.down(OPTION, 10_000).wake(11_000).up(OPTION, 12_000);
        assert!(keys.heard().is_empty());
        assert_eq!(keys.recognizer.deadline(), None);
    }

    #[test]
    fn a_modifier_that_is_followed_by_its_key_in_time_never_begins_a_hold() {
        let mut keys = hold_right_option();
        // Option+E with the right hand, at the speed of somebody who types.
        keys.down(RIGHT_OPTION, 0).down(E, 120);
        assert_eq!(keys.recognizer.deadline(), None, "nothing to wait for any more");
        keys.wake(200).up(E, 260).wake(1_000).up(RIGHT_OPTION, 1_500);
        assert!(keys.heard().is_empty());
        // A short press by itself is no hold either.
        keys.tap(RIGHT_OPTION, 2_000, 2_150).wake(2_200).wake(3_000);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_key_or_a_click_while_a_modifier_is_held_cancels_what_had_begun() {
        for other in [E, MOUSE] {
            let mut keys = hold_right_option();
            keys.down(RIGHT_OPTION, 0).wake(200).down(other, 1_500);
            assert_eq!(keys.heard(), ["hold right Option began after 200", "hold right Option cancelled after 1500"]);
            // Whatever follows belongs to the typing.
            keys.up(other, 1_560).wake(2_000).tap(E, 2_100, 2_160).up(RIGHT_OPTION, 3_000);
            assert!(keys.heard().is_empty(), "{other:?}");
        }
        let mut keys = double_option();
        keys.tap(OPTION, 0, 60).down(OPTION, 150).down(E, 700).up(E, 760).up(OPTION, 900);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option cancelled after 550"]);
    }

    #[test]
    fn a_modifier_that_goes_down_while_another_key_or_a_button_is_down_is_not_alone() {
        let mut keys = Keys::with(&[Trigger::hold(Modifier::Option), Trigger::default()]);
        // A file is dragged, and Option is held to copy it. The button went down long before.
        keys.down(MOUSE, 0).down(OPTION, 4_000).wake(4_200).wake(6_000).up(OPTION, 6_500).up(MOUSE, 6_600);
        // A letter is still down when the modifier follows, as in quick typing, and comes up after it.
        keys.down(E, 7_000).tap(OPTION, 7_030, 7_090).tap(OPTION, 7_150, 7_210).up(E, 7_300);
        keys.down(E, 8_000).down(OPTION, 8_030).wake(8_230).wake(8_500).up(OPTION, 8_600).up(E, 8_700);
        assert!(keys.heard().is_empty());
        // With everything up again, the key is alone.
        keys.down(OPTION, 9_000).wake(9_200).up(OPTION, 9_500);
        assert_eq!(keys.heard(), ["hold Option began after 200", "hold Option ended after 500"]);
    }

    #[test]
    fn a_hold_is_not_the_first_tap_of_a_pair_and_the_second_tap_of_a_pair_is_not_a_hold() {
        let mut keys = Keys::with(&[Trigger::default(), Trigger::hold(Modifier::Option)]);
        // 250 ms: short enough for a tap, but it has begun as a hold, and one press is one gesture.
        keys.down(OPTION, 0).wake(200).up(OPTION, 250).tap(OPTION, 330, 390);
        assert_eq!(keys.heard(), ["hold Option began after 200", "hold Option ended after 250"]);
        // The press after that was a tap of its own: one more, held, is a double tap and nothing else.
        keys.down(OPTION, 480).wake(680).wake(2_000).up(OPTION, 2_480);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 2000"]);
        assert_eq!(keys.recognizer.deadline(), None);
    }

    #[test]
    fn several_gestures_can_be_asked_for_at_once_and_each_is_told_for_the_key_it_takes() {
        let right = Trigger::hold(Modifier::Option).on(Side::Right);
        let mut keys = Keys::with(&[Trigger::default(), right, Trigger::double_tap(Modifier::Control)]);
        keys.tap(CONTROL, 0, 60).tap(CONTROL, 140, 200);
        assert_eq!(keys.heard(), ["double Control began after 0", "double Control ended after 60"]);
        keys.down(RIGHT_OPTION, 1_000).wake(1_200).up(RIGHT_OPTION, 3_000);
        assert_eq!(keys.heard(), ["hold right Option began after 200", "hold right Option ended after 2000"]);
        keys.tap(OPTION, 4_000, 4_060).tap(OPTION, 4_140, 4_200);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 60"]);
        // Two triggers that take the same press are both told, in the order in which they were given.
        let either = Trigger::hold(Modifier::Option);
        let mut keys = Keys::with(&[right, either]);
        keys.down(RIGHT_OPTION, 0).wake(200).up(RIGHT_OPTION, 900);
        assert_eq!(
            keys.heard(),
            [
                "hold right Option began after 200",
                "hold Option began after 200",
                "hold right Option ended after 900",
                "hold Option ended after 900"
            ]
        );
    }

    #[test]
    fn the_globe_key_of_a_mac_is_a_modifier_like_the_others() {
        let mut keys = Keys::with(&[Trigger::hold(Modifier::Globe), Trigger::double_tap(Modifier::Globe)]);
        keys.down(GLOBE, 0).wake(200).up(GLOBE, 4_000);
        assert_eq!(keys.heard(), ["hold Globe began after 200", "hold Globe ended after 4000"]);
        keys.tap(GLOBE, 5_000, 5_060).tap(GLOBE, 5_140, 5_190);
        assert_eq!(keys.heard(), ["double Globe began after 0", "double Globe ended after 50"]);
        // Fn with an arrow is a key of its own, as Page Down is.
        keys.down(GLOBE, 6_000).tap(Key::Other(125), 6_080, 6_140).wake(6_300).up(GLOBE, 6_400);
        assert!(keys.heard().is_empty());
        // A trigger for its right side never fires: the key has none.
        let mut keys = Keys::with(&[Trigger::hold(Modifier::Globe).on(Side::Right)]);
        keys.down(GLOBE, 0).wake(500).up(GLOBE, 900);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn what_was_due_is_told_in_its_order_when_the_thread_wakes_up_late() {
        let mut keys = hold_right_option();
        // Nobody woke up at 200. The release comes first, and the hold has begun and ended all the same.
        keys.down(RIGHT_OPTION, 0).up(RIGHT_OPTION, 900);
        assert_eq!(keys.heard(), ["hold right Option began after 900", "hold right Option ended after 900"]);
        // The same with a key that cancels: the hold had begun before it.
        keys.down(RIGHT_OPTION, 2_000).down(E, 2_600);
        assert_eq!(keys.heard(), ["hold right Option began after 600", "hold right Option cancelled after 600"]);
        keys.up(E, 2_650).up(RIGHT_OPTION, 2_700);
        // A key that was pressed before the moment of the hold and is told after it: the system's time decides.
        keys.down(RIGHT_OPTION, 4_000).down(E, 4_150).wake(4_300);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_hold_that_waits_for_nothing_begins_with_the_press() {
        let at_once = Timing { hold: Duration::ZERO, ..Timing::default() };
        let mut keys = Keys::timed(&[Trigger::hold(Modifier::Globe)], at_once);
        keys.down(GLOBE, 1_000);
        assert_eq!(keys.heard(), ["hold Globe began after 0"]);
        assert_eq!(keys.recognizer.deadline(), None);
        keys.up(GLOBE, 1_040);
        assert_eq!(keys.heard(), ["hold Globe ended after 40"]);
    }

    #[test]
    fn other_limits_can_be_set_for_somebody_who_taps_slowly() {
        let slow = Timing { tap: ms(600), gap: ms(800), hold: ms(1_000) };
        let mut keys = Keys::timed(&[Trigger::default(), Trigger::hold(Modifier::Control)], slow);
        keys.tap(OPTION, 0, 500).tap(OPTION, 1_250, 1_700);
        assert_eq!(keys.heard(), ["double Option began after 0", "double Option ended after 450"]);
        keys.down(CONTROL, 3_000).wake(3_900);
        assert!(keys.heard().is_empty());
        keys.wake(4_000).up(CONTROL, 4_100);
        assert_eq!(keys.heard(), ["hold Control began after 1000", "hold Control ended after 1100"]);
    }

    #[test]
    fn a_key_that_comes_up_without_ever_going_down_is_not_a_press() {
        let mut keys = Keys::with(&[Trigger::default(), Trigger::hold(Modifier::Option)]);
        // Echo starts while Option is held.
        keys.up(OPTION, 100);
        assert!(keys.heard().is_empty());
        // The next real tap is the first of a pair, not the second.
        keys.tap(OPTION, 200, 260);
        assert!(keys.heard().is_empty());
        keys.down(OPTION, 340);
        assert_eq!(keys.heard(), ["double Option began after 0"]);
        // Shift was down all along, and only its release says so. Whatever Option is doing, it is not alone.
        keys.up(SHIFT, 500).up(OPTION, 600);
        assert_eq!(keys.heard(), ["double Option cancelled after 160"]);
    }

    #[test]
    fn when_the_keys_were_out_of_sight_what_had_begun_is_cancelled_and_nothing_is_stuck() {
        let mut keys = hold_right_option();
        keys.down(RIGHT_OPTION, 0).wake(200);
        let cancelled = keys.recognizer.forget(ms(3_000));
        assert_eq!(cancelled.iter().map(told).collect::<Vec<_>>(), ["hold right Option cancelled after 3000"]);
        assert!(keys.recognizer.held().is_empty());
        // The release of the key that nobody remembers says nothing, and the next press is a press.
        keys.heard();
        keys.up(RIGHT_OPTION, 3_100).down(RIGHT_OPTION, 4_000).wake(4_200).up(RIGHT_OPTION, 4_500);
        assert_eq!(keys.heard(), ["hold right Option began after 200", "hold right Option ended after 500"]);
        // A tap from before is forgotten with the rest.
        let mut keys = double_option();
        keys.tap(OPTION, 0, 60);
        assert!(keys.recognizer.forget(ms(100)).is_empty());
        keys.tap(OPTION, 150, 200);
        assert!(keys.heard().is_empty());
    }

    #[test]
    fn a_mac_that_never_told_a_release_is_believed_when_it_says_which_modifiers_are_down() {
        let mut recognizer = Recognizer::new(&[Trigger::default()], Timing::default());
        let said = |events: Vec<Event>| events.iter().map(told).collect::<Vec<_>>();
        // Shift goes down, a password field takes the keyboard, and its release is never told.
        assert!(recognizer.set_modifiers(&[(Modifier::Shift, Side::Left)], ms(0)).is_empty());
        assert_eq!(recognizer.held(), [SHIFT]);
        // The next change says that Option is down and nothing else. Shift is up, so Option is alone.
        let option = [(Modifier::Option, Side::Left)];
        assert!(recognizer.set_modifiers(&option, ms(60_000)).is_empty());
        assert_eq!(recognizer.held(), [OPTION]);
        assert!(recognizer.set_modifiers(&[], ms(60_070)).is_empty());
        assert_eq!(said(recognizer.set_modifiers(&option, ms(60_150))), ["double Option began after 0"]);
        // The same state told twice is no second press.
        assert!(recognizer.set_modifiers(&option, ms(60_160)).is_empty());
        assert_eq!(said(recognizer.set_modifiers(&[], ms(60_250))), ["double Option ended after 100"]);
        // Two changes in one: the old key is released before the new one is pressed, so the new one is alone.
        assert!(recognizer.set_modifiers(&[(Modifier::Control, Side::Left)], ms(70_000)).is_empty());
        assert!(recognizer.set_modifiers(&option, ms(70_500)).is_empty());
        assert!(recognizer.set_modifiers(&[], ms(70_560)).is_empty());
        assert_eq!(said(recognizer.set_modifiers(&option, ms(70_640))), ["double Option began after 0"]);
    }

    /// The flags of a Mac's events: one bit for the modifier, one for its side.
    const SHIFT_LEFT: u64 = 0x2_0000 | 0x2;
    const OPTION_LEFT: u64 = 0x8_0000 | 0x20;
    const OPTION_RIGHT: u64 = 0x8_0000 | 0x40;
    /// What every event of a keyboard has besides: the mark of an event that was not put together from several.
    const PLAIN: u64 = 0x100;

    #[test]
    fn a_mac_tells_which_modifier_keys_are_down_by_the_flags_of_its_events() {
        use Modifier::{Command, Control, Globe, Shift};
        use Side::{Left, Right};
        const ALT: Modifier = Modifier::Option;
        assert_eq!(mac::modifiers(PLAIN, 58, &[]), []);
        assert_eq!(mac::modifiers(PLAIN | OPTION_LEFT, 58, &[]), [(ALT, Left)]);
        assert_eq!(mac::modifiers(PLAIN | OPTION_RIGHT, 61, &[]), [(ALT, Right)]);
        // Both at once, and one of them released: the bit of the other stays.
        assert_eq!(mac::modifiers(PLAIN | OPTION_LEFT | OPTION_RIGHT, 61, &[]), [(ALT, Left), (ALT, Right)]);
        assert_eq!(mac::modifiers(PLAIN | OPTION_RIGHT, 58, &[(ALT, Left), (ALT, Right)]), [(ALT, Right)]);
        // Every key has its own bit.
        let all = 0x2_0000 | 0x2 | 0x4 | 0x4_0000 | 0x1 | 0x2000 | 0x10_0000 | 0x8 | 0x10 | 0x80_0000;
        let keys =
            [(Shift, Left), (Shift, Right), (Control, Left), (Control, Right), (Command, Left), (Command, Right)];
        assert_eq!(mac::modifiers(all, 63, &[]), [keys.as_slice(), &[(Globe, Left)]].concat());
        // Caps Lock and the number pad set flags that are no modifier here.
        assert_eq!(mac::modifiers(PLAIN | 0x1_0000 | 0x20_0000, 57, &[]), []);
        assert!(mac::is_modifier(63) && mac::is_modifier(54) && mac::is_modifier(62));
        assert!(!mac::is_modifier(57) && !mac::is_modifier(0) && !mac::is_modifier(36));
    }

    #[test]
    fn a_mac_event_without_the_bit_for_a_side_is_read_by_the_key_that_changed() {
        use Modifier::Shift;
        use Side::{Left, Right};
        const ALT: Modifier = Modifier::Option;
        // A program that makes up keys sends "Option is down" and the number of the key, and nothing else.
        let option = 0x8_0000;
        assert_eq!(mac::modifiers(option, 61, &[]), [(ALT, Right)]);
        assert_eq!(mac::modifiers(option, 58, &[]), [(ALT, Left)]);
        // The second Option key joins, and then the first one leaves.
        assert_eq!(mac::modifiers(option, 58, &[(ALT, Right)]), [(ALT, Left), (ALT, Right)]);
        assert_eq!(mac::modifiers(option, 61, &[(ALT, Left), (ALT, Right)]), [(ALT, Left)]);
        // "Left came up and Option is still down" can only mean the right one, also when nobody knew about it.
        assert_eq!(mac::modifiers(option, 58, &[(ALT, Left)]), [(ALT, Right)]);
        // A change of another key leaves the side as it was known, and without knowledge it is the left.
        assert_eq!(mac::modifiers(option | SHIFT_LEFT, 56, &[(ALT, Right)]), [(Shift, Left), (ALT, Right)]);
        assert_eq!(mac::modifiers(option | SHIFT_LEFT, 56, &[]), [(Shift, Left), (ALT, Left)]);
        assert_eq!(mac::modifiers(0, 58, &[(ALT, Left), (ALT, Right)]), [], "no flag, no key");
    }

    #[test]
    fn windows_tells_left_from_right_by_the_code_and_the_prefix_of_a_key() {
        use Modifier::{Command, Control, Shift};
        use Side::{Left, Right};
        const ALT: Modifier = Modifier::Option;
        let key = |virtual_key, make_code, flags| win::key(virtual_key, make_code, flags).unwrap();
        assert_eq!(key(0x10, 0x2A, 0), (Key::Modifier(Shift, Left), Motion::Down));
        assert_eq!(key(0x10, 0x36, 1), (Key::Modifier(Shift, Right), Motion::Up));
        assert_eq!(key(0x11, 0x1D, 0), (Key::Modifier(Control, Left), Motion::Down));
        assert_eq!(key(0x11, 0x1D, 2), (Key::Modifier(Control, Right), Motion::Down));
        assert_eq!(key(0x12, 0x38, 1), (Key::Modifier(ALT, Left), Motion::Up));
        assert_eq!(key(0x12, 0x38, 3), (Key::Modifier(ALT, Right), Motion::Up));
        assert_eq!(key(0x5B, 0x5B, 2), (Key::Modifier(Command, Left), Motion::Down));
        assert_eq!(key(0x5C, 0x5C, 3), (Key::Modifier(Command, Right), Motion::Up));
        // Letters, Tab, and the arrows, whose prefix does not make them a right-hand anything.
        assert_eq!(key(0x45, 0x12, 0), (Key::Other(0x45), Motion::Down));
        assert_eq!(key(0x09, 0x0F, 1), (Key::Other(0x09), Motion::Up));
        assert_eq!(key(0x25, 0x4B, 2), (Key::Other(0x25), Motion::Down));
        // Pause sends the code of Control with the other prefix, and is no Control.
        assert_eq!(key(0x13, 0x1D, 4), (Key::Other(0x13), Motion::Down));
        assert_eq!(key(0x11, 0x1D, 4), (Key::Other(0x11), Motion::Down));
        // What a program is told to leave out: too many keys at once, and the made-up Shift that an arrow sends with
        // Num Lock on, which would look like a tap of Shift.
        assert_eq!(win::key(0xFF, 0x2A, 2), None);
        assert_eq!(win::key(0xFF, 0x2A, 3), None);
        assert_eq!(win::key(0x41, 0xFF, 0), None);
        assert_eq!(win::key(0, 0x1E, 0), None);
    }

    #[test]
    fn windows_can_be_asked_about_every_key_that_it_has_told() {
        for (virtual_key, make_code, flags) in [(0x10, 0x2A, 0), (0x10, 0x36, 0), (0x11, 0x1D, 2), (0x12, 0x38, 0)] {
            let (key, _) = win::key(virtual_key, make_code, flags).unwrap();
            let asked = win::virtual_key(key).unwrap();
            // The name for one side, and it reads back as the same key.
            assert!((0xA0..=0xA5).contains(&asked), "{asked:#x}");
            assert_eq!(win::key(asked, make_code, flags).unwrap().0, key);
        }
        assert_eq!(win::virtual_key(Key::Other(0x45)), Some(0x45));
        assert_eq!(win::virtual_key(Key::Modifier(Modifier::Command, Side::Right)), Some(0x5C));
        // The buttons of the mouse are virtual keys as well, and no key of a keyboard has their numbers.
        assert!(win::BUTTONS.iter().all(|button| win::virtual_key(Key::Other(u32::from(*button))) == Some(*button)));
        assert_eq!(win::virtual_key(GLOBE), None);
        assert_eq!(win::virtual_key(Key::Other(0x1_0000)), None);
        assert_eq!(win::virtual_key(Key::Other(0)), None);
    }

    #[test]
    fn the_time_of_windows_goes_on_when_its_counter_starts_over() {
        let mut ticks = win::Ticks::default();
        assert_eq!(ticks.at(u32::MAX - 100), ms(0));
        assert_eq!(ticks.at(u32::MAX - 20), ms(80));
        // 49 days after the start of Windows the counter is at zero again.
        assert_eq!(ticks.at(30), ms(131));
        assert_eq!(ticks.at(230), ms(331));
        // A message that was overtaken does not turn the time back, nor forward by 49 days.
        assert_eq!(ticks.at(200), ms(331));
        assert_eq!(ticks.at(260), ms(361));
    }

    /// A feed with a channel to look into, and a moment to count from.
    fn feed(triggers: &[Trigger]) -> (Feed, Receiver<Event>, Instant) {
        let (out, events) = mpsc::channel();
        (Feed::new(Recognizer::new(triggers, Timing::default()), out), events, Instant::now())
    }

    fn all(events: &Receiver<Event>) -> Vec<String> {
        events.try_iter().map(|event| told(&event)).collect()
    }

    #[test]
    fn a_gesture_reaches_the_channel_and_the_thread_is_told_how_long_it_may_sleep() {
        let (mut feed, events, start) = feed(&[Trigger::hold(Modifier::Option).on(Side::Right)]);
        assert_eq!(feed.nap(start), None, "nothing is due before the first key");
        feed.woke(start);
        // The system says that the key went down 5000 ms after its own start. It reaches Echo at `start`.
        feed.key(RIGHT_OPTION, Motion::Down, ms(5_000), start);
        assert_eq!(feed.nap(start), Some(ms(200)));
        assert_eq!(feed.nap(start + ms(150)), Some(ms(50)));
        assert_eq!(feed.nap(start + ms(900)), Some(ms(0)), "late is not a reason to wait longer");
        feed.woke(start + ms(150));
        assert!(all(&events).is_empty());
        feed.woke(start + ms(200));
        assert_eq!(all(&events), ["hold right Option began after 200"]);
        assert_eq!(feed.nap(start + ms(200)), None, "and then it sleeps until the next key");
        feed.key(RIGHT_OPTION, Motion::Up, ms(6_300), start + ms(1_310));
        assert_eq!(all(&events), ["hold right Option ended after 1300"]);
    }

    #[test]
    fn a_tap_is_measured_by_the_time_of_the_system_however_late_the_keys_arrive() {
        let (mut feed, events, start) = feed(&[Trigger::default()]);
        // The computer is busy. Two quick taps arrive in one go, two seconds after they were made.
        let late = start + ms(2_000);
        feed.key(OPTION, Motion::Down, ms(10_000), late);
        feed.key(OPTION, Motion::Up, ms(10_070), late);
        feed.key(OPTION, Motion::Down, ms(10_160), late);
        feed.key(OPTION, Motion::Up, ms(10_230), late + ms(1));
        assert_eq!(all(&events), ["double Option began after 0", "double Option ended after 70"]);
        // And taps that were slow stay slow when they arrive together.
        feed.key(OPTION, Motion::Down, ms(20_000), late + ms(5));
        feed.key(OPTION, Motion::Up, ms(20_500), late + ms(5));
        feed.key(OPTION, Motion::Down, ms(20_600), late + ms(5));
        feed.key(OPTION, Motion::Up, ms(20_650), late + ms(5));
        assert!(all(&events).is_empty());
    }

    #[test]
    fn a_change_of_flags_on_a_mac_is_fed_as_the_keys_that_went_down_and_up() {
        let (mut feed, events, start) = feed(&[Trigger::default(), Trigger::hold(Modifier::Shift)]);
        feed.flags_changed(58, PLAIN | OPTION_LEFT, ms(0), start);
        feed.flags_changed(58, PLAIN, ms(70), start + ms(70));
        feed.flags_changed(61, PLAIN | OPTION_RIGHT, ms(160), start + ms(160));
        assert_eq!(all(&events), ["double Option began after 0"]);
        assert_eq!(feed.held(), [RIGHT_OPTION]);
        feed.flags_changed(61, PLAIN, ms(250), start + ms(250));
        assert_eq!(all(&events), ["double Option ended after 90"]);
        // Caps Lock between two taps is a key like any other, and it is not left behind as a key that is down.
        feed.flags_changed(58, PLAIN | OPTION_LEFT, ms(1_000), start + ms(1_000));
        feed.flags_changed(58, PLAIN, ms(1_060), start + ms(1_060));
        feed.flags_changed(57, PLAIN | 0x1_0000, ms(1_100), start + ms(1_100));
        feed.flags_changed(58, PLAIN | 0x1_0000 | OPTION_LEFT, ms(1_150), start + ms(1_150));
        feed.flags_changed(58, PLAIN | 0x1_0000, ms(1_200), start + ms(1_200));
        assert!(all(&events).is_empty());
        assert!(feed.held().is_empty());
        // Shift is held with Caps Lock on, and is still alone.
        feed.flags_changed(56, PLAIN | 0x1_0000 | SHIFT_LEFT, ms(2_000), start + ms(2_000));
        feed.woke(start + ms(2_200));
        assert_eq!(all(&events), ["hold Shift began after 200"]);
    }

    #[test]
    fn a_key_that_the_system_says_is_up_after_all_is_released_and_the_clocks_stay_as_they_were() {
        let (mut feed, events, start) = feed(&[Trigger::hold(Modifier::Control)]);
        // Nothing was told yet, so nothing is known to be down.
        feed.is_up(E);
        // Windows was locked with the Windows key and L, and their releases were never told.
        let windows = Key::Modifier(Modifier::Command, Side::Left);
        feed.key(windows, Motion::Down, ms(0), start);
        feed.key(Key::Other(0x4C), Motion::Down, ms(50), start + ms(50));
        assert_eq!(feed.held(), [windows, Key::Other(0x4C)]);
        // Before the next press the system is asked about both, and says that they are up.
        feed.is_up(windows);
        feed.is_up(Key::Other(0x4C));
        assert!(feed.held().is_empty());
        feed.key(CONTROL, Motion::Down, ms(60_000), start + ms(60_000));
        assert_eq!(feed.nap(start + ms(60_000)), Some(ms(200)));
        feed.woke(start + ms(60_200));
        assert_eq!(all(&events), ["hold Control began after 200"]);
        feed.key(CONTROL, Motion::Up, ms(61_000), start + ms(61_000));
        assert_eq!(all(&events), ["hold Control ended after 1000"]);
        // Windows tells nothing about the mouse. Just before a hold would begin, it is asked and says that a button
        // is down: Control with a click, and no hold.
        feed.key(CONTROL, Motion::Down, ms(70_000), start + ms(70_000));
        feed.is_down(MOUSE);
        feed.woke(start + ms(70_200));
        feed.key(CONTROL, Motion::Up, ms(71_000), start + ms(71_000));
        assert!(all(&events).is_empty());
        assert_eq!(feed.held(), [MOUSE]);
    }

    #[test]
    fn losing_sight_of_the_keys_cancels_what_had_begun_and_a_closed_channel_ends_the_thread() {
        let (mut feed, events, start) = feed(&[Trigger::hold(Modifier::Globe)]);
        feed.lost(start);
        feed.flags_changed(63, PLAIN | 0x80_0000, ms(0), start);
        feed.woke(start + ms(300));
        feed.lost(start + ms(700));
        assert_eq!(all(&events), ["hold Globe began after 300", "hold Globe cancelled after 700"]);
        assert!(feed.held().is_empty() && !feed.is_closed());
        // The app has dropped its end. The next thing that would be told says so.
        drop(events);
        feed.flags_changed(63, PLAIN | 0x80_0000, ms(5_000), start + ms(5_000));
        assert!(!feed.is_closed(), "nothing was told yet");
        feed.woke(start + ms(5_200));
        assert!(feed.is_closed());
    }
}
