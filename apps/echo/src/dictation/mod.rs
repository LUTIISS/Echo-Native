//! Dictation: what is said goes where the cursor is, in any program.
//!
//! A key is tapped twice, the user talks, and the key is tapped twice again, or let go if the second tap was held.
//! The text is written down by the speech model that Echo already has, on this computer, and typed into the program
//! in front. A small bubble above the Dock says what is going on (`bubble.rs`).
//!
//! # How the window uses it
//!
//! There is one [`Dictation`] in `EchoApp`, made once with Echo's own folder and a way to wake the window. The window
//! tells it what the settings say ([`Dictation::configure`]): until then dictation is off, hears no key and opens no
//! microphone. And it lets it work in every step of `EchoApp::work`, which also runs while the window is covered:
//!
//! ```ignore
//! // In `EchoApp::work`:
//! let around = Around { now: Instant::now(), call: self.call.is_some(), tools: &self.tools };
//! self.dictation.work(&around);
//! if let Some(soon) = self.dictation.again_in() {
//!     ctx.request_repaint_after(soon);
//! }
//! ```
//!
//! Everything else is optional: [`Dictation::toggle`] for an ordinary key combination, [`Dictation::cancel`] for
//! Escape, [`Dictation::state`] for a screen that shows what the bubble shows, and [`Dictation::history`] for the
//! list of what was dictated.
//!
//! # What it promises
//!
//! - **It never waits for a device, a model or another program.** The microphone, the model, the typing and the
//!   clipboard are all used on threads of their own, and [`Dictation::work`] only looks at what they have left.
//!   Two small things happen on the thread of the window: the history is written, like the settings, and the
//!   system is asked for the gestures, which takes it milliseconds.
//! - **The microphone is open only while a dictation listens.** Never before the gesture: the sign of the system
//!   that a microphone is in use means what it says.
//! - **Never during a call.** Two speech models at once are too much for a computer, and the call comes first.
//! - **A refusal is said in words**, in the bubble and in [`State::problem`].
//! - **Nothing that was said is lost.** Every text goes into the history, whether it arrived or not. Only what the
//!   user threw away is gone.
//! - **One dictation after another.** A new one may begin while the text of the one before is still being written
//!   down or typed. The texts arrive in the order in which they were said, and nothing is typed while the key of
//!   the gesture is still down.
//!
//! # The seams
//!
//! Whatever touches the system is a field that a test replaces: the keys, the microphone, the typing, the
//! clipboard, the permissions, the memory and the bubble. The speech model comes with the [`Tools`] of every step,
//! and the clock with [`Around::now`]. [`Dictation::made_up`] begins with seams that touch nothing.

pub mod bubble;
pub mod screen;

use std::any::Any;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use echo_capture::{Config, Heard, Listener, Microphone, Recorder};
use echo_core::Speaker;
use echo_core::dictation::{Fate as Became, History};
use echo_core::live::{self, Live, Sound};
use echo_core::tools::Tools;
use echo_keys::insert::{Clipboard, LineBreak, Way};
use echo_keys::memory::{Memory, Verdict};
use echo_keys::permission::{Denied, Permission, State as Allowed};
use echo_keys::watch::{self, Gesture, Timing, Trigger};
use serde::{Deserialize, Serialize};

use crate::i18n::{Language, Strings, fill};
use bubble::{Picture, Sign};

/// A second tap that lasts longer was held on purpose, and the dictation ends when it comes up.
pub const HELD: Duration = Duration::from_millis(350);
/// One dictation is no longer than this.
pub const LONGEST: Duration = Duration::from_secs(5 * 60);
/// A dictation in which nobody says anything for this long ends by itself.
pub const SILENCE: Duration = Duration::from_secs(30);
/// The speech model stays in memory for this long after a dictation, so that the next one begins at once. Then it
/// is let go, and the memory comes back.
pub const WARM: Duration = Duration::from_secs(3 * 60);
/// How long the bubble shows that a text has arrived, and how long it shows words that have to be read.
pub const SHOWN: Duration = Duration::from_millis(1500);
pub const SHOWN_WORDS: Duration = Duration::from_secs(4);
/// A model that says nothing for this long while a text is waited for is taken for dead.
pub const PATIENCE: Duration = Duration::from_secs(60);
/// How long the key of a gesture counts as down when nobody says that it came up.
const KEY_PATIENCE: Duration = Duration::from_secs(3);
/// How often the system is asked again for the gestures that it did not allow.
const ASK_AGAIN: Duration = Duration::from_secs(5);
/// Between two dictations on the clock of the speech model: longer than the pause that ends a phrase.
const BETWEEN: f64 = 2.0;
/// How often the bubble is told the level of the sound.
const TICK: Duration = Duration::from_millis(50);

/// Wakes the window, from any thread.
type Wake = Arc<dyn Fn() + Send + Sync>;
/// Begins to hear the gestures that it is given.
pub type Watcher = Box<dyn FnMut(&[Trigger]) -> anyhow::Result<Gestures>>;
/// Puts a text into the program in front, and says what became of the clipboard.
pub type Inserter = Arc<dyn Fn(&str, Way) -> anyhow::Result<Clipboard> + Send + Sync>;
/// Leaves a text on the clipboard.
pub type Copier = Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>;

/// What the settings say about dictation. Until the window has said it, dictation is off.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    /// Off: no key is listened to, and nothing is ever recorded.
    pub enabled: bool,
    /// The gestures that begin and end a dictation.
    pub triggers: Vec<Trigger>,
    /// What the ordinary key combination is called, for the sign in the bubble of a dictation that it began.
    pub shortcut: Option<String>,
    /// Through the clipboard also where keys would do.
    pub paste: bool,
    pub microphone: Microphone,
    /// A Whisper language code. `None` detects the language.
    pub spoken: Option<String>,
    pub use_gpu: bool,
    /// The thin strip that waits above the Dock between dictations.
    pub strip: bool,
    /// The language and the theme of the bubble.
    pub language: Language,
    pub dark: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: false,
            triggers: vec![Trigger::default()],
            shortcut: None,
            paste: false,
            microphone: Microphone::Default,
            spoken: None,
            use_gpu: true,
            strip: false,
            language: Language::English,
            dark: true,
        }
    }
}

/// What the engine is told with every step.
pub struct Around<'a> {
    /// The clock. Tests bring one of their own.
    pub now: Instant,
    /// A call is being recorded, or is about to be.
    pub call: bool,
    /// Where the speech model and its program are.
    pub tools: &'a Tools,
}

/// Where a dictation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Nothing is going on.
    Idle,
    /// The microphone is being opened.
    Opening,
    Listening,
    /// What was said is being written down, or typed.
    Writing,
    /// The text is where the cursor is. For a moment, then `Idle`.
    Inserted,
    /// The text is on the clipboard, because Echo may not type.
    Copied,
    /// The dictation did not begin, or its text did not arrive.
    Refused(Problem),
}

/// Why a dictation did not begin, or why its text is not where the cursor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    /// A call is being recorded.
    Call,
    /// The speech model does not fit into the memory that is left.
    Memory,
    /// The speech model or its program is not on this computer yet.
    Model,
    /// The microphone could not be opened.
    Microphone,
    /// Nothing that could be written down was heard.
    Nothing,
    /// Nobody said anything for half a minute. What was said before is in the history.
    Silence,
    /// The speech model gave up.
    Recognition,
    /// The text could not be typed. It is on the clipboard.
    Typing,
    /// The text could neither be typed nor copied. It is in the history.
    Clipboard,
}

impl Problem {
    /// The problem in words, as the bubble says it.
    pub fn words(self, t: &Strings) -> &str {
        match self {
            Self::Call => &t.dictation_call,
            Self::Memory => &t.dictation_memory,
            Self::Model => &t.dictation_model,
            Self::Microphone => &t.dictation_microphone,
            Self::Nothing => &t.dictation_nothing,
            Self::Silence => &t.dictation_silence,
            Self::Recognition => &t.dictation_recognition,
            Self::Typing => &t.dictation_typing,
            Self::Clipboard => &t.dictation_clipboard,
        }
    }
}

impl Phase {
    /// What the bubble says in this phase, for a screen that says the same. `None` where it shows only signs.
    /// `mac` chooses the names of the keys for "paste".
    pub fn words(self, t: &Strings, mac: bool) -> Option<String> {
        Some(match self {
            Self::Idle | Self::Opening | Self::Listening => return None,
            Self::Writing => t.dictation_writing.clone(),
            Self::Inserted => t.dictation_inserted.clone(),
            Self::Copied => fill(&t.dictation_copied, &[("keys", if mac { "Cmd+V" } else { "Ctrl+V" })]),
            Self::Refused(problem) => problem.words(t).to_owned(),
        })
    }
}

/// What a screen needs to show the same as the bubble.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub phase: Phase,
    /// How loud the microphone is, from 0 to 1 on the scale of a level meter. For a wave.
    pub level: f32,
    /// How long the dictation has been listening.
    pub seconds: u32,
    /// For how many seconds nobody has said anything. At thirty the dictation ends by itself.
    pub quiet: u32,
    /// Why the last dictation did not arrive. It stays until the next one begins.
    pub problem: Option<Problem>,
    /// The gesture is heard. Without the permission of the system only [`Dictation::toggle`] begins a dictation.
    pub hears_gesture: bool,
}

/// Gestures as they are heard.
pub struct Gestures {
    pub events: Receiver<watch::Event>,
    /// Whatever has to live for as long as somebody listens.
    pub keeper: Option<Box<dyn Any>>,
}

/// The gestures on their way to the window, which they wake.
struct Hearing {
    events: Receiver<watch::Event>,
    _keeper: Option<Box<dyn Any>>,
}

/// What can begin or end a dictation.
enum Input {
    Gesture(watch::Event),
    Toggle,
    Cancel,
}

/// A dictation that listens.
struct Capture {
    /// The number of its take.
    take: u64,
    /// The gesture that began it. `None` for the key combination.
    trigger: Option<Trigger>,
    /// The key that began it is still down.
    pressed: bool,
    source: Source,
    /// Since when the microphone is open.
    opened: Option<Instant>,
    /// When somebody last said something.
    spoke: Instant,
    /// Where the recorder keeps its file for as long as it runs.
    dir: PathBuf,
}

enum Source {
    Opening(Receiver<anyhow::Result<Recorder>>),
    Open(Recorder),
}

/// What was said in one dictation, on its way to becoming a text. Its number is the mark that the speech model
/// answers when it has written down the last word.
struct Take {
    number: u64,
    phrases: Vec<String>,
    fate: Fate,
    /// The microphone is being closed. `true` comes when it had been open.
    closing: Option<Receiver<bool>>,
    /// The microphone is closed, and the model has been asked for the last words.
    is_closed: bool,
    /// The model has answered: every word is in `phrases`. Its answer may come before the news that the microphone
    /// is closed has been looked at, so the two are kept apart.
    is_written: bool,
}

/// What becomes of a take once it is written down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Its text goes where the cursor is.
    Deliver,
    /// It ended by itself in silence. What was said before goes into the history, and nowhere else: half a minute
    /// later the cursor may be anywhere.
    Keep,
    /// The user threw it away.
    Discard,
    /// It could not be heard.
    Refuse(Problem),
}

/// What became of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Inserted,
    /// On the clipboard, because typing is not allowed.
    Copied,
    /// On the clipboard, because typing failed.
    NotTyped,
    /// Nowhere but in the history.
    OnlyKept,
}

/// Dictation as a whole. See the head of this file.
pub struct Dictation {
    /// Opens the microphone, on a thread of its own. Tests put made-up sound in its place.
    pub recorder: fn(Config) -> anyhow::Result<Recorder>,
    /// Begins to hear the gestures. Tests hand over a channel of made-up ones.
    pub watcher: Watcher,
    /// Puts a text into the program in front, on a thread of its own. Tests write down what they were given.
    pub inserter: Inserter,
    /// Leaves a text on the clipboard, on a thread of its own.
    pub copier: Copier,
    /// Whether the system lets Echo do something.
    pub permission: Box<dyn Fn(Permission) -> Allowed>,
    /// How much memory is left. `None` if the system does not tell.
    pub memory: Box<dyn Fn() -> Option<Memory>>,
    /// Shows a picture in the bubble. Tests write the pictures down, and no process is started.
    pub bubble: Box<dyn FnMut(&Picture)>,
    /// Everything that was dictated, newest first. The window lists it and removes from it.
    pub history: History,

    options: Options,
    wake: Wake,
    /// Where recorders keep their files while they run.
    dir: PathBuf,
    now: Instant,

    gestures: Option<Hearing>,
    /// When the system was last asked for the gestures.
    asked_at: Option<Instant>,
    /// Why there are none, so that the log says it once.
    unheard: Option<String>,
    inputs: Vec<Input>,
    /// Since when the key of a gesture is down.
    key_down: Option<Instant>,

    live: Option<Live>,
    /// The language and the graphics card that the model was started with.
    made_with: (Option<String>, bool),
    /// Since when the model has had nothing to do.
    idle_since: Option<Instant>,
    /// Where the next dictation begins on the clock of the model.
    clock: f64,
    /// How much speech the model had heard at the last look.
    spoken: Duration,
    /// When the model last said anything.
    heard_from: Instant,

    capture: Option<Capture>,
    /// The thread that closes the microphone of the dictation before.
    closing: Option<JoinHandle<()>>,
    takes: VecDeque<Take>,
    next: u64,
    /// Texts that wait to be put in, in the order in which they were said.
    outbox: VecDeque<String>,
    /// The text that is being put in, and what will become of it.
    putting: Option<(String, Receiver<Outcome>)>,
    /// The result that the bubble shows, and until when.
    shown: Option<(Phase, Instant)>,
    state: State,
    /// The last picture that the bubble was shown, and when.
    sent: Option<(Picture, Instant)>,
}

impl Dictation {
    /// Dictation as the app runs it: the real keys, the real microphone, the real clipboard and the bubble as a
    /// process of its own. `data` is Echo's own folder, and `wake` asks the window to work, from any thread.
    pub fn new(data: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let mut dictation = Self::made_up(data, wake);
        dictation.recorder = Recorder::start;
        dictation.watcher = Box::new(|triggers| {
            let (watcher, events) = watch::start(triggers, Timing::default())?;
            Ok(Gestures { events, keeper: Some(Box::new(watcher)) })
        });
        dictation.inserter = Arc::new(echo_keys::insert::insert);
        dictation.copier = Arc::new(echo_keys::insert::copy);
        dictation.permission = Box::new(echo_keys::permission::state);
        dictation.memory = Box::new(|| echo_keys::memory::read().ok());
        let mut helper = bubble::Helper::default();
        dictation.bubble = Box::new(move |picture| helper.show(picture));
        dictation
    }

    /// For tests of whatever uses dictation. Like [`Dictation::new`] in everything that can be seen from outside,
    /// but nothing of the system is touched: the sound is made up, no gesture is ever heard, nothing can be typed
    /// or copied, and no bubble appears. A test puts in the seams that it wants to look at.
    #[doc(hidden)]
    pub fn made_up(data: &Path, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let dir = data.join("dictation");
        forget_leftovers(&dir);
        let now = Instant::now();
        Self {
            recorder: Recorder::start_made_up,
            watcher: Box::new(|_| Err(Denied(Permission::Watching).into())),
            inserter: Arc::new(|_, _| Err(Denied(Permission::Typing).into())),
            copier: Arc::new(|_| anyhow::bail!("there is no clipboard here")),
            permission: Box::new(|_| Allowed::Missing),
            memory: Box::new(|| None),
            bubble: Box::new(|_| {}),
            history: History::open(&data.join("dictations.json")),
            options: Options::default(),
            wake: Arc::new(wake),
            dir,
            now,
            gestures: None,
            asked_at: None,
            unheard: None,
            inputs: Vec::new(),
            key_down: None,
            live: None,
            made_with: (None, true),
            idle_since: None,
            clock: 0.0,
            spoken: Duration::ZERO,
            heard_from: now,
            capture: None,
            closing: None,
            takes: VecDeque::new(),
            next: 0,
            outbox: VecDeque::new(),
            putting: None,
            shown: None,
            state: State { phase: Phase::Idle, level: 0.0, seconds: 0, quiet: 0, problem: None, hears_gesture: false },
            sent: None,
        }
    }

    /// Takes over what the settings say. Other gestures are listened to from the next step on.
    pub fn configure(&mut self, options: Options) {
        if options.triggers != self.options.triggers || !options.enabled {
            (self.gestures, self.asked_at) = (None, None);
        }
        self.options = options;
        (self.wake)();
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    /// Begins a dictation, or ends the one that listens: what an ordinary key combination does. It is carried out
    /// in the next step.
    pub fn toggle(&mut self) {
        self.inputs.push(Input::Toggle);
        (self.wake)();
    }

    /// Throws away what is being said and whatever has not been put in yet. Nothing of it is typed, and nothing of
    /// it goes into the history.
    pub fn cancel(&mut self) {
        self.inputs.push(Input::Cancel);
        (self.wake)();
    }

    /// Echo ends. The microphone closes at once, what was being said is gone with it, and the bubble ends because
    /// nobody is left to tell it anything. No step follows this one.
    pub fn quit(&mut self) {
        if let Some(Capture { source, dir, .. }) = self.capture.take() {
            drop(source);
            let _ = std::fs::remove_dir_all(dir);
        }
        (self.takes, self.outbox, self.live) = (VecDeque::new(), VecDeque::new(), None);
        self.gestures = None;
        self.bubble = Box::new(|_| {});
    }

    /// For whoever draws: the same as the bubble shows.
    pub fn state(&self) -> State {
        self.state
    }

    /// The speech model is in memory: loaded for a dictation, and kept for a few minutes after it. Whether it
    /// would fit is a question for before that.
    pub fn has_model(&self) -> bool {
        self.live.is_some()
    }

    /// How much speech the model has found since it was started, written down or not. Tests wait for this and not
    /// for the clock: a computer that is busy hands the sound over late, and then half a second says nothing about
    /// how much of it was heard.
    #[doc(hidden)]
    pub fn heard(&self) -> Duration {
        self.live.as_ref().map_or(Duration::ZERO, Live::spoken)
    }

    /// How soon [`Dictation::work`] has to run again, if nothing else wakes the window before. `None` when
    /// dictation waits for a key and for nothing else.
    pub fn again_in(&self) -> Option<Duration> {
        if self.capture.is_some() {
            return Some(TICK);
        }
        if self.is_busy() {
            return Some(TICK * 2);
        }
        let left = |until: Instant| until.saturating_duration_since(self.now).max(Duration::from_millis(10));
        if let Some((_, until)) = self.shown {
            return Some(left(until));
        }
        if let Some(since) = self.idle_since.filter(|_| self.live.is_some()) {
            return Some(left(since + WARM));
        }
        (self.wants_gestures() && self.gestures.is_none()).then_some(ASK_AGAIN)
    }

    /// One step. Call it from `EchoApp::work`: it looks at what has happened and never waits for anything.
    pub fn work(&mut self, around: &Around<'_>) {
        let now = around.now;
        self.now = now;
        self.hear_gestures(now);
        if !self.options.enabled {
            self.throw_away(now);
        }
        if around.call && self.capture.is_some() {
            // The call comes first, and the microphone is its own now.
            self.end(Fate::Discard, now);
            self.refuse(Problem::Call, now);
        }
        for input in self.take_inputs() {
            match input {
                Input::Gesture(event) => self.gesture(event, around),
                Input::Toggle if self.capture.is_some() => self.end(Fate::Deliver, now),
                Input::Toggle => self.begin(None, around),
                Input::Cancel => self.throw_away(now),
            }
        }
        self.follow_capture(now);
        self.follow_model(now);
        self.follow_takes(now);
        self.put_in(now);
        self.rest(now, around.call);
        self.show(now);
    }

    fn wants_gestures(&self) -> bool {
        self.options.enabled && !self.options.triggers.is_empty()
    }

    /// Something is on its way from a voice to a text field.
    fn is_busy(&self) -> bool {
        self.capture.is_some() || !self.takes.is_empty() || !self.outbox.is_empty() || self.putting.is_some()
    }

    // Keys

    /// Asks the system for the gestures, again and again for as long as it does not allow them: the user may give
    /// the permission at any moment.
    fn hear_gestures(&mut self, now: Instant) {
        if !self.wants_gestures() {
            self.gestures = None;
            return;
        }
        let asked_lately = self.asked_at.is_some_and(|asked| now.saturating_duration_since(asked) < ASK_AGAIN);
        if self.gestures.is_some() || asked_lately {
            return;
        }
        self.asked_at = Some(now);
        match (self.watcher)(&self.options.triggers) {
            Ok(Gestures { events, keeper }) => {
                // An event that waits in a channel wakes nobody, and a window that is covered sleeps.
                let (forward, forwarded) = mpsc::channel();
                let wake = self.wake.clone();
                std::thread::spawn(move || {
                    for event in events {
                        if forward.send(event).is_err() {
                            return;
                        }
                        wake();
                    }
                });
                log::info!("dictation hears its gestures");
                (self.gestures, self.unheard) = (Some(Hearing { events: forwarded, _keeper: keeper }), None);
            }
            Err(error) => {
                let why = format!("{error:#}");
                if self.unheard.as_ref() != Some(&why) {
                    log::info!("dictation does not hear its gestures: {why}");
                    self.unheard = Some(why);
                }
            }
        }
    }

    fn take_inputs(&mut self) -> Vec<Input> {
        let mut inputs = std::mem::take(&mut self.inputs);
        let mut is_lost = false;
        if let Some(hearing) = &self.gestures {
            loop {
                match hearing.events.try_recv() {
                    Ok(event) => inputs.push(Input::Gesture(event)),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        is_lost = true;
                        break;
                    }
                }
            }
        }
        if is_lost {
            // Whoever listened has ended. The next step asks the system again.
            log::warn!("the gestures of dictation are not heard any more");
            (self.gestures, self.key_down) = (None, None);
        }
        inputs
    }

    fn gesture(&mut self, event: watch::Event, around: &Around<'_>) {
        let now = around.now;
        let is_mine = |capture: &Capture| capture.pressed && capture.trigger == Some(event.trigger);
        match event.phase {
            watch::Phase::Began => {
                self.key_down = Some(now);
                match &self.capture {
                    None => self.begin(Some(event.trigger), around),
                    // The key that began it is still down, so this is another gesture. One at a time.
                    Some(capture) if capture.pressed => {}
                    Some(_) => self.end(Fate::Deliver, now),
                }
            }
            watch::Phase::Ended => {
                self.key_down = None;
                let was_held = event.trigger.gesture == Gesture::Hold || event.held > HELD;
                match self.capture.as_mut().filter(|capture| is_mine(capture)) {
                    Some(_) if was_held => self.end(Fate::Deliver, now),
                    // It was a tap. The dictation goes on until the next gesture.
                    Some(capture) => capture.pressed = false,
                    None => {}
                }
            }
            watch::Phase::Cancelled => {
                self.key_down = None;
                if self.capture.as_ref().is_some_and(is_mine) {
                    // Another key came while this one was down: the user is typing after all.
                    self.end(Fate::Discard, now);
                }
            }
        }
    }

    /// Whether a text has to wait because the key of the gesture is down. A key whose release was never told does
    /// not hold a text back forever.
    fn key_is_down(&self, now: Instant) -> bool {
        let is_held = self.capture.as_ref().is_some_and(|capture| capture.pressed);
        self.key_down.is_some_and(|since| is_held || now.saturating_duration_since(since) < KEY_PATIENCE)
    }

    // Listening

    fn begin(&mut self, trigger: Option<Trigger>, around: &Around<'_>) {
        let now = around.now;
        if !self.options.enabled {
            return;
        }
        (self.state.problem, self.shown) = (None, None);
        if around.call {
            return self.refuse(Problem::Call, now);
        }
        let tools = around.tools;
        let (Some(_), Some(_), Some(model)) = (&tools.live, &tools.vad, &tools.model) else {
            return self.refuse(Problem::Model, now);
        };
        if self.live.is_none() {
            let size = std::fs::metadata(model).map_or(0, |file| file.len());
            if (self.memory)().is_some_and(|memory| memory.verdict(size) == Verdict::No) {
                return self.refuse(Problem::Memory, now);
            }
            let made_with = (self.options.spoken.clone(), self.options.use_gpu);
            let options = live::Options { language: made_with.0.clone(), use_gpu: made_with.1 };
            let wake = self.wake.clone();
            match Live::start(tools, options, move || wake()) {
                Ok(live) => {
                    // Nobody reads along, so the model writes down whole phrases only.
                    live.set_watched(false);
                    (self.live, self.made_with) = (Some(live), made_with);
                    (self.clock, self.spoken, self.heard_from) = (0.0, Duration::ZERO, now);
                }
                Err(error) => {
                    log::error!("dictation has no speech model: {error:#}");
                    return self.refuse(Problem::Model, now);
                }
            }
        }
        let Some(live) = &self.live else { return };
        let number = self.next;
        self.next += 1;
        let dir = self.dir.join(format!("{}-{number}", std::process::id()));
        let (input, offset) = (live.input(), self.clock);
        let listener: Listener = Arc::new(move |heard: Heard| {
            let (samples, start) = (heard.samples.to_vec(), offset + heard.start);
            // A model that has given up is found out in the next step.
            let _ = input.send(Sound { speaker: Speaker::Me, samples, rate: heard.rate, start });
        });
        let microphone = self.options.microphone.clone();
        let config = Config { dir: dir.clone(), call: None, microphone, listener: Some(listener) };
        let (sender, opening) = mpsc::channel();
        let (open, wake, before) = (self.recorder, self.wake.clone(), self.closing.take());
        // Opening a headset takes a second, and answering the system's questions much longer.
        std::thread::spawn(move || {
            // One microphone at a time, and one dictation at a time for the model: the one before is closed and
            // has asked for its last word before this one sends its first sound.
            if let Some(before) = before {
                let _ = before.join();
            }
            let made = std::fs::create_dir_all(&config.dir).map_err(anyhow::Error::from);
            let _ = sender.send(made.and_then(|()| open(config)));
            wake();
        });
        log::info!("dictation {number} begins");
        let source = Source::Opening(opening);
        self.capture =
            Some(Capture { take: number, trigger, pressed: trigger.is_some(), source, opened: None, spoke: now, dir });
        let take = Take {
            number,
            phrases: Vec::new(),
            fate: Fate::Deliver,
            closing: None,
            is_closed: false,
            is_written: false,
        };
        self.takes.push_back(take);
        self.idle_since = None;
    }

    fn follow_capture(&mut self, now: Instant) {
        let Some(capture) = &mut self.capture else { return };
        if let Source::Opening(opening) = &capture.source {
            match opening.try_recv() {
                Ok(Ok(recorder)) => {
                    capture.source = Source::Open(recorder);
                    (capture.opened, capture.spoke) = (Some(now), now);
                }
                Err(TryRecvError::Empty) => {}
                failed => {
                    if let Ok(Err(error)) = failed {
                        log::error!("the microphone of dictation was not opened: {error:#}");
                    }
                    let (number, dir) = (capture.take, capture.dir.clone());
                    self.capture = None;
                    // Nothing was heard, so there is no last word to wait for.
                    self.takes.retain(|take| take.number != number);
                    std::thread::spawn(move || drop(std::fs::remove_dir_all(dir)));
                    self.clock += BETWEEN;
                    return self.refuse(Problem::Microphone, now);
                }
            }
        }
        let Some(opened) = capture.opened else { return };
        if let Some(live) = &self.live {
            let spoken = live.spoken();
            if spoken > self.spoken {
                (self.spoken, capture.spoke) = (spoken, now);
            }
        }
        let (number, spoke) = (capture.take, capture.spoke);
        // Silence first: after half a minute of it the cursor may be anywhere, however long the dictation was.
        if now.saturating_duration_since(spoke) >= SILENCE {
            log::info!("dictation {number} ends in silence");
            self.end(Fate::Keep, now);
        } else if now.saturating_duration_since(opened) >= LONGEST {
            log::info!("dictation {number} has reached its limit");
            self.end(Fate::Deliver, now);
        }
    }

    /// Closes the microphone and asks the model for the last words. `fate` says what becomes of the text.
    fn end(&mut self, fate: Fate, now: Instant) {
        let Some(capture) = self.capture.take() else { return };
        let (closed, closing) = mpsc::channel();
        if let Some(take) = self.takes.iter_mut().find(|take| take.number == capture.take) {
            (take.fate, take.closing) = (fate, Some(closing));
        }
        if let Source::Open(recorder) = &capture.source {
            self.clock += recorder.elapsed().as_secs_f64();
        }
        self.clock += BETWEEN;
        self.heard_from = now;
        let input = self.live.as_ref().map(Live::input);
        let (wake, mark, dir) = (self.wake.clone(), capture.take, capture.dir);
        let source = capture.source;
        // Closing a device takes a moment, and one that is still being opened has to be waited for.
        self.closing = Some(std::thread::spawn(move || {
            let recorder = match source {
                Source::Open(recorder) => Some(recorder),
                Source::Opening(opening) => match opening.recv() {
                    Ok(Ok(recorder)) => Some(recorder),
                    Ok(Err(error)) => {
                        log::error!("the microphone of dictation was not opened: {error:#}");
                        None
                    }
                    Err(_) => None,
                },
            };
            let was_open = recorder.is_some();
            if let Some(recorder) = recorder
                && let Err(error) = recorder.stop()
            {
                log::warn!("the microphone of dictation was not closed properly: {error:#}");
            }
            // Only now has the model been sent everything, so only now can it be asked for the last word.
            if let Some(input) = input {
                input.finish_phrase(mark);
            }
            let _ = std::fs::remove_dir_all(&dir);
            let _ = closed.send(was_open);
            wake();
        }));
        log::info!("dictation {mark} ends");
    }

    /// Everything that has not been put in yet is thrown away: what is being said, and what is being written down.
    fn throw_away(&mut self, now: Instant) {
        self.end(Fate::Discard, now);
        for take in &mut self.takes {
            take.fate = Fate::Discard;
        }
        self.outbox.clear();
    }

    // Writing down

    fn follow_model(&mut self, now: Instant) {
        let mut failed = None;
        while let Some(event) = self.live.as_ref().and_then(Live::event) {
            self.heard_from = now;
            match event {
                live::Event::Phrase(phrase) => {
                    // The ends come back in the order in which they were asked for, so the words are those of the
                    // first dictation that still waits for its end.
                    if let Some(take) = self.takes.iter_mut().find(|take| !take.is_written) {
                        take.phrases.push(phrase.text);
                    }
                }
                live::Event::Finished(mark) => {
                    if let Some(take) = self.takes.iter_mut().find(|take| take.number == mark) {
                        take.is_written = true;
                    }
                }
                live::Event::Failed(problem) => failed = Some(problem),
                live::Event::Ready | live::Event::Draft(..) | live::Event::Gone(_) | live::Event::Behind(_) => {}
            }
        }
        if let Some(problem) = failed {
            log::error!("the speech model of dictation gave up: {problem}");
            self.give_up(now);
        }
    }

    /// The model is of no use any more. Whatever waited for it is told so, and the next dictation gets a new one.
    fn give_up(&mut self, now: Instant) {
        let was_wanted = self.takes.iter().any(|take| take.fate != Fate::Discard);
        self.end(Fate::Discard, now);
        self.takes.clear();
        self.live = None;
        if was_wanted {
            self.refuse(Problem::Recognition, now);
        }
    }

    fn follow_takes(&mut self, now: Instant) {
        let mut has_closed = false;
        for take in &mut self.takes {
            let Some(closing) = &take.closing else { continue };
            match closing.try_recv() {
                Err(TryRecvError::Empty) => continue,
                Ok(false) if take.fate != Fate::Discard => take.fate = Fate::Refuse(Problem::Microphone),
                _ => {}
            }
            (take.closing, take.is_closed, has_closed) = (None, true, true);
        }
        if has_closed {
            self.heard_from = now;
        }
        let is_waited_for = self.takes.iter().any(|take| take.is_closed && !take.is_written);
        if is_waited_for && now.saturating_duration_since(self.heard_from) > PATIENCE {
            log::error!("the speech model of dictation has said nothing for {PATIENCE:?}");
            return self.give_up(now);
        }
        while self.takes.front().is_some_and(|take| take.is_closed && take.is_written) {
            let Some(take) = self.takes.pop_front() else { break };
            match (take.fate, tidy(&take.phrases)) {
                (Fate::Discard, _) => {}
                (Fate::Refuse(problem), _) => self.refuse(problem, now),
                (_, None) => self.refuse(Problem::Nothing, now),
                (Fate::Keep, Some(text)) => {
                    self.remember(&text, Became::Kept);
                    self.refuse(Problem::Silence, now);
                }
                (Fate::Deliver, Some(text)) => self.outbox.push_back(text),
            }
        }
    }

    // Putting in

    fn put_in(&mut self, now: Instant) {
        if let Some((text, putting)) = &self.putting {
            let outcome = match putting.try_recv() {
                Ok(outcome) => outcome,
                Err(TryRecvError::Empty) => return,
                // Whatever was to put it in has broken down. The text is still here.
                Err(TryRecvError::Disconnected) => Outcome::OnlyKept,
            };
            let text = text.clone();
            self.putting = None;
            let became = match outcome {
                Outcome::Inserted => Became::Inserted,
                Outcome::Copied | Outcome::NotTyped => Became::Copied,
                Outcome::OnlyKept => Became::Kept,
            };
            self.remember(&text, became);
            match outcome {
                Outcome::Inserted => self.shown = Some((Phase::Inserted, now + SHOWN)),
                Outcome::Copied => self.shown = Some((Phase::Copied, now + SHOWN_WORDS)),
                Outcome::NotTyped => self.refuse(Problem::Typing, now),
                Outcome::OnlyKept => self.refuse(Problem::Clipboard, now),
            }
        }
        if self.key_is_down(now) {
            return;
        }
        let Some(text) = self.outbox.pop_front() else { return };
        // Asked every time: the user may have given the permission a moment ago, or taken it away.
        let way =
            ((self.permission)(Permission::Typing) == Allowed::Allowed).then(|| way_for(&text, self.options.paste));
        let (inserter, copier, wake) = (self.inserter.clone(), self.copier.clone(), self.wake.clone());
        let (sender, putting) = mpsc::channel();
        let typed = text.clone();
        // A long text takes half a second as keys, and a paste as long.
        std::thread::spawn(move || {
            let _ = sender.send(put(&typed, way, &inserter, &copier));
            wake();
        });
        self.putting = Some((text, putting));
    }

    fn remember(&mut self, text: &str, became: Became) {
        if let Err(error) = self.history.add(text, became) {
            log::error!("a dictation was not written into the history: {error:#}");
        }
    }

    // Resting

    /// Lets the model go when it has not been needed for a while, or must not stay: a call wants the memory, or the
    /// settings want another model.
    fn rest(&mut self, now: Instant, call: bool) {
        if self.is_busy() || self.live.is_none() {
            self.idle_since = None;
            return;
        }
        let since = *self.idle_since.get_or_insert(now);
        let is_stale = self.made_with != (self.options.spoken.clone(), self.options.use_gpu);
        if call || is_stale || !self.options.enabled || now.saturating_duration_since(since) >= WARM {
            log::info!("the speech model of dictation is let go");
            (self.live, self.idle_since) = (None, None);
        }
    }

    // Showing

    fn refuse(&mut self, problem: Problem, now: Instant) {
        log::info!("dictation says: {problem:?}");
        self.state.problem = Some(problem);
        self.shown = Some((Phase::Refused(problem), now + SHOWN_WORDS));
    }

    fn show(&mut self, now: Instant) {
        if self.shown.is_some_and(|(_, until)| now >= until) {
            self.shown = None;
        }
        let is_wanted = self.takes.iter().any(|take| take.fate != Fate::Discard);
        let (mut level, mut seconds, mut quiet, mut sign) = (0.0, 0, 0, Sign::None);
        let phase = match (&self.capture, self.shown) {
            (Some(capture), _) => {
                sign = match capture.trigger {
                    Some(trigger) => Sign::of(trigger),
                    None => self.options.shortcut.clone().map_or(Sign::None, Sign::Words),
                };
                match (&capture.source, capture.opened) {
                    (Source::Open(recorder), Some(opened)) => {
                        level = loudness(recorder.microphone().map_or(0.0, |status| status.level));
                        seconds = now.saturating_duration_since(opened).as_secs() as u32;
                        quiet = now.saturating_duration_since(capture.spoke).as_secs() as u32;
                        Phase::Listening
                    }
                    _ => Phase::Opening,
                }
            }
            (None, _) if is_wanted || !self.outbox.is_empty() || self.putting.is_some() => Phase::Writing,
            (None, Some((phase, _))) => phase,
            (None, None) => Phase::Idle,
        };
        self.state = State { phase, level, seconds, quiet, hears_gesture: self.gestures.is_some(), ..self.state };
        let picture = Picture {
            phase,
            strip: self.options.strip && self.options.enabled,
            // In steps that an eye can tell apart, so that a room that hums does not fill the pipe.
            level: (level * 32.0).round() / 32.0,
            seconds,
            sign,
            language: self.options.language.code().to_owned(),
            dark: self.options.dark,
        };
        let is_new = match &self.sent {
            // Nothing is started for a bubble that has nothing to show.
            None => picture.is_seen(),
            Some((sent, at)) if sent.phase == picture.phase => {
                *sent != picture && now.saturating_duration_since(*at) >= TICK
            }
            Some((sent, _)) => *sent != picture,
        };
        if is_new {
            (self.bubble)(&picture);
            self.sent = Some((picture, now));
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        // The microphone closes with its recorder. Its file goes with it, or at the next start.
        if let Some(Capture { source, dir, .. }) = self.capture.take() {
            drop(source);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Puts a text in, on a thread of its own, and falls back on the clipboard where typing does not work. `way` is
/// `None` when Echo may not type.
fn put(text: &str, way: Option<Way>, inserter: &Inserter, copier: &Copier) -> Outcome {
    let has_failed = match way.map(|way| inserter(text, way)) {
        Some(Ok(clipboard)) => {
            if let Clipboard::Lost(why) = clipboard {
                log::info!("what the clipboard had before the dictation could not be put back: {why:?}");
            }
            return Outcome::Inserted;
        }
        // The permission went away between the look at it and the keys.
        Some(Err(error)) if error.is::<Denied>() => false,
        Some(Err(error)) => {
            log::warn!("a dictation was not typed: {error:#}");
            true
        }
        None => false,
    };
    match copier(text) {
        Ok(()) if has_failed => Outcome::NotTyped,
        Ok(()) => Outcome::Copied,
        Err(error) => {
            log::warn!("a dictation was not copied: {error:#}");
            Outcome::OnlyKept
        }
    }
}

/// Keys by default. Through the clipboard when the settings say so, and when the text has line breaks: as keys
/// they would send a message in a chat, or run a line in a terminal.
pub fn way_for(text: &str, paste: bool) -> Way {
    if paste || text.trim_end().contains('\n') { Way::Paste } else { Way::Keys { line_break: LineBreak::ShiftEnter } }
}

/// What goes into the program in front: the phrases as one text, with one space between words and one after the
/// last, so that the next dictation does not stick to it. `None` when there is not a single word.
pub fn tidy(phrases: &[String]) -> Option<String> {
    let said = phrases.join(" ");
    let lines: Vec<String> = said
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n") + " ")
}

/// A level on the scale of the level meter of a call: 54 decibels from nothing to everything.
fn loudness(level: f32) -> f32 {
    if level <= 0.0 { 0.0 } else { (1.0 + 20.0 * level.log10() / 54.0).clamp(0.0, 1.0) }
}

/// Removes what recorders of an earlier Echo have left behind when it ended in the middle of a dictation. On a
/// thread of its own: the folder may be large, and nobody waits for it.
fn forget_leftovers(dir: &Path) {
    let (dir, mine) = (dir.to_owned(), format!("{}-", std::process::id()));
    std::thread::spawn(move || {
        let Ok(left) = std::fs::read_dir(&dir) else { return };
        // Not what this very Echo may have begun in the meantime.
        for item in left.flatten().filter(|item| !item.file_name().to_string_lossy().starts_with(&mine)) {
            log::info!("removing the sound of a dictation that never ended: {}", item.path().display());
            let _ = std::fs::remove_dir_all(item.path());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_trimmed_has_one_space_between_words_and_one_after_it() {
        let phrases = |phrases: &[&str]| tidy(&phrases.iter().map(|phrase| (*phrase).to_owned()).collect::<Vec<_>>());
        assert_eq!(phrases(&["  Привет,   это\tдиктовка. "]).as_deref(), Some("Привет, это диктовка. "));
        assert_eq!(phrases(&["Первая фраза.", " Вторая фраза."]).as_deref(), Some("Первая фраза. Вторая фраза. "));
        // The next dictation begins after the space, so two of them do not stick together.
        let two = phrases(&["Раз."]).unwrap() + &phrases(&["Два."]).unwrap();
        assert_eq!(two, "Раз. Два. ");
        // Lines stay lines, without the spaces around them and without empty ones.
        assert_eq!(phrases(&["Список:\n  молоко \n\n хлеб"]).as_deref(), Some("Список:\nмолоко\nхлеб "));
        for nothing in [&[][..], &[""], &["   ", "\n\t"]] {
            assert_eq!(phrases(nothing), None, "{nothing:?} is nothing to put in");
        }
    }

    #[test]
    fn a_text_is_typed_as_keys_unless_it_has_line_breaks_or_the_settings_want_the_clipboard() {
        let keys = Way::Keys { line_break: LineBreak::ShiftEnter };
        assert_eq!(way_for("Привет, это диктовка. ", false), keys);
        assert_eq!(way_for("Привет, это диктовка. ", true), Way::Paste);
        // As keys the break would send the first line of a chat message on its way.
        assert_eq!(way_for("Список:\nмолоко ", false), Way::Paste);
        assert_eq!(way_for("Одна строка\n", false), keys, "a break at the very end is no second line");
    }

    #[test]
    fn the_wave_of_the_bubble_moves_on_the_scale_of_a_level_meter() {
        assert_eq!(loudness(0.0), 0.0);
        assert_eq!(loudness(1.0), 1.0);
        assert_eq!(loudness(7.5), 1.0);
        // A voice at a tenth of the full level still moves the wave by more than half.
        assert!((loudness(0.1) - 0.63).abs() < 0.01, "{}", loudness(0.1));
        assert_eq!(loudness(0.001), 0.0, "below the scale there is nothing to see");
    }
}
