//! Writes down what the ears have heard, the most important first.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::ear::{Job, Kind, RATE};
use super::{Event, Names, Recognizer};
use crate::model::{Segment, Speaker, new_id};
use crate::transcribe::{is_bleed, is_hallucination};

/// Phrases that pile up are read together, as many as fit into one look of the model. It takes the same time for a
/// single word as for half a minute, so a slow computer falls behind but does not get lost.
const LOOK: usize = 28 * RATE as usize;
/// A draft that takes longer comes too late to be of use.
const SLOW: Duration = Duration::from_millis(1200);
/// The computer may only have been busy with something else for a while.
const TRY_AGAIN: Duration = Duration::from_secs(30);

pub(crate) fn write_down(
    recognizer: Box<dyn Recognizer>,
    language: Option<String>,
    names: &Names,
    inbox: &Receiver<Job>,
    is_over: &AtomicBool,
    send: &dyn Fn(Event),
) -> Result<()> {
    let mut scribe = Scribe {
        recognizer,
        language: Language { fixed: language, ..Language::default() },
        finished: VecDeque::new(),
        unfinished: [None, None],
        known: [None, None],
        has_draft: [false; 2],
        recent: VecDeque::new(),
        slow_since: None,
        behind: 0,
        send,
    };
    loop {
        if !scribe.has_work() {
            // Ends together with the ears.
            let Ok(job) = inbox.recv() else { return Ok(()) };
            scribe.sort_in(job);
        }
        while let Ok(job) = inbox.try_recv() {
            scribe.sort_in(job);
        }
        if is_over.load(Ordering::Relaxed) {
            // Nobody waits for the rest any more, and the exact transcript needs the computer.
            return Ok(());
        }
        if let Some(names) = names.take() {
            scribe.recognizer.expect(&names)?;
        }
        scribe.report_delay();
        scribe.work()?;
        scribe.report_delay();
    }
}

struct Scribe<'a> {
    recognizer: Box<dyn Recognizer>,
    language: Language,
    /// Phrases that have ended, in the order in which they will be written down.
    finished: VecDeque<Job>,
    /// The newest state of what each speaker is saying now.
    unfinished: [Option<Job>; 2],
    /// The text of the last guess, in case it turns out to be the whole phrase.
    known: [Option<(u64, usize, String)>; 2],
    /// Whether the interface shows an unfinished phrase.
    has_draft: [bool; 2],
    /// The phrases of the last moments, to find those that both tracks have heard.
    recent: VecDeque<Segment>,
    /// Since when drafts have been too slow. For a while they are left out then.
    slow_since: Option<Instant>,
    behind: u32,
    send: &'a dyn Fn(Event),
}

impl Scribe<'_> {
    fn has_work(&self) -> bool {
        !self.finished.is_empty() || self.unfinished.iter().any(Option::is_some)
    }

    fn sort_in(&mut self, job: Job) {
        let unfinished = &mut self.unfinished[job.speaker as usize];
        match job.kind {
            Kind::Draft | Kind::Guess => *unfinished = Some(job),
            Kind::Echo => {
                *unfinished = None;
                self.draft(job.speaker, String::new());
            }
            Kind::Finished => {
                *unfinished = None;
                self.finished.push_back(job);
                // When both have been heard at once, the others go first: "me" may be only their echo.
                let order = |job: &Job| job.end - if job.speaker == Speaker::Others { 1.0 } else { 0.0 };
                self.finished.make_contiguous().sort_by(|a, b| order(a).total_cmp(&order(b)));
            }
        }
    }

    fn work(&mut self) -> Result<()> {
        if let Some(job) = self.finished.pop_front() {
            return self.write_phrase(job);
        }
        // The one that has waited longest.
        let next = self.unfinished.iter_mut().filter(|job| job.is_some()).min_by(|a, b| {
            let end = |job: &Option<Job>| job.as_ref().map_or(0.0, |job| job.end);
            end(a).total_cmp(&end(b))
        });
        let Some(job) = next.and_then(Option::take) else { return Ok(()) };
        if job.kind == Kind::Draft && self.slow_since.is_some_and(|since| since.elapsed() < TRY_AGAIN) {
            return Ok(());
        }
        let text = self.recognize(&job)?;
        self.draft(job.speaker, text.clone());
        if job.kind == Kind::Guess {
            self.known[job.speaker as usize] = Some((job.phrase, job.spoken, text));
        }
        Ok(())
    }

    fn draft(&mut self, speaker: Speaker, text: String) {
        let has_draft = &mut self.has_draft[speaker as usize];
        if !text.is_empty() || *has_draft {
            *has_draft = !text.is_empty();
            (self.send)(Event::Draft(speaker, text));
        }
    }

    fn write_phrase(&mut self, mut job: Job) -> Result<()> {
        let known = self.known[job.speaker as usize].take();
        let text = match known {
            Some((phrase, spoken, text)) if (phrase, spoken) == (job.phrase, job.spoken) => text,
            _ => {
                self.join_waiting(&mut job);
                self.recognize(&job)?
            }
        };
        if text.is_empty() {
            self.draft(job.speaker, text);
            return Ok(());
        }
        let segment =
            Segment { id: new_id(), start_time: job.start, end_time: job.end, text, speaker: Some(job.speaker) };
        self.recent.retain(|old| old.end_time > segment.start_time - 20.0);
        if job.speaker == Speaker::Me {
            let others: Vec<Segment> =
                self.recent.iter().filter(|s| s.speaker == Some(Speaker::Others)).cloned().collect();
            if is_bleed(&segment, &others) {
                self.draft(job.speaker, String::new());
                return Ok(());
            }
        } else {
            let heard = std::slice::from_ref(&segment);
            let is_echo = |old: &Segment| old.speaker == Some(Speaker::Me) && is_bleed(old, heard);
            for echo in self.recent.iter().filter(|old| is_echo(old)) {
                (self.send)(Event::Gone(echo.id.clone()));
            }
            self.recent.retain(|old| !is_echo(old));
        }
        self.recent.push_back(segment.clone());
        self.has_draft[job.speaker as usize] = false;
        (self.send)(Event::Phrase(segment));
        Ok(())
    }

    /// Adds the next phrases of the same speaker, up to the first one of the other.
    fn join_waiting(&mut self, job: &mut Job) {
        const PAUSE: usize = RATE as usize / 3;
        while let Some(next) = self.finished.front()
            && next.speaker == job.speaker
            && job.samples.len() + PAUSE + next.samples.len() < LOOK
        {
            job.samples.extend(std::iter::repeat_n(0.0, PAUSE));
            job.samples.extend_from_slice(&next.samples);
            job.end = next.end;
            self.finished.pop_front();
        }
    }

    fn recognize(&mut self, job: &Job) -> Result<String> {
        let started = Instant::now();
        let quick = job.kind == Kind::Draft;
        let language = self.language.expected(quick);
        let (language, text) = self.recognizer.recognize(&job.samples, language.as_deref(), quick)?;
        if quick {
            self.slow_since = (started.elapsed() > SLOW).then(Instant::now);
        } else {
            self.language.heard(language, job.samples.len());
        }
        Ok(if is_hallucination(&text) { String::new() } else { text })
    }

    fn report_delay(&mut self) {
        let waiting: f64 = self.finished.iter().map(|job| job.end - job.start).sum();
        // A phrase or two are always on their way.
        let behind = if waiting > 12.0 { waiting as u32 } else { 0 };
        if behind != self.behind {
            self.behind = behind;
            (self.send)(Event::Behind(behind));
        }
    }
}

/// Finding out the language takes as long as the text itself, so it is not done for every phrase.
#[derive(Default)]
struct Language {
    /// Chosen by the user.
    fixed: Option<String>,
    last: Option<String>,
    /// How many phrases in a row were in that language.
    times: u32,
    checked: Option<Instant>,
}

impl Language {
    /// Which language to expect. `None` asks the model to find out.
    fn expected(&self, quick: bool) -> Option<String> {
        /// Somebody may switch to English in the middle of a call.
        const LOOK_AGAIN: Duration = Duration::from_secs(60);
        if self.fixed.is_some() {
            return self.fixed.clone();
        }
        let is_sure = self.times >= 2 && self.checked.is_some_and(|checked| checked.elapsed() < LOOK_AGAIN);
        self.last.clone().filter(|_| quick || is_sure)
    }

    fn heard(&mut self, language: String, samples: usize) {
        if self.fixed.is_some() || self.expected(false).is_some() {
            return;
        }
        self.checked = Some(Instant::now());
        if self.last.as_ref() == Some(&language) {
            self.times += 1;
        } else if self.last.is_none() || samples > 2 * RATE as usize {
            // One short word is not enough to change one's mind.
            (self.last, self.times) = (Some(language), 1);
        }
    }
}
