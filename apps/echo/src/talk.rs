//! What happens around a call while it is being recorded: its text, and the hints.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, prompts};
use echo_capture::{Heard, Listener, Side};
use echo_core::documents::Project;
use echo_core::live::{self, Live, Sound};
use echo_core::model::{Folder, Metadata};
use echo_core::text::{self, SpeakerNames};
use echo_core::{Entry, Library, Note, Segment, Speaker};

/// What the models call the two sides. They are told so in `echo_ai::prompts`.
const NAMES: Option<SpeakerNames> = Some(SpeakerNames { me: "Me", others: "Others" });

#[derive(Default)]
pub struct Talk {
    live: Option<Live>,
    pub text: live::Text,
    assistant: Option<Assistant>,
    /// What the assistant is connected to.
    connection: Option<Connection>,
    /// Why there are no hints.
    pub problem: Option<Problem>,
    /// Oldest first.
    pub hints: Vec<Hint>,
    /// The others have asked this while the user's own question was being answered. It is next.
    waiting: Option<String>,
    /// How many words were said since the model was asked last, by those it listens to.
    unweighed: usize,
    /// When one of them was heard last.
    heard: Duration,
    /// When the model may look at the call by itself again.
    rests_until: Duration,
    /// What the assistant has not heard yet.
    untold: Vec<Segment>,
    opening: Option<Receiver<Arc<Project>>>,
    project: Option<Arc<Project>>,
    earlier: Vec<Earlier>,
    /// The assistant knows the documents from the beginning, as far as they fit into `room`.
    knows_project: Arc<AtomicBool>,
    /// The notes of how many earlier calls the assistant was given. Empty until it has been given them.
    told: Arc<OnceLock<usize>>,
    room: usize,
    /// Passages that the assistant has been shown since then.
    shown: HashSet<String>,
    /// Typed by the user, not sent yet.
    pub question: String,
}

pub struct Hint {
    id: u64,
    pub kind: Kind,
    /// Markdown.
    pub answer: String,
    /// Seconds into the call.
    pub at: f64,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// The others have asked this.
    Heard(String),
    /// Nobody has asked for anything. The model follows the call, and it has something to say about these words.
    Noticed(String),
    /// The user pressed the button.
    Now,
    /// The user typed this.
    Aside(String),
}

impl Kind {
    /// Nobody has wished for it, so the model may decide that there is nothing to say.
    fn came_by_itself(&self) -> bool {
        matches!(self, Self::Heard(_) | Self::Noticed(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Writing,
    Done,
    Failed(Problem),
}

impl Hint {
    /// The model may decide that there is nothing to help with. Until it is clear, nothing is shown.
    pub fn is_visible(&self) -> bool {
        !self.kind.came_by_itself() || matches!(self.state, State::Failed(_)) || !prompts::is_nothing(&self.answer)
    }

    fn has_text(&self) -> bool {
        !self.answer.trim().is_empty()
    }

    #[doc(hidden)]
    pub fn for_test(kind: Kind, at: f64, answer: &str, state: State) -> Self {
        Self { id: u64::MAX, kind, answer: answer.into(), at, state }
    }
}

/// What the assistant needs to know about earlier calls of the same project, or of the same folder without one.
#[derive(Clone, Debug, PartialEq)]
pub struct Earlier {
    pub name: String,
    pub summary: String,
}

/// How much a model is told before the first word of a call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// The documents of the project that could be read. The model has them whole, or their beginnings and, with
    /// every question, the passages that matter. A folder that is no project has none.
    pub documents: usize,
    /// The earlier calls whose notes it was given: those that fit into its room, not all that are in the memory.
    pub calls: usize,
}

/// How a call begins.
pub struct Setup {
    pub options: live::Options,
    pub connection: Option<Connection>,
    pub library: Library,
    pub project: Option<Folder>,
    pub earlier: Vec<Earlier>,
}

impl Talk {
    /// Returns at once. Models are loaded and documents are read in the background, while the recording already runs.
    pub fn start(
        tools: &echo_core::tools::Tools,
        setup: Setup,
        wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> Self {
        let live = match Live::start(tools, setup.options, wake.clone()) {
            Ok(live) => live,
            Err(error) => {
                log::error!("no live text: {error:#}");
                let text = live::Text { problem: Some(format!("{error:#}")), ..live::Text::default() };
                return Self { text, ..Self::default() };
            }
        };
        // The project is opened once, for three: the recognizer wants its names, the assistant its documents, and
        // the window asks it for passages.
        let (for_window, opening) = mpsc::channel();
        let (for_assistant, opened) = mpsc::channel::<Arc<Project>>();
        let names = live.names();
        let has_project = setup.project.is_some();
        if let Some(folder) = setup.project {
            let library = setup.library;
            let wake = wake.clone();
            std::thread::spawn(move || match Project::open(&library, &folder, |_, _| {}) {
                Ok(project) => {
                    let project = Arc::new(project);
                    names.expect(project.names());
                    let _ = for_assistant.send(project.clone());
                    let _ = for_window.send(project);
                    wake();
                }
                Err(error) => log::error!("cannot open the project: {error:#}"),
            });
        }
        let opening = has_project.then_some(opening);
        let mut talk = Self { live: Some(live), opening, earlier: setup.earlier, ..Self::default() };
        talk.open(setup.connection, Some(opened), wake);
        talk
    }

    /// Connects another model in the middle of a call, or none at all. The new one is told everything that was said
    /// before.
    pub fn connect(&mut self, connection: Option<Connection>, wake: impl Fn() + Send + 'static) {
        self.open(connection, None, wake);
    }

    fn open(
        &mut self,
        connection: Option<Connection>,
        opened: Option<Receiver<Arc<Project>>>,
        wake: impl Fn() + Send + 'static,
    ) {
        /// Hundreds of documents that were never read take longer. Then their passages come with the questions.
        const PATIENCE: Duration = Duration::from_secs(5);
        self.stop();
        self.connection = connection.clone();
        // From now on not a word goes to the old one.
        (self.assistant, self.problem, self.waiting) = (None, None, None);
        let Some(connection) = connection else { return };
        let room = background_room(&connection);
        let (knows_project, told) = (Arc::new(AtomicBool::new(false)), Arc::new(OnceLock::new()));
        (self.room, self.knows_project, self.told) = (room, knows_project.clone(), told.clone());
        self.untold = self.text.phrases.clone();
        self.shown.clear();
        let (project, earlier) = (self.project.clone(), self.earlier.clone());
        let background = move || {
            let project = project.or_else(|| opened?.recv_timeout(PATIENCE).ok());
            knows_project.store(project.is_some(), Ordering::Relaxed);
            let known = known(project.as_deref(), &earlier, room);
            let _ = told.set(known.calls);
            log::info!("the assistant knows {} documents and {} earlier calls", known.documents, known.calls);
            background(project.as_deref(), &earlier, room)
        };
        let role =
            Role { connection, instructions: prompts::LIVE, background: Box::new(background), effort: Effort::Low };
        self.assistant = Some(Assistant::new(role, wake));
    }

    /// Passes the sound of the recorder on to the recognizer.
    pub fn listener(&self) -> Option<Listener> {
        let input = self.live.as_ref()?.input();
        Some(Arc::new(move |heard: Heard| {
            let speaker = match heard.side {
                Side::Microphone => Speaker::Me,
                Side::Call => Speaker::Others,
            };
            // Without a recognizer the recording goes on alone.
            let _ =
                input.send(Sound { speaker, samples: heard.samples.to_vec(), rate: heard.rate, start: heard.start });
        }))
    }

    /// Whether hints can come. A connection may also break in the middle of a call.
    pub fn is_connected(&self) -> bool {
        self.assistant.is_some() && self.problem.is_none()
    }

    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    /// How much the assistant of this call knows besides the call itself, for a screen that wants to say so. `None`
    /// without an assistant, and until it has been told: a project with many documents takes a moment to open.
    pub fn known(&self) -> Option<Known> {
        self.assistant.as_ref()?;
        let calls = *self.told.get()?;
        // Documents that were opened too late for the beginning still reach the assistant, with its questions.
        Some(Known { documents: known(self.project.as_deref(), &[], self.room).documents, calls })
    }

    /// Takes in what has happened since the last frame.
    pub fn update(&mut self, now: Duration, auto_hints: bool, is_watched: bool) {
        if let Some(live) = &self.live {
            live.set_watched(is_watched);
        }
        if let Some(project) = self.opening.as_ref().and_then(|opening| opening.try_recv().ok()) {
            (self.project, self.opening) = (Some(project), None);
        }
        while let Some(event) = self.live.as_ref().and_then(Live::event) {
            self.hear(event, now, auto_hints);
        }
        while let Some(event) = self.assistant.as_ref().and_then(Assistant::event) {
            self.receive(event);
        }
        if !self.is_writing()
            && let Some(question) = self.waiting.take()
        {
            self.ask(Kind::Heard(question), now);
        }
        if auto_hints {
            self.look(now);
        }
    }

    /// Follows the call without being asked. When those it listens to have said something and pause, the model looks
    /// whether there is anything worth saying. Often there is not, and then nothing appears.
    fn look(&mut self, now: Duration) {
        /// "Да, конечно, слышу вас" is no reason to look.
        const WORDS: usize = 8;
        /// They may only be taking a breath.
        const PAUSE: Duration = Duration::from_millis(1500);
        let is_quiet = now.saturating_sub(self.heard) >= PAUSE;
        if self.unweighed < WORDS || !is_quiet || now < self.rests_until || self.is_writing() || !self.is_connected() {
            return;
        }
        let is_listened_to = |phrase: &&Segment| self.listens_to(phrase.speaker, now);
        let Some(words) = self.text.phrases.iter().rev().find(is_listened_to).map(|phrase| last_words(&phrase.text))
        else {
            return;
        };
        self.ask(Kind::Noticed(words), now);
    }

    /// Whose words may call for a hint: those of the others. As long as nobody has been heard on their side, everybody
    /// talks into one microphone, at a table or alone while trying Echo out, and then the microphone is what counts.
    fn listens_to(&self, speaker: Option<Speaker>, now: Duration) -> bool {
        speaker == Some(Speaker::Others) || (speaker == Some(Speaker::Me) && self.has_one_microphone(now))
    }

    fn has_one_microphone(&self, now: Duration) -> bool {
        /// In a call the first words may well be one's own.
        const PATIENCE: Duration = Duration::from_secs(15);
        now >= PATIENCE && !self.text.phrases.iter().any(|phrase| phrase.speaker == Some(Speaker::Others))
    }

    /// The model is looking whether there is something to say, and has not said anything yet.
    pub fn is_looking(&self) -> bool {
        self.hints.last().is_some_and(|hint| hint.state == State::Writing && !hint.is_visible())
    }

    fn is_writing(&self) -> bool {
        self.hints.last().is_some_and(|hint| hint.state == State::Writing)
    }

    /// Something has been written down.
    pub fn hear(&mut self, event: live::Event, now: Duration, auto_hints: bool) {
        let mut asked = None;
        match &event {
            live::Event::Phrase(phrase) => {
                self.untold.push(phrase.clone());
                if self.listens_to(phrase.speaker, now) {
                    self.unweighed += phrase.text.split_whitespace().count();
                    self.heard = now;
                    asked = question(&phrase.text).filter(|_| auto_hints);
                }
            }
            live::Event::Gone(id) => self.untold.retain(|phrase| phrase.id != *id),
            _ => {}
        }
        self.text.apply(event);
        let Some(question) = asked else { return };
        // Two questions in a row belong together, and the first has no answer yet.
        let together = |first: Option<&String>| match first {
            Some(first) => format!("{first} {question}"),
            None => question.clone(),
        };
        match self.hints.last() {
            Some(Hint { kind: Kind::Heard(first), state: State::Writing, .. }) => {
                self.ask(Kind::Heard(together(Some(first))), now);
            }
            // Nobody has wished for that one, and nobody has seen a word of it.
            Some(hint @ Hint { kind: Kind::Noticed(_), state: State::Writing, .. }) if !hint.is_visible() => {
                self.ask(Kind::Heard(question), now);
            }
            // What the user has asked for comes first.
            Some(Hint { state: State::Writing, .. }) => self.waiting = Some(together(self.waiting.as_ref())),
            _ => self.ask(Kind::Heard(question), now),
        }
    }

    pub fn ask(&mut self, kind: Kind, now: Duration) {
        /// Between an answer and the next look. A look is a question to the model like any other, and it costs the
        /// same.
        const REST: Duration = Duration::from_secs(15);
        if self.assistant.is_none() {
            return;
        }
        (self.unweighed, self.rests_until) = (0, now + REST);
        self.untold.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
        let mut news = text::timestamped(&self.untold, NAMES) + "\n";
        let mut task = match &kind {
            Kind::Heard(question) => prompts::heard_question(question),
            Kind::Noticed(_) => prompts::LOOK.to_owned(),
            Kind::Now => prompts::HINT.to_owned(),
            Kind::Aside(question) => prompts::aside(question),
        };
        if kind.came_by_itself() && self.has_one_microphone(now) {
            task = format!("{}\n\n{task}", prompts::ONE_MICROPHONE);
        }
        let knows_all = |project: &&Arc<Project>| self.knows_project.load(Ordering::Relaxed) && project.fits(self.room);
        if let Some(project) = self.project.as_ref().filter(|project| !knows_all(project)) {
            // The documents are too long to be known by heart, so what may matter now comes along.
            let recent = self.text.phrases.iter().rev().take(4).map(|phrase| phrase.text.as_str());
            let topic: String = recent.chain([task.as_str()]).collect::<Vec<_>>().join(" ");
            let fresh: Vec<String> = project
                .passages(&topic, 8000)
                .into_iter()
                .filter(|passage| self.shown.insert(passage.clone()))
                .collect();
            if !fresh.is_empty() {
                news += &format!("\n(From the documents of the project:\n{})\n", fresh.join("\n"));
            }
        }
        self.untold.clear();
        self.stop();
        // Asked once more, so the card that says why it did not work has done its duty.
        let is_asked_again =
            |hint: &Hint| hint.kind == kind || matches!((&hint.kind, &kind), (Kind::Noticed(_), Kind::Noticed(_)));
        self.hints.retain(|hint| !is_asked_again(hint) || !matches!(hint.state, State::Failed(_)) || hint.has_text());
        let Some(assistant) = &mut self.assistant else { return };
        let id = assistant.ask(news, task);
        self.problem = None;
        self.hints.push(Hint { id, kind, answer: String::new(), at: now.as_secs_f64(), state: State::Writing });
    }

    /// Stops the answer that is being written. One that was cut off before its first word is of no use.
    pub fn stop(&mut self) {
        if let Some(assistant) = &mut self.assistant {
            assistant.stop();
        }
        if let Some(hint) = self.hints.last_mut().filter(|hint| hint.state == State::Writing) {
            hint.state = State::Done;
            if !hint.has_text() {
                self.hints.pop();
            }
        }
    }

    fn receive(&mut self, event: Event) {
        let (Event::Reading(id, ..) | Event::Text(id, _) | Event::Done(id) | Event::Failed(id, _)) = &event else {
            if let Event::Closed(problem) = event {
                self.problem = Some(problem);
            }
            return;
        };
        let Some(index) = self.hints.iter().position(|hint| hint.id == *id) else { return };
        let hint = &mut self.hints[index];
        match event {
            Event::Text(_, text) if hint.state == State::Writing => hint.answer += &text,
            Event::Done(_) => {
                hint.state = if hint.has_text() { State::Done } else { State::Failed(Problem::Empty) };
                if hint.kind.came_by_itself() && prompts::is_nothing(&hint.answer) {
                    self.hints.remove(index);
                }
            }
            Event::Failed(_, problem) => {
                if matches!(problem, Problem::SignedOut | Problem::NotInstalled | Problem::NoKey) {
                    self.problem = Some(problem.clone());
                }
                if matches!(hint.kind, Kind::Noticed(_)) {
                    // A subscription that is used up stays so for a while. One card says it, not one every moment.
                    self.rests_until += Duration::from_secs(60);
                }
                hint.state = State::Failed(problem);
            }
            _ => {}
        }
    }

    /// Waits for the last words, and hands over what is worth keeping. Takes a moment.
    pub fn finish(mut self, patience: Duration) -> (Vec<Segment>, Vec<Note>) {
        if let Some(live) = self.live.take() {
            live.finish(&mut self.text, patience);
        }
        let title = |kind: Kind| match kind {
            Kind::Heard(words) | Kind::Noticed(words) | Kind::Aside(words) => words,
            Kind::Now => String::new(),
        };
        let is_kept = |hint: &Hint| hint.is_visible() && hint.has_text();
        let hints = self.hints.into_iter().filter(is_kept);
        // Who wrote a hint is known to the window, which adds it: see `ai::Authors`.
        let note =
            |hint: Hint| Note { question: title(hint.kind), answer: hint.answer, at: Some(hint.at), model: None };
        let notes = hints.map(note);
        (self.text.phrases, notes.collect())
    }

    #[doc(hidden)]
    pub fn for_test(text: live::Text, hints: Vec<Hint>, problem: Option<Problem>) -> Self {
        Self { text, hints, problem, ..Self::default() }
    }

    /// What `start` finds out in the background, at once: the project of the call, opened, and the notes of its
    /// earlier calls. A model hears of them when the call is connected to one.
    #[doc(hidden)]
    pub fn knowing_for_test(mut self, project: Option<Arc<Project>>, earlier: Vec<Earlier>) -> Self {
        (self.project, self.earlier) = (project, earlier);
        self
    }
}

/// How much the model may know before the first question. The rest of its memory belongs to the call.
pub fn background_room(connection: &Connection) -> usize {
    (connection.room() / 3).min(200_000)
}

/// What a call in this folder tells its model about earlier calls: the notes of every recording that the project of
/// the folder remembers, the newest first. A folder outside every project remembers its own recordings, and a call
/// that goes into no folder has no earlier calls.
pub fn earlier<'a>(
    meta: &'a Metadata,
    entries: impl IntoIterator<Item = &'a Entry>,
    folder: Option<&str>,
) -> Vec<Earlier> {
    let Some(keeper) = meta.memory_of(folder) else { return Vec::new() };
    let mut remembered: Vec<&Entry> = meta.memory(&keeper.id, entries).collect();
    remembered.sort_by(|one, other| other.created_at.cmp(&one.created_at));
    let notes = |entry: &Entry| {
        let day = entry.created_at.get(..10).unwrap_or_default();
        let summary = entry.summary.as_ref()?.text.clone();
        Some(Earlier { name: format!("{}, {day}", entry.base_name()), summary })
    };
    remembered.into_iter().filter_map(notes).collect()
}

const EARLIER: &str = "\n# Notes from earlier calls of this project, the newest first\n";

/// The notes of an earlier call as they stand in the background.
fn chapter(call: &Earlier) -> String {
    format!("\n## {}\n{}\n", call.name, call.summary)
}

/// The earlier calls whose notes a model with this much room is given, behind `taken` bytes about the project itself.
/// The newest come first, so the oldest are the ones that are left out. Together with the project they may take a
/// quarter more than the room.
fn fitting(taken: usize, earlier: &[Earlier], room: usize) -> &[Earlier] {
    let mut length = taken + EARLIER.len();
    let has_room = |call: &&Earlier| {
        let before = length;
        length += chapter(call).len();
        before + call.summary.len() <= room + room / 4
    };
    &earlier[..earlier.iter().take_while(has_room).count()]
}

pub fn background(project: Option<&Project>, earlier: &[Earlier], room: usize) -> String {
    let mut background = project.map(|project| project.background(room)).unwrap_or_default();
    let earlier = fitting(background.len(), earlier, room);
    // Notes are not announced when there is no room for a single one.
    if !earlier.is_empty() {
        background += EARLIER;
    }
    earlier.iter().for_each(|call| background += &chapter(call));
    background
}

/// How many documents and how many earlier calls [`background`] tells a model with this much room. Whatever shows or
/// writes down such a number asks here, so that it is the number of what the model really gets.
pub fn known(project: Option<&Project>, earlier: &[Earlier], room: usize) -> Known {
    let documents = project.map_or(0, |project| project.readable().count());
    // Without earlier calls nothing has to be measured, and a screen may ask for every picture it draws.
    let taken = || project.map_or(0, |project| project.background(room).len());
    let calls = if earlier.is_empty() { 0 } else { fitting(taken(), earlier, room).len() };
    Known { documents, calls }
}

/// What stands above a hint that nobody has asked for: the end of what was said, short enough to be taken in at a
/// glance.
fn last_words(phrase: &str) -> String {
    const LONGEST: usize = 140;
    let phrase = phrase.trim();
    if phrase.chars().count() <= LONGEST {
        return phrase.to_owned();
    }
    let from = phrase.char_indices().rev().nth(LONGEST - 1).map_or(0, |(at, _)| at);
    let end = &phrase[from..];
    // From the beginning of a sentence where there is one, or else of a word.
    let start = end.find(['.', '!', '?', '…']).filter(|at| *at + 40 < end.len()).or_else(|| end.find(' '));
    let words = start.map_or(end, |at| end[at..].trim_start_matches(|c: char| !c.is_alphanumeric()));
    format!("…{words}")
}

/// The sentences of a phrase that ask something. Short ones, such as "Yes?" or "Really?", need no help.
fn question(phrase: &str) -> Option<String> {
    let mut questions = Vec::new();
    let mut start = 0;
    let mut letters = phrase.char_indices().peekable();
    while let Some((at, letter)) = letters.next() {
        // The dots in "Node.js" and "2.5" do not end a sentence.
        let is_last = letters.peek().is_none_or(|(_, next)| next.is_whitespace());
        if !is_last || !matches!(letter, '.' | '!' | '?' | '…') {
            continue;
        }
        let end = at + letter.len_utf8();
        let sentence = phrase[start..end].trim();
        let asks = sentence.trim_end_matches(['.', '!', '…']).ends_with('?');
        if asks && sentence.split_whitespace().count() >= 3 {
            questions.push(sentence);
        }
        start = end;
    }
    (!questions.is_empty()).then(|| questions.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_questions_call_for_a_hint() {
        assert_eq!(
            question("Отлично. А сколько времени займёт редизайн?").as_deref(),
            Some("А сколько времени займёт редизайн?")
        );
        assert_eq!(question("Да? Правда?"), None);
        assert_eq!(question("Мы посмотрели предложение, всё нравится."), None);
        assert_eq!(
            question("Когда можно начать работу? Нам надо к январю. И сколько это стоит?").as_deref(),
            Some("Когда можно начать работу? И сколько это стоит?")
        );
        for whole in ["А вы пишете на Node.js и React?", "И это всё за 2.5 дня?!", "А вы работаете с Node.js?"]
        {
            assert_eq!(question(whole).as_deref(), Some(whole));
        }
    }

    #[test]
    fn what_stands_above_a_hint_is_short_and_ends_with_what_was_said_last() {
        assert_eq!(last_words(" Это дороговато. "), "Это дороговато.");
        let long = "Мы посмотрели предложение и обсудили его внутри, у нас было три встречи с разными отделами. Но честно \
                    говоря, сто восемьдесят тысяч для прототипа это дороговато, другие предлагали заметно дешевле.";
        assert_eq!(
            last_words(long),
            "…Но честно говоря, сто восемьдесят тысяч для прототипа это дороговато, другие предлагали заметно дешевле."
        );
        // One sentence without an end: from the beginning of a word.
        let endless = "и потом мы ещё раз всё посчитаем ".repeat(12);
        let shown = last_words(&endless);
        assert!(shown.starts_with('…') && shown.chars().count() <= 141, "{shown}");
        assert!(endless.contains(&format!(" {}", shown.trim_start_matches('…'))), "{shown}");
    }

    #[test]
    fn a_hint_that_is_not_needed_never_shows_up() {
        let hint = |answer: &str| Hint::for_test(Kind::Heard("Меня слышно?".into()), 1.0, answer, State::Writing);
        assert!(!hint("").is_visible() && !hint("-").is_visible());
        assert!(hint("Прототип").is_visible() && hint("- Прототип").is_visible());
        assert!(Hint::for_test(Kind::Now, 1.0, "", State::Writing).is_visible(), "a button must react at once");
    }

    fn writing(id: u64, kind: Kind) -> Hint {
        Hint { id, kind, answer: String::new(), at: 12.0, state: State::Writing }
    }

    fn heard(question: &str) -> Kind {
        Kind::Heard(question.into())
    }

    fn phrase(id: &str, start: f64, speaker: Speaker) -> Segment {
        Segment { id: id.into(), start_time: start, end_time: start + 2.0, text: id.into(), speaker: Some(speaker) }
    }

    fn answers(talk: &Talk) -> Vec<(&str, &State)> {
        talk.hints.iter().map(|hint| (hint.answer.as_str(), &hint.state)).collect()
    }

    /// Two questions are being answered in two programs that know nothing of each other.
    #[test]
    fn every_piece_of_an_answer_finds_its_own_question() {
        let mut talk =
            Talk { hints: vec![writing(1, Kind::Now), writing(2, heard("А сроки?"))], ..Talk::default() };
        talk.receive(Event::Text(1, "Назовите ".into()));
        talk.receive(Event::Text(2, "Две недели".into()));
        talk.receive(Event::Text(1, "цену".into()));
        talk.receive(Event::Text(9, "чужое".into()));
        talk.receive(Event::Done(1));
        talk.receive(Event::Text(1, ", опоздало".into()));
        assert_eq!(answers(&talk), [("Назовите цену", &State::Done), ("Две недели", &State::Writing)]);
        assert!(talk.problem.is_none());
    }

    #[test]
    fn silence_after_the_button_is_a_failure_and_silence_about_their_question_is_an_answer() {
        let hints = vec![writing(1, Kind::Now), writing(2, heard("Меня слышно?")), writing(3, heard("Алло, вы тут?"))];
        let mut talk = Talk { hints, ..Talk::default() };
        talk.receive(Event::Done(1));
        // The model has decided that this needs no help, in its own way and by saying nothing at all.
        talk.receive(Event::Text(2, "-".into()));
        talk.receive(Event::Done(2));
        talk.receive(Event::Done(3));
        assert_eq!(answers(&talk), [("", &State::Failed(Problem::Empty))]);
    }

    #[test]
    fn only_a_lost_connection_ends_the_hints() {
        let mut talk = Talk { hints: vec![writing(1, Kind::Now), writing(2, Kind::Now)], ..Talk::default() };
        // The service is there, and has said no to this one question.
        talk.receive(Event::Failed(1, Problem::Said("You have hit your limit".into())));
        assert!(talk.problem.is_none());
        assert_eq!(talk.hints[0].state, State::Failed(Problem::Said("You have hit your limit".into())));
        talk.receive(Event::Failed(2, Problem::SignedOut));
        assert_eq!(talk.problem, Some(Problem::SignedOut));
        assert!(!talk.is_connected());

        let mut talk = Talk::default();
        talk.receive(Event::Closed(Problem::NotInstalled));
        assert_eq!(talk.problem, Some(Problem::NotInstalled), "also before the first question");
    }

    #[test]
    fn a_stopped_answer_is_kept_if_it_has_said_something() {
        let mut started = writing(2, Kind::Now);
        started.answer = "Начните с цены".into();
        let mut talk = Talk { hints: vec![started], ..Talk::default() };
        talk.stop();
        talk.stop();
        assert_eq!(answers(&talk), [("Начните с цены", &State::Done)]);
        talk.receive(Event::Text(2, ", а потом".into()));
        assert_eq!(talk.hints[0].answer, "Начните с цены", "what arrives after the stop is not wanted");

        talk.hints.push(writing(3, heard("А сроки?")));
        talk.stop();
        assert_eq!(talk.hints.len(), 1, "an empty card would only be in the way");
    }

    #[test]
    fn a_call_keeps_its_text_and_the_hints_that_said_something() {
        let done = |kind: Kind, answer: &str, state: State| Hint { answer: answer.into(), state, ..writing(1, kind) };
        let failed = State::Failed(Problem::Ended);
        let hints = vec![
            done(heard("Сколько это стоит?"), "От 300 тысяч", State::Done),
            done(Kind::Now, "Спросите про сроки", State::Done),
            done(Kind::Aside("Что с договором?".into()), "Договор обсуждали в", failed.clone()),
            done(heard("Меня слышно?"), "-", State::Done),
            done(Kind::Now, "", failed),
            writing(1, Kind::Now),
        ];
        let text = live::Text {
            phrases: vec![phrase("Здравствуйте", 1.0, Speaker::Others), phrase("Добрый день", 4.0, Speaker::Me)],
            ..live::Text::default()
        };
        let (phrases, notes) = Talk { hints, text, ..Talk::default() }.finish(Duration::ZERO);
        assert_eq!(phrases.len(), 2);
        let kept: Vec<(&str, &str)> = notes.iter().map(|note| (note.question.as_str(), note.answer.as_str())).collect();
        assert_eq!(
            kept,
            [
                ("Сколько это стоит?", "От 300 тысяч"),
                ("", "Спросите про сроки"),
                ("Что с договором?", "Договор обсуждали в")
            ]
        );
        assert!(notes.iter().all(|note| note.at == Some(12.0)), "each one remembers its moment in the call");
    }

    /// Without a model the text is written down all the same, and nothing is asked of anybody.
    #[test]
    fn a_call_without_a_model_only_writes_down() {
        let mut talk = Talk::default();
        let now = Duration::from_secs(10);
        talk.hear(live::Event::Phrase(phrase("А сколько это будет стоить?", 5.0, Speaker::Others)), now, true);
        talk.hear(live::Event::Phrase(phrase("эхо из колонок", 6.0, Speaker::Me)), now, true);
        talk.hear(live::Event::Gone("эхо из колонок".into()), now, true);
        talk.ask(Kind::Now, now);
        assert!(talk.hints.is_empty() && !talk.is_connected());
        assert_eq!(talk.text.phrases.len(), 1);
        assert_eq!(talk.untold.len(), 1, "a model that is connected later is told what it has missed, and no more");
    }

    #[test]
    fn earlier_calls_are_part_of_the_background() {
        let earlier = |name: &str| Earlier {
            name: name.into(), summary: "Договорились о прототипе".into()
        };
        let text = background(None, &[earlier("Созвон 1"), earlier("Созвон 2")], 10_000);
        assert!(text.contains("## Созвон 1\nДоговорились") && text.contains("Созвон 2"));
        assert!(!background(None, &[earlier("Созвон 1"), earlier("Созвон 2")], 100).contains("Созвон 2"));
        assert_eq!(background(None, &[], 100), "");
        // Without room for a single call the notes are not announced either.
        assert_eq!(background(None, &[earlier("Созвон 1")], 10), "");
    }

    /// The project "shop" with a folder inside it, and two folders that belong to no project, one inside the other.
    fn folders() -> Metadata {
        let json = r#"{"folders": [
            {"id": "shop", "name": "Магазин", "createdAt": "", "about": "Редизайн магазина"},
            {"id": "calls", "name": "Созвоны", "createdAt": "", "parentId": "shop"},
            {"id": "private", "name": "Личное", "createdAt": ""},
            {"id": "diary", "name": "Дневник", "createdAt": "", "parentId": "private"}
        ]}"#;
        serde_json::from_str(json).unwrap()
    }

    /// A recording made on a day of December, with what a model wrote about it.
    fn recording(name: &str, day: u32, folder: &str) -> Entry {
        let json = format!(
            r#"{{"id": "{name}", "fileName": "{name}.m4a", "createdAt": "2026-12-{day:02}T09:30:00.000Z",
                "folderId": "{folder}", "summary": {{"text": "Итоги: {name}", "model": "", "createdAt": ""}}}}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    fn names(earlier: &[Earlier]) -> Vec<&str> {
        earlier.iter().map(|call| call.name.as_str()).collect()
    }

    #[test]
    fn a_call_is_told_what_its_project_remembers_the_newest_first_and_nothing_that_was_taken_out() {
        let meta = folders();
        // In no order at all: the library sorts its recordings, and a screen may show them in another order.
        let mut entries = vec![
            recording("Планёрка", 7, "shop"),
            recording("Демо", 21, "calls"),
            recording("Убрали из памяти", 22, "shop"),
            recording("Интервью", 14, "shop"),
            recording("Без итогов", 20, "shop"),
            recording("Личное", 23, "private"),
        ];
        entries[2].in_project_memory = false;
        entries[4].summary = None;

        let told = earlier(&meta, &entries, Some("shop"));
        assert_eq!(names(&told), ["Демо, 2026-12-21", "Интервью, 2026-12-14", "Планёрка, 2026-12-07"]);
        let text = background(None, &told, 10_000);
        assert!(text.contains("\n## Демо, 2026-12-21\nИтоги: Демо\n"), "{text}");
        let place = |name: &str| text.find(name).unwrap_or_else(|| panic!("{name} is missing in:\n{text}"));
        assert!(place("Демо") < place("Интервью") && place("Интервью") < place("Планёрка"), "the newest first");
        // What was taken out, what has no summary, and what lies in a folder outside the project.
        for left_out in ["Убрали из памяти", "Без итогов", "Личное"] {
            assert!(!text.contains(left_out), "{left_out} is in:\n{text}");
        }
        // A call in a folder of the project is a call of the project.
        assert_eq!(earlier(&meta, &entries, Some("calls")), told);

        // Taken back in, and the one with the newest day is told first.
        entries[2].in_project_memory = true;
        let told = earlier(&meta, &entries, Some("shop"));
        assert_eq!(names(&told)[..2], ["Убрали из памяти, 2026-12-22", "Демо, 2026-12-21"]);
        assert!(background(None, &told, 10_000).contains("## Убрали из памяти, 2026-12-22\nИтоги: Убрали из памяти"));

        // A call that goes into no folder, or into one that is gone, has no earlier calls.
        assert_eq!(earlier(&meta, &entries, None), []);
        assert_eq!(earlier(&meta, &entries, Some("no such folder")), []);
    }

    /// Outside every project a folder remembers its own recordings, as it did before a recording could be taken out.
    #[test]
    fn a_call_in_a_folder_of_no_project_is_told_about_the_earlier_calls_of_that_folder() {
        let meta = folders();
        let mut entries = vec![
            recording("Врач", 3, "private"),
            recording("Банк", 19, "private"),
            recording("Убрали из памяти", 12, "private"),
            recording("Без итогов", 21, "private"),
            recording("Запись в дневнике", 22, "diary"),
            recording("Планёрка", 7, "shop"),
            recording("Без папки", 23, "private"),
        ];
        entries[2].in_project_memory = false;
        entries[3].summary = None;
        entries[6].folder_id = None;

        let told = earlier(&meta, &entries, Some("private"));
        assert_eq!(names(&told), ["Банк, 2026-12-19", "Врач, 2026-12-03"], "the newest first, and no others");
        let text = background(None, &told, 10_000);
        assert!(text.contains("\n## Банк, 2026-12-19\nИтоги: Банк\n\n## Врач, 2026-12-03\nИтоги: Врач\n"), "{text}");
        for left_out in ["Убрали из памяти", "Без итогов", "Запись в дневнике", "Планёрка", "Без папки"]
        {
            assert!(!text.contains(left_out), "{left_out} is in:\n{text}");
        }
        // The number for a screen is true here as well: no documents, and the calls that were really given.
        assert_eq!(known(None, &told, 10_000), Known { documents: 0, calls: 2 });
        let little = 80;
        assert_eq!(known(None, &told, little), Known { documents: 0, calls: 1 }, "one fits, so one is counted");
        let text = background(None, &told, little);
        assert!(text.contains("## Банк") && !text.contains("## Врач"), "and it is the newest one:\n{text}");

        // Each folder keeps its own: the one inside it, and the project next to it.
        assert_eq!(names(&earlier(&meta, &entries, Some("diary"))), ["Запись в дневнике, 2026-12-22"]);
        assert_eq!(names(&earlier(&meta, &entries, Some("shop"))), ["Планёрка, 2026-12-07"]);
        // Back in the memory, the recording is told again.
        entries[2].in_project_memory = true;
        assert_eq!(names(&earlier(&meta, &entries, Some("private"))).len(), 3);
    }

    /// A project with two documents that can be read and one that cannot.
    fn project(dir: &std::path::Path) -> Project {
        let files = dir.join("Документы");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("Бриф.txt"), "Срок 12 дней. ".repeat(40)).unwrap();
        std::fs::write(files.join("Смета.md"), "Цена 180 000").unwrap();
        std::fs::write(files.join("Скан.pdf"), "not a pdf").unwrap();
        let library = Library::open(dir.join("library")).unwrap();
        let folder = library.create_folder("Пекарня", None).unwrap();
        Project::open(&library, &Folder { documents: vec![files], ..folder }, |_, _| {}).unwrap()
    }

    #[test]
    fn what_a_model_knows_is_counted_as_it_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let project = project(dir.path());
        let call = |number: usize| Earlier {
            name: format!("Созвон {number}"), summary: "Договорились. ".repeat(20)
        };
        let calls: Vec<Earlier> = (1..=6).map(call).collect();
        assert_eq!(known(None, &[], 10_000), Known::default());
        assert_eq!(known(Some(&project), &[], 10_000), Known { documents: 2, calls: 0 }, "only what could be read");
        assert_eq!(known(Some(&project), &calls, 100_000), Known { documents: 2, calls: 6 }, "everything fits");
        assert_eq!(known(None, &calls, 0), Known::default(), "nothing fits");

        // Whatever the room is, the number of calls is the number of calls that the model is told about, and the
        // newest are the ones that stay.
        let mut seen = std::collections::BTreeSet::new();
        for room in (0..6000).step_by(50) {
            for project in [None, Some(&project)] {
                let (text, known) = (background(project, &calls, room), known(project, &calls, room));
                let told = calls.iter().take_while(|call| text.contains(&format!("\n## {}\n", call.name))).count();
                assert_eq!(known.calls, told, "{room} bytes:\n{text}");
                assert_eq!(text.matches("\n## Созвон ").count(), told, "{room} bytes: none but the newest");
                assert_eq!(text.contains(EARLIER), told > 0, "{room} bytes: notes are announced only if some follow");
                assert_eq!(known.documents, if project.is_some() { 2 } else { 0 }, "a passage can come from each");
                seen.insert(told);
            }
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6], "every number was looked at");
        // The documents come first, so behind them there is room for fewer calls.
        let room = 1500;
        assert!(known(Some(&project), &calls, room).calls < known(None, &calls, room).calls);
    }

    /// A call that has no model gives nothing to anybody, so it has no number to show.
    #[test]
    fn a_call_without_a_model_knows_nothing() {
        let talk = Talk {
            earlier: vec![Earlier { name: "Созвон".into(), summary: "Итоги".into() }],
            ..Talk::default()
        };
        assert_eq!(talk.known(), None);
    }
}
