//! What happens around a call while it is being recorded: its text, and the hints.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, prompts};
use echo_capture::{Heard, Listener, Side};
use echo_core::documents::Project;
use echo_core::live::{self, Live, Sound};
use echo_core::model::Folder;
use echo_core::text::{self, SpeakerNames};
use echo_core::{Library, Note, Segment, Speaker};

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
    /// What the assistant has not heard yet.
    untold: Vec<Segment>,
    opening: Option<Receiver<Arc<Project>>>,
    project: Option<Arc<Project>>,
    earlier: Vec<Earlier>,
    /// The assistant knows the documents from the beginning, as far as they fit into `room`.
    knows_project: Arc<AtomicBool>,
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
    /// The user pressed the button.
    Now,
    /// The user typed this.
    Aside(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Writing,
    Done,
    Failed(Problem),
}

impl Hint {
    /// The model may decide that a question needs no help. Until it is clear, nothing is shown.
    pub fn is_visible(&self) -> bool {
        !matches!(self.kind, Kind::Heard(_))
            || matches!(self.state, State::Failed(_))
            || !prompts::is_nothing(&self.answer)
    }

    fn has_text(&self) -> bool {
        !self.answer.trim().is_empty()
    }

    #[doc(hidden)]
    pub fn for_test(kind: Kind, at: f64, answer: &str, state: State) -> Self {
        Self { id: u64::MAX, kind, answer: answer.into(), at, state }
    }
}

/// What the assistant needs to know about earlier calls of the same project.
#[derive(Clone)]
pub struct Earlier {
    pub name: String,
    pub summary: String,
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
        let knows_project = Arc::new(AtomicBool::new(false));
        (self.room, self.knows_project) = (room, knows_project.clone());
        self.untold = self.text.phrases.clone();
        self.shown.clear();
        let (project, earlier) = (self.project.clone(), self.earlier.clone());
        let background = move || {
            let project = project.or_else(|| opened?.recv_timeout(PATIENCE).ok());
            knows_project.store(project.is_some(), Ordering::Relaxed);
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
                if auto_hints && phrase.speaker == Some(Speaker::Others) {
                    asked = question(&phrase.text);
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
            // What the user has asked for comes first.
            Some(Hint { state: State::Writing, .. }) => self.waiting = Some(together(self.waiting.as_ref())),
            _ => self.ask(Kind::Heard(question), now),
        }
    }

    pub fn ask(&mut self, kind: Kind, now: Duration) {
        if self.assistant.is_none() {
            return;
        }
        self.untold.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
        let mut news = text::timestamped(&self.untold, NAMES) + "\n";
        let task = match &kind {
            Kind::Heard(question) => prompts::heard_question(question),
            Kind::Now => prompts::HINT.to_owned(),
            Kind::Aside(question) => prompts::aside(question),
        };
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
        self.hints.retain(|hint| hint.kind != kind || !matches!(hint.state, State::Failed(_)) || hint.has_text());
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
                if matches!(hint.kind, Kind::Heard(_)) && prompts::is_nothing(&hint.answer) {
                    self.hints.remove(index);
                }
            }
            Event::Failed(_, problem) => {
                if matches!(problem, Problem::SignedOut | Problem::NotInstalled | Problem::NoKey) {
                    self.problem = Some(problem.clone());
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
            Kind::Heard(question) | Kind::Aside(question) => question,
            Kind::Now => String::new(),
        };
        let is_kept = |hint: &Hint| hint.is_visible() && hint.has_text();
        let hints = self.hints.into_iter().filter(is_kept);
        let notes = hints.map(|hint| Note { question: title(hint.kind), answer: hint.answer, at: Some(hint.at) });
        (self.text.phrases, notes.collect())
    }

    #[doc(hidden)]
    pub fn for_test(text: live::Text, hints: Vec<Hint>, problem: Option<Problem>) -> Self {
        Self { text, hints, problem, ..Self::default() }
    }
}

/// How much the model may know before the first question. The rest of its memory belongs to the call.
pub fn background_room(connection: &Connection) -> usize {
    (connection.room() / 3).min(200_000)
}

pub fn background(project: Option<&Project>, earlier: &[Earlier], room: usize) -> String {
    let mut background = project.map(|project| project.background(room)).unwrap_or_default();
    if !earlier.is_empty() {
        background += "\n# Notes from earlier calls of this project, the newest first\n";
    }
    for call in earlier {
        if background.len() + call.summary.len() > room + room / 4 {
            break;
        }
        background += &format!("\n## {}\n{}\n", call.name, call.summary);
    }
    background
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
    }
}
