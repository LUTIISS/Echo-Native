//! Answers questions about a conversation, one at a time, on a thread of its own.
//!
//! The model is told about the call in pieces: every question brings what has been said since the last one. So the
//! model never reads anything twice, and a question at the end of a long call is answered as fast as the first.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use anyhow::Result;
use echo_core::transcribe::{Cancel, Cancelled};

use crate::chat::{self, Chat, Connection, Effort, Problem};
use crate::prompts::CONDENSE;

/// The number says which question it is about. No two questions share one, not even when they were asked of different
/// assistants.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// There is no connection. Said right at the beginning, before anybody asks something.
    Closed(Problem),
    /// A long recording is read in parts first: this one, of so many.
    Reading(u64, usize, usize),
    /// The next piece of an answer.
    Text(u64, String),
    Done(u64),
    Failed(u64, Problem),
}

/// What the assistant is there for.
pub struct Role {
    pub connection: Connection,
    pub instructions: &'static str,
    /// Puts together what is known before the first question: documents, or the transcript of a finished recording.
    /// Runs on the thread of the assistant, so it may take its time.
    pub background: Box<dyn FnOnce() -> String + Send>,
    pub effort: Effort,
}

pub struct Assistant {
    questions: Sender<Question>,
    events: Receiver<Event>,
    current: Cancel,
}

struct Question {
    id: u64,
    news: String,
    task: String,
    cancel: Cancel,
}

impl Assistant {
    /// Opens the conversation at once, so that the first answer does not have to wait for it. `wake` is called
    /// whenever there is an event.
    pub fn new(role: Role, wake: impl Fn() + Send + 'static) -> Self {
        Self::start(role, false, wake)
    }

    /// Like [`Assistant::new`], for a conversation in which the questions build on each other, as in a chat. What
    /// was asked and answered then belongs to what the model has to be told when the conversation begins anew:
    /// after its memory was full, or after the program of a subscription has ended. During a call the transcript
    /// is all that has to be told again, and there the answers are left out.
    pub fn conversing(role: Role, wake: impl Fn() + Send + 'static) -> Self {
        Self::start(role, true, wake)
    }

    fn start(role: Role, remembers: bool, wake: impl Fn() + Send + 'static) -> Self {
        let (questions, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        std::thread::spawn(move || {
            let send = |event| {
                let _ = outbox.send(event);
                wake();
            };
            let Role { connection, instructions, background, effort } = role;
            let (background, told) = (background(), String::new());
            let talk = Talk { connection, instructions, effort, background, chat: None, told, remembers };
            talk.run(&inbox, &send);
        });
        Self { questions, events, current: Cancel::default() }
    }

    /// Asks something and returns the number of the question. `news` is what has happened since the last one. An
    /// answer that is still under way is stopped: only the newest question matters.
    pub fn ask(&mut self, news: String, task: String) -> u64 {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        self.stop();
        let id = ASKED.fetch_add(1, Ordering::Relaxed);
        let _ = self.questions.send(Question { id, news, task, cancel: self.current.clone() });
        id
    }

    pub fn stop(&mut self) {
        self.current.cancel();
        self.current = Cancel::default();
    }

    pub fn event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

impl Drop for Assistant {
    fn drop(&mut self) {
        self.current.cancel();
    }
}

struct Talk {
    connection: Connection,
    instructions: &'static str,
    effort: Effort,
    background: String,
    chat: Option<Open>,
    /// Everything the questions have brought. If the conversation breaks off, a new one gets it all again.
    told: String,
    /// Whether the questions and their answers are a part of that, see [`Assistant::conversing`].
    remembers: bool,
}

struct Open {
    chat: Box<dyn Chat>,
    /// How much of `told` the model has heard. `None` if it does not even know the background yet.
    heard: Option<usize>,
    /// Bytes in the conversation so far.
    length: usize,
}

impl Talk {
    fn run(mut self, inbox: &Receiver<Question>, send: &dyn Fn(Event)) {
        match self.open() {
            Ok(open) => self.chat = Some(open),
            Err(error) => {
                // The first question will try again.
                log::warn!("no conversation with {:?}: {error:#}", self.connection.service);
                send(Event::Closed(Problem::of(&error)));
            }
        }
        for question in inbox {
            let id = question.id;
            self.told.push_str(&question.news);
            match self.answer(&question, send) {
                Ok(()) => send(Event::Done(id)),
                Err(error) if error.is::<Cancelled>() => {}
                Err(error) => {
                    self.chat = None;
                    if question.cancel.is_cancelled() {
                        // Nobody waits for this answer any more: it was the stopping that failed.
                        log::warn!("{:?} did not stop: {error:#}", self.connection.service);
                        continue;
                    }
                    log::error!("{:?} did not answer: {error:#}", self.connection.service);
                    send(Event::Failed(id, Problem::of(&error)));
                }
            }
        }
    }

    fn open(&self) -> Result<Open> {
        let chat = chat::open(&self.connection, self.instructions, self.effort)?;
        Ok(Open { chat, heard: None, length: 0 })
    }

    fn answer(&mut self, question: &Question, send: &dyn Fn(Event)) -> Result<()> {
        if question.cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        self.condense(question, send)?;
        let room = self.connection.room();
        let started = Instant::now();
        let mut first = None;
        for attempt in 0.. {
            if question.cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            let mut open = match self.chat.take() {
                Some(open) if open.length + self.told.len() - open.heard.unwrap_or(0) < room => open,
                // None yet, or it has become too long to remember.
                _ => self.open()?,
            };
            let news = match open.heard {
                Some(heard) => self.told[heard..].to_owned(),
                None => {
                    // Not up to the brim, or the next question would have to begin anew again.
                    let left = (room * 2 / 3).saturating_sub(self.background.len());
                    format!("{}\n\n{}", self.background, end_of(&self.told, left))
                }
            };
            let message = format!("{}\n\n{}", news.trim(), question.task);
            open.length += message.len();
            open.heard = Some(self.told.len());
            let mut said = String::new();
            let result = open.chat.ask(&message, &question.cancel, &mut |text| {
                first.get_or_insert_with(|| started.elapsed());
                open.length += text.len();
                said.push_str(text);
                send(Event::Text(question.id, text.to_owned()));
            });
            // An answer that was stopped after its first words is on the screen, so it was said as well.
            let was_said = match &result {
                Ok(()) => true,
                Err(error) => error.is::<Cancelled>() && !said.trim().is_empty(),
            };
            if self.remembers && was_said {
                // The conversation that is open has heard this already. One that begins anew is told it.
                self.told.push_str(&exchange(&question.task, &said));
                open.heard = Some(self.told.len());
            }
            match result {
                // The program was closed while nobody looked, for example when the computer slept.
                Err(error) if Problem::of(&error) == Problem::Ended && first.is_none() && attempt == 0 => {}
                Err(error) => {
                    self.chat = error.is::<Cancelled>().then_some(open);
                    return Err(error);
                }
                Ok(()) => {
                    log::info!("answered after {first:?}, finished after {:?}", started.elapsed());
                    self.chat = Some(open);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// A background that is too long for the model is replaced by the model's own notes about it.
    fn condense(&mut self, question: &Question, send: &dyn Fn(Event)) -> Result<()> {
        let room = self.connection.room();
        if self.background.len() <= room {
            return Ok(());
        }
        let parts = split(&self.background, room * 2 / 3);
        let mut notes = String::new();
        for (index, part) in parts.iter().enumerate() {
            send(Event::Reading(question.id, index + 1, parts.len()));
            let mut reader = chat::open(&self.connection, CONDENSE, self.effort)?;
            reader.ask(part, &question.cancel, &mut |text| notes.push_str(text))?;
            notes.push('\n');
        }
        // Notes of notes would lose too much, so a recording of many hours keeps the notes about its end.
        self.background = end_of(&notes, room * 2 / 3).to_owned();
        Ok(())
    }
}

/// A question and its answer, as a conversation that begins anew is told them.
fn exchange(question: &str, answer: &str) -> String {
    format!("\nI asked: {}\nYou answered: {}\n", question.trim(), answer.trim())
}

/// The last `limit` bytes, from the beginning of a line.
fn end_of(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let start = text.ceil_char_boundary(text.len() - limit);
    text[start..].find('\n').map_or("", |line| &text[start + line + 1..])
}

/// Cuts a text into parts of at most `size` bytes, between lines where that is possible.
fn split(text: &str, size: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.len() > size {
        let limit = rest.floor_char_boundary(size);
        let cut = rest[..limit].rfind('\n').map_or(limit, |line| line + 1);
        // A single letter may be longer than a very small part, and every part has to take something along.
        let cut = if cut == 0 { rest.ceil_char_boundary(1) } else { cut };
        let (part, after) = rest.split_at(cut);
        parts.push(part);
        rest = after;
    }
    parts.push(rest);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_between_lines() {
        let text = "первая\nвторая\nтретья\n";
        assert_eq!(split(text, 30), ["первая\nвторая\n", "третья\n"]);
        assert_eq!(split("одно длинное слово", 9).concat(), "одно длинное слово", "nothing is lost");
        assert_eq!(end_of(text, 14), "третья\n");
        assert_eq!(end_of(text, 1000), text);
    }

    /// A model reads a long recording in parts. Every part has to fit, and together they are the recording.
    #[test]
    fn parts_of_any_size_lose_nothing_and_cut_no_letter_in_half() {
        let text =
            "[00:01] Others: Добрый день 🙂\n[00:05] Me: Здравствуйте\n\nодна длинная строка без конца ".repeat(3);
        for size in 1..=text.len() + 1 {
            let parts = split(&text, size);
            assert_eq!(parts.concat(), text, "parts of {size} bytes");
            // Only a single letter may be longer than a part: the longest ones take four bytes.
            assert!(parts.iter().all(|part| !part.is_empty() && part.len() <= size.max(4)), "parts of {size} bytes");
        }
        assert_eq!(split("", 10), [""]);
        // Where a line fits, it stays whole.
        assert!(split(&text, 80).iter().all(|part| part.ends_with('\n') || part.contains("без конца")));
    }

    #[test]
    fn the_end_of_a_text_begins_with_a_whole_line() {
        let text = "первая\nвторая 🙂\nтретья\n";
        for limit in 0..=text.len() + 1 {
            let end = end_of(text, limit);
            assert!(text.ends_with(end) && (end.len() <= limit || limit >= text.len()), "{limit}: {end:?}");
            let before = &text[..text.len() - end.len()];
            assert!(end.is_empty() || before.is_empty() || before.ends_with('\n'), "{limit}: {end:?}");
        }
        // A line that does not fit is left out, not cut.
        assert_eq!(end_of("одна строка без конца", 5), "");
        assert_eq!(end_of("", 5), "");
    }
}
