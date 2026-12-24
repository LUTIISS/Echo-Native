//! Text while people are still talking.
//!
//! The recorder passes on what it hears. One thread listens for phrases (`ear.rs`), another one writes them down
//! (`scribe.rs`), and `whisper-live` does the hard part in two processes of its own. After the call the whole
//! recording is transcribed once more, without hurry, so a mistake made here does not stay.

mod ear;
mod helper;
mod scribe;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SendError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};

use crate::model::{Segment, Speaker};
use crate::tools::Tools;
use ear::Ears;
use helper::{SpeechModel, WhisperModel};

/// A piece of a track, as the recorder hears it.
pub struct Sound {
    pub speaker: Speaker,
    pub samples: Vec<f32>,
    pub rate: u32,
    /// Seconds from the start of the call to the first sample.
    pub start: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The model is in memory, and text can appear.
    Ready,
    /// What somebody is saying right now. It will still change. An empty text means that it was nothing.
    Draft(Speaker, String),
    /// Somebody has finished a phrase. It takes the place of the draft.
    Phrase(Segment),
    /// This phrase was only the other side, heard through the speakers.
    Gone(String),
    /// The text is this many seconds late. Zero when it has caught up.
    Behind(u32),
    /// Everything that was heard before [`Input::finish_phrase`] was called with this number has been written down.
    Finished(u64),
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// A Whisper language code. `None` detects the language.
    pub language: Option<String>,
    pub use_gpu: bool,
}

/// What has been written down so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub is_ready: bool,
    /// By time.
    pub phrases: Vec<Segment>,
    /// What each side is saying right now.
    pub drafts: [String; 2],
    /// How many seconds the text is late, if that is worth mentioning.
    pub behind: u32,
    pub problem: Option<String>,
}

impl Text {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Ready => self.is_ready = true,
            Event::Draft(speaker, text) => self.drafts[speaker as usize] = text,
            Event::Phrase(phrase) => {
                if let Some(speaker) = phrase.speaker {
                    self.drafts[speaker as usize].clear();
                }
                // Two people may talk at once, and the one who began first may be written down last.
                let place = self.phrases.partition_point(|other| other.start_time <= phrase.start_time);
                self.phrases.insert(place, phrase);
            }
            Event::Gone(id) => self.phrases.retain(|phrase| phrase.id != id),
            Event::Behind(seconds) => self.behind = seconds,
            // Only whoever has asked waits for it.
            Event::Finished(_) => {}
            Event::Failed(message) => self.problem = Some(message),
        }
    }
}

/// Tells speech from other sounds.
pub(crate) trait Speech: Send {
    /// The probability of speech for every [`ear::WINDOW`] of samples.
    fn judge(&mut self, speaker: Speaker, samples: &[f32]) -> Result<Vec<f32>>;
}

/// Writes down what was said.
pub(crate) trait Recognizer: Send {
    /// Returns the language and the text. A quick answer may have mistakes.
    fn recognize(&mut self, samples: &[f32], language: Option<&str>, quick: bool) -> Result<(String, String)>;

    /// Tells the model which names to expect.
    fn expect(&mut self, _names: &str) -> Result<()> {
        Ok(())
    }
}

/// What reaches the ears, in the order in which it was sent.
pub(crate) enum Heard {
    Sound(Sound),
    /// Nothing more comes for now. The number comes back with [`Event::Finished`].
    End(u64),
}

/// Where the recorder sends what it hears. Any thread may hold one.
#[derive(Clone)]
pub struct Input(Sender<Heard>);

impl Input {
    /// Fails when nobody listens any more. The recording goes on without its text then.
    pub fn send(&self, sound: Sound) -> Result<(), SendError<Sound>> {
        self.0.send(Heard::Sound(sound)).map_err(|SendError(heard)| match heard {
            Heard::Sound(sound) => SendError(sound),
            Heard::End(_) => unreachable!("a sound was sent"),
        })
    }

    /// Ends the phrase that is being said at once, without waiting for a pause, and keeps the models in memory for
    /// what comes next. [`Event::Finished`] comes with the same number when everything that was sent before is
    /// written down, the last words included. Dictation ends this way: its user has said that it is over.
    ///
    /// What is sent afterwards has to begin later on the clock of [`Sound::start`] than what was sent before.
    pub fn finish_phrase(&self, mark: u64) {
        // Without ears there is nobody to finish anything, and `Event::Failed` has said so.
        let _ = self.0.send(Heard::End(mark));
    }
}

/// Running recognition. Dropping it ends it.
pub struct Live {
    sound: Input,
    events: Receiver<Event>,
    watched: Arc<AtomicBool>,
    /// How many windows of speech the ears have found.
    spoken: Arc<AtomicU64>,
    names: Names,
    #[expect(dead_code, reason = "its end is the signal")]
    wanted: Wanted,
}

/// Tells the threads when nobody is interested any more.
struct Wanted(Arc<AtomicBool>);

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Names and terms that may be said. They come out right much more often when the model expects them.
#[derive(Clone, Default)]
pub struct Names(Arc<Mutex<Option<String>>>);

impl Names {
    pub fn expect(&self, names: String) {
        *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(names);
    }

    pub(crate) fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()
    }
}

impl Live {
    /// Returns at once. The model needs a few seconds to load, and nothing said in the meantime is lost. `wake` is
    /// called whenever there is an event.
    pub fn start(tools: &Tools, options: Options, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let program = tools.live.clone().context("whisper-live is not installed")?;
        let speech = tools.vad.clone().context("the speech model is missing")?;
        let model = tools.model.clone().context("the Whisper model is not downloaded")?;
        let use_gpu = options.use_gpu;
        Ok(Self::with(
            {
                let program = program.clone();
                move || Ok(Box::new(SpeechModel::open(&program, &speech)?) as _)
            },
            move || {
                let opened = WhisperModel::open(&program, &model, use_gpu).or_else(|error| {
                    if !use_gpu {
                        return Err(error);
                    }
                    log::warn!("live text cannot use the graphics card: {error:#}");
                    WhisperModel::open(&program, &model, false)
                });
                Ok(Box::new(opened?) as _)
            },
            options.language,
            wake,
        ))
    }

    /// Both models are opened on the threads that use them.
    pub(crate) fn with(
        speech: impl FnOnce() -> Result<Box<dyn Speech>> + Send + 'static,
        recognizer: impl FnOnce() -> Result<Box<dyn Recognizer>> + Send + 'static,
        language: Option<String>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (sound, heard) = mpsc::channel();
        let (jobs, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        let watched = Arc::new(AtomicBool::new(true));
        let spoken = Arc::new(AtomicU64::new(0));
        let names = Names::default();
        let is_over = Arc::new(AtomicBool::new(false));
        let wanted = Wanted(is_over.clone());
        let send = Arc::new(move |event| {
            let _ = outbox.send(event);
            wake();
        });
        std::thread::Builder::new()
            .name("listening".into())
            .spawn({
                let (send, watched, spoken) = (send.clone(), watched.clone(), spoken.clone());
                move || {
                    let result = speech().and_then(|speech| Ears::new(speech, jobs, watched, spoken).listen(&heard));
                    if let Err(error) = result {
                        log::error!("listening for speech failed: {error:#}");
                        send(Event::Failed(format!("{error:#}")));
                    }
                }
            })
            .expect("the system allows one more thread");
        std::thread::Builder::new()
            .name("live text".into())
            .spawn({
                let names = names.clone();
                move || {
                    let result = recognizer().and_then(|recognizer| {
                        send(Event::Ready);
                        scribe::write_down(recognizer, language, &names, &inbox, &is_over, &*send)
                    });
                    if let Err(error) = result {
                        log::error!("live text failed: {error:#}");
                        send(Event::Failed(format!("{error:#}")));
                    }
                }
            })
            .expect("the system allows one more thread");
        Self { sound: Input(sound), events, watched, spoken, names, wanted }
    }

    /// Where the recorder sends what it hears.
    pub fn input(&self) -> Input {
        self.sound.clone()
    }

    pub fn event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// For telling the model later what may be said, once that is known.
    pub fn names(&self) -> Names {
        self.names.clone()
    }

    /// Waits for the last words after the recorder has stopped, but not forever.
    pub fn finish(self, text: &mut Text, patience: Duration) {
        let Self { sound, events, .. } = self;
        // With nobody left to send any, the ears finish what they have heard and leave.
        drop(sound);
        let end = Instant::now() + patience;
        loop {
            match events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(event) => text.apply(event),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => return log::warn!("the live text was not finished in {patience:?}"),
            }
        }
    }

    /// How much speech has been found so far, written down or not. It is known as soon as it is heard, however
    /// long the text takes, so whoever asks twice knows whether anybody is talking: a dictation in which nobody
    /// does ends by itself.
    pub fn spoken(&self) -> Duration {
        Duration::from_secs_f64(self.spoken.load(Ordering::Relaxed) as f64 * ear::SECONDS)
    }

    /// Drafts of unfinished phrases cost power, and nobody needs them while the text is not on the screen.
    pub fn set_watched(&self, watched: bool) {
        self.watched.store(watched, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
