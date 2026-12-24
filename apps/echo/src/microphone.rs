//! The microphone of the whole system during a call: whether any program hears it, and which one they all get.
//!
//! Everything here reaches beyond Echo: a microphone that is switched off here is silent in the meeting as well. And
//! everything here asks the sound system, which may take seconds when it is not well. So nothing is asked from the
//! thread that draws the window. Every question goes to a thread of its own, the window shows what was last known,
//! and it asks again once a second for as long as that matters.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{Result, bail};
use echo_capture::system_wide;
pub use echo_capture::system_wide::{Input, MuteControl};

/// The sound settings of a system, as far as Echo reads and changes them: see `echo_capture::system_wide` for what
/// each of them does. The real one is [`System`]. Tests make one up that keeps a state they can change.
pub trait SoundSystem: Send + Sync {
    fn inputs(&self) -> Result<Vec<Input>>;
    fn is_muted(&self) -> Result<bool>;
    fn set_muted(&self, muted: bool, folder: &Path) -> Result<()>;
    fn use_input(&self, id: &str, folder: &Path) -> Result<()>;
    fn left_muted(&self, folder: &Path) -> Result<bool>;
}

/// The sound settings of this computer.
pub struct System;

impl SoundSystem for System {
    fn inputs(&self) -> Result<Vec<Input>> {
        system_wide::inputs()
    }

    fn is_muted(&self) -> Result<bool> {
        system_wide::is_muted()
    }

    fn set_muted(&self, muted: bool, folder: &Path) -> Result<()> {
        system_wide::set_muted(muted, folder)
    }

    fn use_input(&self, id: &str, folder: &Path) -> Result<()> {
        system_wide::use_input(id, folder)
    }

    fn left_muted(&self, folder: &Path) -> Result<bool> {
        system_wide::left_muted(folder)
    }
}

/// No sound settings at all: what a window has until it is given some. A test that forgets to make a system up
/// cannot reach the real microphone that way.
pub struct Unconnected;

impl SoundSystem for Unconnected {
    fn inputs(&self) -> Result<Vec<Input>> {
        bail!("no sound settings are connected")
    }

    fn is_muted(&self) -> Result<bool> {
        bail!("no sound settings are connected")
    }

    fn set_muted(&self, _: bool, _: &Path) -> Result<()> {
        bail!("no sound settings are connected")
    }

    fn use_input(&self, _: &str, _: &Path) -> Result<()> {
        bail!("no sound settings are connected")
    }

    fn left_muted(&self, _: &Path) -> Result<bool> {
        Ok(false)
    }
}

/// What the system said about its microphones at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub inputs: Vec<Input>,
    /// Nobody hears the default microphone.
    pub is_off: bool,
}

impl Known {
    /// The microphone that programs get when they do not ask for a particular one.
    pub fn default_input(&self) -> Option<&Input> {
        self.inputs.iter().find(|input| input.is_default)
    }
}

/// What is asked of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Off,
    On,
    /// Another microphone for every program.
    Choose,
}

enum Answer {
    Looked(Result<Known>),
    /// What became of a wish, with the microphone that was asked for if it was one, and what the system says
    /// afterwards.
    Changed(Wish, Option<String>, Result<()>, Result<Known>),
    Left(bool),
}

/// Something that the window has to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Every program gets another microphone now, because the user chose it here: the one with this id.
    Chosen(String),
}

/// Draws the window again: an answer has arrived.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// How often the system is asked while it matters, in seconds.
const EVERY: f64 = 1.0;

/// The microphone that every program gets, as the window knows it: what the system said last, what the user wants,
/// and what Echo has asked of the system and not been answered yet.
pub struct SystemWide {
    /// Whom to ask. The window that was started for a user has [`System`], every other one has what it was given.
    pub system: Arc<dyn SoundSystem>,
    /// Where the system notes which microphones Echo has switched off, so that the note outlives a crash.
    folder: PathBuf,
    /// What the system said last. `None` until it has answered once.
    pub known: Option<Known>,
    /// The user wants nobody to hear the microphone, until the call ends or until told otherwise.
    pub wants_off: bool,
    /// Echo has switched a microphone off and has not switched it on again.
    has_switched_off: bool,
    /// Since the user asked for silence, the system has said that there is silence.
    was_off_as_wished: bool,
    /// The system has brought the microphone back by itself during this call, and Echo has switched it off again.
    pub was_brought_back: bool,
    /// What could not be done, and why in the words of the system.
    pub problem: Option<(Wish, String)>,
    /// A microphone that Echo switched off is still off, and no call runs: after a crash, or after a call whose end
    /// could not switch it on.
    pub was_left_off: bool,
    has_asked_what_was_left: bool,
    /// When the system was last asked, in seconds of the interface clock.
    asked: Option<f64>,
    answers: (Sender<Answer>, Receiver<Answer>),
    /// Threads that have not answered yet.
    unanswered: Arc<AtomicUsize>,
    is_looking: bool,
    /// The wish that is with the system right now.
    changing: Option<Wish>,
    /// Wishes that wait for it. The system is asked for one thing at a time, so that "off" and "on" reach it in
    /// the order in which they were wanted: two threads that ask at once are answered in any order.
    waiting: VecDeque<(Wish, Option<String>)>,
}

impl SystemWide {
    pub fn new(system: Arc<dyn SoundSystem>, folder: PathBuf) -> Self {
        Self {
            system,
            folder,
            known: None,
            wants_off: false,
            has_switched_off: false,
            was_off_as_wished: false,
            was_brought_back: false,
            problem: None,
            was_left_off: false,
            has_asked_what_was_left: false,
            asked: None,
            answers: mpsc::channel(),
            unanswered: Arc::default(),
            is_looking: false,
            changing: None,
            waiting: VecDeque::new(),
        }
    }

    /// Whether nobody hears the microphone, as far as the system has said.
    pub fn is_off(&self) -> bool {
        self.known.as_ref().is_some_and(|known| known.is_off)
    }

    /// The microphone that every program gets.
    pub fn default_input(&self) -> Option<&Input> {
        self.known.as_ref().and_then(Known::default_input)
    }

    /// Whether the system can switch the default microphone off at all. Until the system has answered, nobody
    /// knows, and then it is tried.
    pub fn can_switch(&self) -> bool {
        match &self.known {
            Some(known) => known.default_input().is_some_and(|input| input.mute != MuteControl::Missing),
            None => true,
        }
    }

    /// The microphone is silent because its volume was turned all the way down: it has no switch.
    pub fn is_off_by_volume(&self) -> bool {
        self.is_off() && self.default_input().is_some_and(|input| input.mute == MuteControl::Volume)
    }

    /// The system has been asked for another microphone and has not answered yet.
    pub fn is_choosing(&self) -> bool {
        self.changing == Some(Wish::Choose) || self.waiting.iter().any(|(wish, _)| *wish == Wish::Choose)
    }

    /// A question is with the system and has not been answered. Tests wait for this.
    pub fn is_asking(&self) -> bool {
        self.unanswered.load(Ordering::Relaxed) > 0
    }

    /// Whether the system is asked again and again right now: during a call, and for as long as a microphone that
    /// Echo has switched off is still off.
    pub fn is_watched(&self, in_call: bool) -> bool {
        in_call || self.has_switched_off
    }

    /// Switches the microphone off for every program, or on again. The wish is remembered at once, the system is
    /// asked on a thread of its own, and [`SystemWide::update`] hears what became of it.
    pub fn switch(&mut self, off: bool, wake: &Wake) {
        self.wants_off = off;
        if !off {
            (self.was_off_as_wished, self.was_brought_back) = (false, false);
        }
        self.change(if off { Wish::Off } else { Wish::On }, None, wake);
    }

    /// Off if it is on, and on if it is off. While the system has not answered the last wish yet, that wish is
    /// what counts: two presses in a row are "off" and "on" again, not "off" twice.
    pub fn toggle(&mut self, wake: &Wake) {
        let is_switching = matches!(self.changing, Some(Wish::Off | Wish::On)) || !self.waiting.is_empty();
        let is_off = if is_switching { self.wants_off } else { self.is_off() };
        self.switch(!is_off, wake);
    }

    /// Makes another microphone the one that every program gets.
    pub fn choose(&mut self, id: String, wake: &Wake) {
        self.change(Wish::Choose, Some(id), wake);
    }

    /// The call is over: what Echo has switched off is switched on, and what was wanted during the call is
    /// forgotten. A microphone that somebody else has switched off is left alone.
    pub fn end_call(&mut self, wake: &Wake) {
        if self.has_switched_off || self.wants_off {
            self.change(Wish::On, None, wake);
        }
        (self.wants_off, self.was_off_as_wished, self.was_brought_back, self.problem) = (false, false, false, None);
    }

    /// The answer to the question about a microphone that was left off: switch it on, or leave it. Either way the
    /// question is not asked again until Echo starts the next time.
    pub fn settle_what_was_left(&mut self, switch_on: bool, wake: &Wake) {
        self.was_left_off = false;
        if switch_on {
            self.change(Wish::On, None, wake);
        } else {
            // Left off on purpose: the end of the next call does not switch it on either.
            self.has_switched_off = false;
        }
    }

    /// Takes in what the system has answered, and asks again when it is time: once a second during a call, and for
    /// as long as a microphone that Echo has switched off is still off. `now` is the interface clock in seconds.
    pub fn update(&mut self, now: f64, in_call: bool, wake: &Wake) -> Vec<Event> {
        let mut events = Vec::new();
        while let Ok(answer) = self.answers.1.try_recv() {
            match answer {
                Answer::Looked(known) => {
                    self.is_looking = false;
                    self.take(known);
                    self.keep_silence(in_call, wake);
                }
                Answer::Changed(wish, id, result, known) => {
                    self.changing = None;
                    match result {
                        Ok(()) => match wish {
                            Wish::Off => self.has_switched_off = true,
                            Wish::On => (self.has_switched_off, self.was_left_off) = (false, false),
                            Wish::Choose => events.extend(id.map(Event::Chosen)),
                        },
                        Err(error) => {
                            log::warn!("the microphone of the system: {wish:?} failed: {error:#}");
                            // The button shows what is, not what was hoped for.
                            self.wants_off &= wish != Wish::Off;
                            // Still off after the call that switched it off: the window asks what to do.
                            self.was_left_off |= wish == Wish::On && !in_call && self.has_switched_off;
                            self.problem = Some((wish, format!("{error:#}")));
                        }
                    }
                    self.take(known);
                    self.ask_for_the_next(wake);
                }
                Answer::Left(left) => {
                    // The microphone that was left off is Echo's to switch on, and is watched until it is on.
                    (self.was_left_off, self.has_switched_off) = (left, self.has_switched_off || left);
                }
            }
        }
        if !self.has_asked_what_was_left {
            self.has_asked_what_was_left = true;
            self.ask(wake, |system, folder| Answer::Left(system.left_muted(folder).unwrap_or(false)));
        }
        let is_due = self.asked.is_none_or(|asked| now - asked >= EVERY);
        if self.is_watched(in_call) && is_due && !self.is_looking && self.changing.is_none() {
            (self.asked, self.is_looking) = (Some(now), true);
            self.ask(wake, |system, _| Answer::Looked(look(system)));
        }
        events
    }

    /// Before the window closes for good: what Echo has switched off is switched on, and the system gets a moment
    /// for it. The window is going away, so this one question may wait for its answer.
    pub fn switch_on_before_exit(&mut self) {
        /// As long as the sound system itself is given for an answer.
        const PATIENCE: Duration = Duration::from_secs(3);
        if !(self.has_switched_off || self.wants_off) || self.was_left_off {
            return;
        }
        let (system, folder) = (self.system.clone(), self.folder.clone());
        let (answer, answered) = mpsc::channel();
        let asked = std::thread::Builder::new().name("microphone".into()).spawn(move || {
            let _ = answer.send(system.set_muted(false, &folder));
        });
        if asked.is_ok()
            && let Ok(Err(error)) = answered.recv_timeout(PATIENCE)
        {
            log::error!("the microphone stays switched off after Echo: {error:#}");
        }
    }

    fn take(&mut self, known: Result<Known>) {
        match known {
            Ok(known) => {
                self.was_off_as_wished |= self.wants_off && known.is_off;
                if self.was_left_off && !known.is_off {
                    // Somebody has switched it on in the meantime: there is nothing left to ask.
                    (self.was_left_off, self.has_switched_off) = (false, false);
                }
                self.known = Some(known);
            }
            Err(error) => log::debug!("the sound system does not say what its microphones do: {error:#}"),
        }
    }

    /// The system changes the default microphone by itself, for example when a headset connects, and the new one
    /// is on whatever the old one was. Whoever asked for silence gets it again, and is told so once.
    fn keep_silence(&mut self, in_call: bool, wake: &Wake) {
        let is_heard = self.known.as_ref().is_some_and(|known| !known.is_off);
        if in_call && self.wants_off && is_heard && self.changing.is_none() {
            // A wish that the system has not carried out yet is not a microphone that came back.
            self.was_brought_back |= std::mem::take(&mut self.was_off_as_wished);
            self.change(Wish::Off, None, wake);
        }
    }

    fn change(&mut self, wish: Wish, id: Option<String>, wake: &Wake) {
        self.problem = None;
        self.waiting.push_back((wish, id));
        self.ask_for_the_next(wake);
    }

    /// Hands the system the wish that has waited longest, once it has answered the one before.
    fn ask_for_the_next(&mut self, wake: &Wake) {
        if self.changing.is_some() {
            return;
        }
        let Some((wish, id)) = self.waiting.pop_front() else { return };
        self.changing = Some(wish);
        self.ask(wake, move |system, folder| {
            let result = match wish {
                Wish::Off => system.set_muted(true, folder),
                Wish::On => system.set_muted(false, folder),
                Wish::Choose => system.use_input(id.as_deref().unwrap_or_default(), folder),
            };
            Answer::Changed(wish, id, result, look(system))
        });
    }

    /// Asks the system on a thread of its own. The answer is taken in by the next [`SystemWide::update`].
    fn ask(&mut self, wake: &Wake, question: impl FnOnce(&dyn SoundSystem, &Path) -> Answer + Send + 'static) {
        let (system, folder, answers) = (self.system.clone(), self.folder.clone(), self.answers.0.clone());
        let (unanswered, wake) = (self.unanswered.clone(), wake.clone());
        unanswered.fetch_add(1, Ordering::Relaxed);
        let asked = std::thread::Builder::new().name("microphone".into()).spawn(move || {
            let _ = answers.send(question(&*system, &folder));
            unanswered.fetch_sub(1, Ordering::Relaxed);
            wake();
        });
        if let Err(error) = asked {
            // Nobody will answer, so nothing may go on waiting.
            log::error!("no thread for a question to the sound system: {error}");
            self.unanswered.fetch_sub(1, Ordering::Relaxed);
            (self.is_looking, self.changing) = (false, None);
            self.waiting.clear();
        }
    }
}

fn look(system: &dyn SoundSystem) -> Result<Known> {
    Ok(Known { inputs: system.inputs()?, is_off: system.is_muted()? })
}
