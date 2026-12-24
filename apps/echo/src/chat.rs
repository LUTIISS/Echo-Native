//! "Чат": a conversation with a language model about a project, a folder or all recordings, without a call.
//!
//! Nothing that a conversation needs lives in the screen. `EchoApp::follow_chat` takes in the answers with every
//! frame, also while another mode is looked at or the window is covered. Whatever reads a file, opens a project or
//! searches the recordings happens on one thread of its own, one job after the other.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, prompts};
use echo_core::chat::{Conversation, Place, Source, Turn};
use echo_core::documents::Project;
use echo_core::model::{Metadata, now_iso};
use echo_core::{Entry, Library};
use egui::{Align2, Context, Key, Rect, ScrollArea, Stroke, Ui, Vec2, pos2, vec2};

use crate::ai::{self, Purpose};
use crate::app::{Access, Action, EchoApp, Mode, strip};
use crate::i18n::{Strings, fill};
use crate::model_button::{self, ModelButton};
use crate::settings_window::Section;
use crate::talk::{self, Earlier, Known};
use crate::theme::{Weight, colors, font, icons, radius};
use crate::widgets::{self, Button, ButtonKind, icon_button, line, paint, paragraph};
use crate::{drop_zone, markdown, overview};

/// Which recordings a conversation is about: those of a folder with everything in it, or all of them.
pub type Scope = Option<String>;

/// Finds the places of the recordings that go to the model with a question, in so many bytes. Tests put a slow
/// one in its place.
pub type Searcher = fn(&[&Entry], &str, usize) -> Vec<Place>;

/// What a model is told about a folder before the first question, and what is searched with every question.
pub struct Knowledge {
    /// The documents and the recordings whose notes the model is told, counted as it is told them.
    pub known: Known,
    /// The recordings whose text is searched for the places that fit a question.
    pub searched: usize,
    background: Arc<String>,
    /// For the passages of documents that are too long to be told whole.
    project: Option<Arc<Project>>,
}

/// What the knowledge about a folder depends on: the library as it was, and the room of the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    library: u64,
    room: usize,
}

#[derive(Default)]
struct Knowing {
    asked: Option<Stamp>,
    got: Option<(Stamp, Arc<Knowledge>)>,
}

/// Everything that the thread of the chat needs to find out what a model is told about a folder.
#[derive(Clone)]
struct Inputs {
    scope: Scope,
    library: Library,
    meta: Metadata,
    entries: Vec<Arc<Entry>>,
    /// How much the model may know before the first question.
    room: usize,
}

/// What goes to the model with one question.
struct Prepared {
    stamp: Stamp,
    knowledge: Arc<Knowledge>,
    news: String,
    sources: Vec<Source>,
}

enum Done {
    Loaded(Scope, Conversation),
    Known(Scope, Stamp, Arc<Knowledge>),
    Prepared(Scope, u64, Prepared),
}

type Job = Box<dyn FnOnce() -> Option<Done> + Send>;

/// The thread of the chat. It reads and writes the conversations, opens projects and searches the recordings.
struct Worker {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// Asked for, and not finished yet.
    pending: Arc<AtomicUsize>,
}

impl Worker {
    fn start(ctx: &Context) -> Self {
        let (jobs, waiting) = mpsc::channel::<Job>();
        let (sender, done) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let (ctx, left) = (ctx.clone(), pending.clone());
        let work = move || {
            for job in waiting {
                let result = job();
                left.fetch_sub(1, Ordering::Release);
                if let Some(done) = result
                    && sender.send(done).is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        };
        std::thread::Builder::new().name("chat".into()).spawn(work).expect("the system allows one more thread");
        Self { jobs, done, pending }
    }

    fn ask(&self, job: impl FnOnce() -> Option<Done> + Send + 'static) {
        self.pending.fetch_add(1, Ordering::Release);
        let _ = self.jobs.send(Box::new(job));
    }

    /// Writes a conversation to the disk, after everything that was asked for before.
    fn keep(&self, library: &Library, scope: &Scope, conversation: &Conversation) {
        let (library, scope, conversation) = (library.clone(), scope.clone(), conversation.clone());
        self.ask(move || {
            if let Err(error) = library.save_conversation(scope.as_deref(), &conversation) {
                log::error!("the conversation is not kept: {error:#}");
            }
            None
        });
    }
}

/// The model that a conversation is held with, and what it was told at the beginning.
struct Speaker {
    assistant: Assistant,
    connection: Connection,
    background: Arc<String>,
}

/// A question that is being answered, or that could not be.
pub struct Asking {
    pub question: String,
    /// The answer as far as it is written.
    pub text: String,
    /// The recordings whose places went to the model with the question. Known once they were searched.
    pub sources: Vec<Source>,
    /// Who writes the answer, for people.
    pub author: String,
    asked_at: String,
    connection: Connection,
    /// Which question of this run of Echo it is.
    number: u64,
    /// Its number at the model, once it was handed over.
    id: Option<u64>,
    /// Which part of a long background is being read, and of how many.
    pub reading: Option<(usize, usize)>,
    pub problem: Option<Problem>,
}

/// One conversation: what is kept of it, and what is going on in it.
#[derive(Default)]
pub struct Thread {
    /// The questions that have their answers, the oldest first, as they are on disk.
    pub conversation: Conversation,
    /// The disk was asked for the conversation, and has answered.
    is_asked_for: bool,
    is_loaded: bool,
    pub asking: Option<Asking>,
    /// Typed, and not sent yet.
    pub typed: String,
    speaker: Option<Speaker>,
}

impl Thread {
    /// A question is on its way to its answer. One that has failed is not.
    pub fn is_answering(&self) -> bool {
        self.asking.as_ref().is_some_and(|asking| asking.problem.is_none())
    }

    /// Takes in what the model has written. Returns `true` when an answer is complete and has to be kept.
    fn receive(&mut self) -> bool {
        let Some(speaker) = &self.speaker else { return false };
        while let Some(event) = speaker.assistant.event() {
            let Some(asking) = self.asking.as_mut().filter(|asking| asking.problem.is_none()) else { continue };
            match event {
                Event::Reading(id, part, all) if asking.id == Some(id) => asking.reading = Some((part, all)),
                Event::Text(id, text) if asking.id == Some(id) => asking.text += &text,
                Event::Failed(id, problem) if asking.id == Some(id) => asking.problem = Some(problem),
                Event::Done(id) if asking.id == Some(id) => {
                    if asking.text.trim().is_empty() {
                        asking.problem = Some(Problem::Empty);
                    } else {
                        self.keep();
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The question that was being answered becomes a part of the conversation, with what was written so far.
    fn keep(&mut self) {
        let Some(asking) = self.asking.take() else { return };
        self.conversation.turns.push(Turn {
            question: asking.question,
            answer: asking.text.trim().to_owned(),
            model: Some(asking.author).filter(|author| !author.is_empty()),
            asked_at: asking.asked_at,
            sources: asking.sources,
            extra: serde_json::Map::new(),
        });
    }

    /// Stops the answer that is being written. One that has said something is kept, as a hint of a call is.
    /// Returns `true` when the conversation has changed.
    fn stop(&mut self) -> bool {
        if let Some(speaker) = &mut self.speaker {
            speaker.assistant.stop();
        }
        let has_said =
            self.asking.as_ref().is_some_and(|asking| asking.problem.is_none() && !asking.text.trim().is_empty());
        if has_said {
            self.keep();
        } else {
            self.asking = None;
        }
        has_said
    }
}

/// What "Чат" remembers between two pictures, and while nobody looks at it.
pub struct Chat {
    threads: HashMap<Scope, Thread>,
    known: HashMap<Scope, Knowing>,
    worker: Option<Worker>,
    /// The library as it was when it was looked at last, and how often it has changed since Echo was started.
    seen: (Vec<Arc<Entry>>, Metadata),
    changes: u64,
    /// How many questions were asked since Echo was started.
    asked: u64,
    pub searcher: Searcher,
    /// The moment at which a question is asked, as it is written down. Tests have a clock of their own.
    pub now: fn() -> String,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            known: HashMap::new(),
            worker: None,
            seen: (Vec::new(), Metadata::default()),
            changes: 0,
            asked: 0,
            searcher: echo_core::chat::places,
            now: now_iso,
        }
    }
}

impl Chat {
    /// The conversation about a folder, or about all recordings, once it was read from the disk.
    pub fn thread(&self, scope: &Scope) -> Option<&Thread> {
        self.threads.get(scope).filter(|thread| thread.is_loaded)
    }

    /// What a model is told about a folder, as far as that was found out for the library as it is now.
    pub fn knowledge(&self, scope: &Scope) -> Option<&Knowledge> {
        let (stamp, knowledge) = self.known.get(scope)?.got.as_ref()?;
        (stamp.library == self.changes).then_some(knowledge.as_ref())
    }

    /// Something is being read, written, found out or answered.
    pub fn is_busy(&self) -> bool {
        let is_working = self.worker.as_ref().is_some_and(|worker| worker.pending.load(Ordering::Acquire) > 0);
        is_working || self.threads.values().any(Thread::is_answering)
    }

    /// Another library is opened. No conversation of the old one belongs to it.
    pub(crate) fn forget(&mut self) {
        (self.threads, self.known) = (HashMap::new(), HashMap::new());
    }

    /// The last moment before Echo ends. An answer that is being written is kept as far as it has come, like one
    /// that was stopped, and whatever is on its way to the disk gets there.
    pub(crate) fn end(&mut self, library: &Library, patience: std::time::Duration) {
        let start = std::time::Instant::now();
        // Without the thread nothing was ever read or asked, so there is nothing to keep.
        let Some(worker) = &self.worker else { return };
        for (scope, thread) in &mut self.threads {
            if thread.stop() {
                worker.keep(library, scope, &thread.conversation);
            }
        }
        self.threads.clear();
        while worker.pending.load(Ordering::Acquire) > 0 && start.elapsed() < patience {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn worker(&mut self, ctx: &Context) -> &Worker {
        self.worker.get_or_insert_with(|| Worker::start(ctx))
    }

    fn save(&mut self, ctx: &Context, library: &Library, scope: &Scope) {
        let Some(thread) = self.threads.get(scope) else { return };
        let conversation = thread.conversation.clone();
        self.worker(ctx).keep(library, scope, &conversation);
    }
}

/// How much of the room of a model the places of the recordings may take with one question. They come on top of
/// what the model knows from the beginning, and the conversation needs its room as well.
fn places_room(connection: &Connection) -> usize {
    (connection.room() / 12).clamp(1_500, 12_000)
}

/// How much of a conversation a model is told when it is taken up again.
fn conversation_room(connection: &Connection) -> usize {
    connection.room() / 6
}

/// The recordings whose text is searched for a question: those of the folder with everything in it, or all of
/// them. A recording that was taken out of the memory of its project is not shown to a model here either.
fn searched<'a>(meta: &Metadata, entries: &'a [Arc<Entry>], scope: &Scope) -> Vec<&'a Entry> {
    let folders = scope.as_deref().map(|folder| meta.subtree(folder));
    let is_in_scope = |entry: &&Arc<Entry>| match &folders {
        Some(folders) => entry.folder_id.as_ref().is_some_and(|folder| folders.contains(folder)),
        None => true,
    };
    let is_searched = |entry: &&Arc<Entry>| entry.in_project_memory && !entry.segments.is_empty();
    entries.iter().filter(is_in_scope).filter(is_searched).map(Arc::as_ref).collect()
}

/// With all recordings chosen there is no project and no folder whose memory a model could be told. So it is told
/// the notes of every recording that has some, the newest first, unless the recording was taken out of a memory.
fn remembered_anywhere(entries: &[Arc<Entry>]) -> Vec<Earlier> {
    let mut remembered: Vec<&Arc<Entry>> = entries.iter().filter(|entry| entry.in_project_memory).collect();
    remembered.sort_by(|one, other| other.created_at.cmp(&one.created_at));
    let notes = |entry: &&Arc<Entry>| {
        let day = entry.created_at.get(..10).unwrap_or_default();
        let summary = entry.summary.as_ref()?.text.clone();
        Some(Earlier { name: format!("{}, {day}", entry.base_name()), summary })
    };
    remembered.iter().filter_map(notes).collect()
}

/// Finds out what a model is told about a folder: what the model of a call into that folder is told. May take a
/// moment, because the documents of a project are read for it.
fn knowledge(inputs: &Inputs) -> Knowledge {
    let entries = inputs.entries.iter().map(Arc::as_ref);
    let (project, earlier) = match inputs.scope.as_deref() {
        Some(folder) => {
            let project = inputs.meta.project_of(Some(folder)).and_then(|project| {
                Project::open(&inputs.library, project, |_, _| {})
                    .map_err(|error| log::error!("cannot open the project: {error:#}"))
                    .ok()
            });
            (project.map(Arc::new), talk::earlier(&inputs.meta, entries, Some(folder)))
        }
        None => (None, remembered_anywhere(&inputs.entries)),
    };
    let known = talk::known(project.as_deref(), &earlier, inputs.room);
    let background = Arc::new(talk::background(project.as_deref(), &earlier, inputs.room));
    let searched = searched(&inputs.meta, &inputs.entries, &inputs.scope).len();
    log::info!("the chat knows {} documents and {} recordings, and searches {searched}", known.documents, known.calls);
    Knowledge { known, searched, background, project }
}

/// What goes to the model with a question: the places of the recordings that fit it, and the passages of documents
/// that are too long to be known whole. Returns it with the recordings that the places are from.
fn prepare(
    inputs: &Inputs,
    knowledge: &Knowledge,
    question: &str,
    room: usize,
    searcher: Searcher,
) -> (String, Vec<Source>) {
    let recordings = searched(&inputs.meta, &inputs.entries, &inputs.scope);
    let places = searcher(&recordings, question, room);
    let mut news = echo_core::chat::told(&places, &recordings);
    if let Some(project) = knowledge.project.as_ref().filter(|project| !project.fits(inputs.room)) {
        let passages = project.passages(question, 8000);
        if !passages.is_empty() {
            news += &format!("\n(From the documents of the project:\n{})\n", passages.join("\n"));
        }
    }
    (news, echo_core::chat::sources(&places, &recordings))
}

impl EchoApp {
    fn chat_inputs(&self, scope: &Scope, connection: &Connection) -> Inputs {
        Inputs {
            scope: scope.clone(),
            library: self.library.clone(),
            meta: self.meta.clone(),
            entries: self.entries.clone(),
            room: talk::background_room(connection),
        }
    }

    /// Takes in what has happened in the conversations since the last frame, whether anybody looks at them or
    /// not, and reads what the open one needs.
    pub(crate) fn follow_chat(&mut self, ctx: &Context) {
        let is_same = |seen: &[Arc<Entry>], now: &[Arc<Entry>]| {
            seen.len() == now.len() && seen.iter().zip(now).all(|(one, other)| Arc::ptr_eq(one, other))
        };
        if !is_same(&self.chat.seen.0, &self.entries) || self.chat.seen.1 != self.meta {
            self.chat.seen = (self.entries.clone(), self.meta.clone());
            self.chat.changes += 1;
            if self.access == Access::Open {
                // A folder that was deleted has taken its conversation along. An answer about it that was still
                // being written is given up, or it would bring the file back.
                let meta = &self.meta;
                let is_there = |scope: &Scope| scope.as_deref().is_none_or(|folder| meta.folder(folder).is_some());
                self.chat.threads.retain(|scope, _| is_there(scope));
                self.chat.known.retain(|scope, _| is_there(scope));
            }
        }
        while let Some(done) = self.chat.worker.as_ref().and_then(|worker| worker.done.try_recv().ok()) {
            match done {
                Done::Loaded(scope, conversation) => {
                    let thread = self.chat.threads.entry(scope).or_default();
                    // What was asked before the file was read comes after what the file holds: the file is older.
                    let asked = std::mem::take(&mut thread.conversation.turns);
                    thread.conversation = conversation;
                    thread.conversation.turns.extend(asked);
                    thread.is_loaded = true;
                }
                Done::Known(scope, stamp, knowledge) => {
                    self.chat.known.entry(scope).or_default().got = Some((stamp, knowledge));
                }
                Done::Prepared(scope, number, prepared) => self.hand_over(ctx, scope, number, prepared),
            }
        }
        let finished: Vec<Scope> = self
            .chat
            .threads
            .iter_mut()
            .filter_map(|(scope, thread)| thread.receive().then(|| scope.clone()))
            .collect();
        for scope in finished {
            let library = self.library.clone();
            self.chat.save(ctx, &library, &scope);
        }
        // A conversation costs memory, and with a subscription a program. Only the one about the chosen folder
        // keeps its model while nothing is being answered.
        let chosen = self.sidebar.folder.clone();
        for (scope, thread) in &mut self.chat.threads {
            if *scope != chosen && !thread.is_answering() {
                thread.speaker = None;
            }
        }
        if self.mode != Mode::Chat || self.access != Access::Open {
            return;
        }
        // The open conversation is read once, and what its model knows is found out anew when the library changes.
        self.read_chat(ctx, &chosen);
        let Some(connection) = ai::connection(&self.settings, Purpose::Answers) else { return };
        let stamp = Stamp { library: self.chat.changes, room: talk::background_room(&connection) };
        let knowing = self.chat.known.entry(chosen.clone()).or_default();
        if knowing.asked != Some(stamp) {
            knowing.asked = Some(stamp);
            // The recordings are handed over only now: this runs with every picture.
            let inputs = self.chat_inputs(&chosen, &connection);
            self.chat.worker(ctx).ask(move || Some(Done::Known(chosen, stamp, Arc::new(knowledge(&inputs)))));
        }
    }

    /// Reads the conversation about a folder from the disk, once.
    fn read_chat(&mut self, ctx: &Context, scope: &Scope) {
        let thread = self.chat.threads.entry(scope.clone()).or_default();
        if !thread.is_asked_for {
            thread.is_asked_for = true;
            let (library, scope) = (self.library.clone(), scope.clone());
            self.chat.worker(ctx).ask(move || {
                let conversation = library.conversation(scope.as_deref());
                Some(Done::Loaded(scope, conversation))
            });
        }
    }

    /// Asks the model of the answers about the chosen folder. One question after the other: while one is being
    /// answered, the next one waits in its field.
    pub(crate) fn ask_chat(&mut self, ctx: &Context, question: String) {
        let Some(connection) = ai::connection(&self.settings, Purpose::Answers) else { return };
        let scope = self.sidebar.folder.clone();
        // The file is read before anything is asked. An answer that was kept without it would take its place.
        self.read_chat(ctx, &scope);
        let author = ai::author(&self.settings, Purpose::Answers, &self.ai.state);
        let inputs = self.chat_inputs(&scope, &connection);
        let stamp = Stamp { library: self.chat.changes, room: inputs.room };
        let thread = self.chat.threads.entry(scope.clone()).or_default();
        if thread.is_answering() || question.trim().is_empty() {
            return;
        }
        if thread.asking.take().is_some() {
            // The last question has failed. Something may have been repaired since then.
            thread.speaker = None;
        }
        self.chat.asked += 1;
        let number = self.chat.asked;
        let asked_at = (self.chat.now)();
        let question = question.trim().to_owned();
        thread.asking = Some(Asking {
            question: question.clone(),
            text: String::new(),
            sources: Vec::new(),
            author,
            asked_at,
            connection: connection.clone(),
            number,
            id: None,
            reading: None,
            problem: None,
        });
        let known = self.chat.known.get(&scope).and_then(|knowing| knowing.got.clone());
        let known = known.filter(|(found, _)| *found == stamp).map(|(_, knowledge)| knowledge);
        let (searcher, room) = (self.chat.searcher, places_room(&connection));
        self.chat.worker(ctx).ask(move || {
            let knowledge = known.unwrap_or_else(|| Arc::new(knowledge(&inputs)));
            let (news, sources) = prepare(&inputs, &knowledge, &question, room, searcher);
            Some(Done::Prepared(scope, number, Prepared { stamp, knowledge, news, sources }))
        });
    }

    /// What goes with a question is found. The model gets it with the question, and if it is not the model that
    /// the conversation was held with so far, or if it was told something else at the beginning, a new one is
    /// told what was said before.
    fn hand_over(&mut self, ctx: &Context, scope: Scope, number: u64, prepared: Prepared) {
        let knowing = self.chat.known.entry(scope.clone()).or_default();
        if knowing.got.as_ref().is_none_or(|(found, _)| found.library <= prepared.stamp.library) {
            knowing.got = Some((prepared.stamp, prepared.knowledge.clone()));
        }
        let Some(thread) = self.chat.threads.get_mut(&scope) else { return };
        let is_waited_for = |asking: &&mut Asking| asking.number == number && asking.id.is_none();
        let Some(asking) = thread.asking.as_mut().filter(is_waited_for) else { return };
        let background = prepared.knowledge.background.clone();
        let is_known = |speaker: &Speaker| speaker.connection == asking.connection && speaker.background == background;
        if !thread.speaker.as_ref().is_some_and(is_known) {
            let before = thread.conversation.told(conversation_room(&asking.connection));
            let told = background.clone();
            let role = Role {
                connection: asking.connection.clone(),
                instructions: prompts::CHAT,
                background: Box::new(move || format!("{told}{before}")),
                effort: Effort::Low,
            };
            let ctx = ctx.clone();
            let assistant = Assistant::conversing(role, move || ctx.request_repaint());
            thread.speaker = Some(Speaker { assistant, connection: asking.connection.clone(), background });
        }
        let Some(speaker) = &mut thread.speaker else { return };
        asking.sources = prepared.sources;
        asking.id = Some(speaker.assistant.ask(prepared.news, asking.question.clone()));
    }

    /// Stops the answer that is being written about the chosen folder.
    pub(crate) fn stop_chat(&mut self, ctx: &Context) {
        let scope = self.sidebar.folder.clone();
        if self.chat.threads.get_mut(&scope).is_some_and(Thread::stop) {
            let library = self.library.clone();
            self.chat.save(ctx, &library, &scope);
        }
    }

    /// Whether the conversation about the chosen folder has anything that a new one would lose.
    pub(crate) fn chat_has_turns(&self) -> bool {
        self.chat.threads.get(&self.sidebar.folder).is_some_and(|thread| !thread.conversation.turns.is_empty())
    }

    /// Begins a new conversation about the chosen folder. The old one is gone, from the disk as well.
    pub(crate) fn new_chat(&mut self, ctx: &Context) {
        let scope = self.sidebar.folder.clone();
        let Some(thread) = self.chat.threads.get_mut(&scope) else { return };
        thread.stop();
        (thread.conversation.turns, thread.asking, thread.speaker) = (Vec::new(), None, None);
        let library = self.library.clone();
        self.chat.save(ctx, &library, &scope);
    }
}

// The screen

/// Between the edge of the screen and what stands on it.
const PAD: f32 = 28.0;
/// Longer lines are hard to read.
const WIDEST: f32 = 760.0;
/// The name of the mode with the folder, and under it what the model knows.
const HEAD: f32 = 76.0;
/// As many lines as a question needs, up to this many. A longer one is scrolled in its field.
const LINES: f32 = 6.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    if app.access != Access::Open {
        return overview::unopened(app, ui);
    }
    let scope = app.sidebar.folder.clone();
    let palette = colors(ui);
    let area = ui.max_rect();
    let (top, rest) = area.split_top_bottom_at_y(area.top() + HEAD);
    head(app, ui, top, &scope);
    // The conversation is read from the disk: a moment in which there is nothing to show.
    let Some(thread) = app.chat.thread(&scope) else { return };
    let is_empty = thread.conversation.turns.is_empty() && thread.asking.is_none();
    let is_connected = ai::service(&app.settings).is_some();
    if is_empty && !is_connected {
        return no_model(app, ui, rest);
    }
    // A conversation scrolls under the head. The line says where it disappears.
    ui.painter().hline(rest.x_range(), rest.top() - 0.5, Stroke::new(1.0, palette.border));
    let width = (rest.width() - 2.0 * PAD).min(WIDEST);
    // Without a model nothing can be asked, so there is no field. What was answered before can still be read.
    let foot = if is_connected { foot_height(app, ui, &scope, width) } else { 0.0 };
    let (rest, foot) = rest.split_top_bottom_at_y(rest.bottom() - foot);
    let body = match cannot_answer(app, ui, rest, width) {
        Some(warning) => rest.with_max_y(warning.top()),
        None => rest,
    };
    if is_empty {
        // The first questions belong to the field under them, so they stand above its middle. In a wide window
        // that is not the middle of the screen.
        let column = Rect::from_min_size(pos2(body.left() + PAD, body.top()), vec2(width, body.height()));
        widgets::inside(ui, column, "nothing asked", |ui| nothing_asked(app, ui));
    } else {
        widgets::inside(ui, body, ("conversation", &scope), |ui| conversation(app, ui, &scope));
    }
    if is_connected {
        ui.painter().hline(foot.x_range(), foot.top() + 0.5, Stroke::new(1.0, palette.border));
        let field = Rect::from_min_size(pos2(foot.left() + PAD, foot.top()), vec2(width, foot.height()));
        widgets::inside(ui, field, "ask", |ui| ask(app, ui, &scope));
    }
}

/// What a folder is called where it is the thing that is talked about.
fn scope_name<'a>(app: &'a EchoApp, scope: &Scope) -> Option<&'a str> {
    let folder = app.meta.folder(scope.as_deref()?)?;
    Some(folder.name.as_str())
}

/// The name of the mode, which recordings the conversation is about, the way to a new one, and under them what
/// the model knows.
fn head(app: &mut EchoApp, ui: &mut Ui, row: Rect, scope: &Scope) {
    let t = app.t();
    let palette = colors(ui);
    let y = row.top() + 30.0;
    // The button stands above the right edge of the conversation, which a wide window does not fill.
    let mut right = (row.right() - PAD).min(row.left() + PAD + WIDEST);
    let has_something =
        app.chat.thread(scope).is_some_and(|thread| !thread.conversation.turns.is_empty() || thread.asking.is_some());
    if has_something {
        let button = Button::new(&t.chat_new, ButtonKind::Outline).small().icon(icons::PLUS);
        let place = Rect::from_min_size(pos2(right - button.width(ui), y - 14.0), vec2(button.width(ui), 28.0));
        if button.show_in(ui, place).clicked() {
            app.act(Action::NewChat);
        }
        right = place.left() - 16.0;
    }
    let room = right - row.left() - PAD;
    let title = line(ui, &t.mode_chat, font(20.0, Weight::Semibold), palette.foreground, room);
    let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(row.left() + PAD, y));
    let name = scope_name(app, scope).unwrap_or(&t.all_records);
    let words = line(ui, name, font(13.0, Weight::Regular), palette.secondary, room - title.width() - 10.0);
    // A little lower than the middle, so that the small letters stand on the line of the large ones.
    let words = paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(title.right() + 10.0, y + 2.0));
    let said = fill(&t.named_value, &[("name", &t.mode_chat), ("value", name)]);
    widgets::read_aloud(ui, title.union(words), "about", &said);

    // What the model knows, once that was found out. Without a model there is nobody who knows anything.
    let Some(knowledge) = app.chat.knowledge(scope).filter(|_| ai::service(&app.settings).is_some()) else { return };
    let knows = knows(t, knowledge);
    let words = line(ui, &knows, font(12.0, Weight::Regular), palette.secondary, row.width() - 2.0 * PAD);
    let left_center = pos2(row.left() + PAD, row.top() + 58.0);
    match scope {
        // The window of the project is where its documents are, and where a folder becomes a project.
        Some(folder) => {
            let place = Align2::LEFT_CENTER.anchor_size(left_center, vec2(words.size().x, 22.0));
            if widgets::link(ui, place, "knows", words, &t.project_knowledge).clicked() {
                app.act(Action::OpenProject(folder.clone()));
            }
        }
        // All recordings are no project, and have no window.
        None => {
            let place = paint(ui.painter(), words, Align2::LEFT_CENTER, left_center);
            widgets::read_aloud(ui, place, "knows", &knows);
        }
    }
}

/// What the model of a conversation knows, in the words of the hints of a call, and what is searched for it with
/// every question: "знает 12 документов и 6 созвонов · ищет в тексте 28 записей".
fn knows(t: &Strings, knowledge: &Knowledge) -> String {
    let counted = |text: &str, n: usize| fill(text, &[("n", &n.to_string())]);
    let Known { documents, calls } = knowledge.known;
    let (documents, calls) = (counted(&t.documents_count, documents), counted(&t.calls_count, calls));
    let told = match (knowledge.known.documents, knowledge.known.calls) {
        (0, 0) => None,
        (_, 0) => Some(fill(&t.knows, &[("what", &documents)])),
        (0, _) => Some(fill(&t.knows, &[("what", &calls)])),
        _ => Some(fill(&t.knows_both, &[("documents", &documents), ("calls", &calls)])),
    };
    let searches = (knowledge.searched > 0).then(|| counted(&t.chat_searches, knowledge.searched));
    match (told, searches) {
        (None, None) => t.chat_knows_nothing.clone(),
        (told, searches) => [told, searches].into_iter().flatten().collect::<Vec<_>>().join(" · "),
    }
}

/// Nobody can answer right now: why, and the way to the settings. Either no model is connected any more, and a
/// conversation from before is on the screen. Or the model that is connected cannot be reached, and then the
/// reason is said in the words that the settings use for it. The words stand at the foot of the conversation, and
/// their place is returned. With a model a question may still be asked under them: its answer says the same if
/// nothing has changed, and nobody can see from here that something was repaired.
fn cannot_answer(app: &mut EchoApp, ui: &Ui, area: Rect, width: f32) -> Option<Rect> {
    let t = app.t();
    let palette = colors(ui);
    let service = ai::service(&app.settings);
    let (text, color, label) = match (&app.ai.state, service) {
        (_, None) => (t.chat_needs_ai.clone(), palette.secondary, &t.connect_ai),
        (ai::State::Broken(problem), _) => (ai::explain(problem, service, t), palette.destructive_text, &t.settings),
        _ => return None,
    };
    let button = Button::new(label, ButtonKind::Outline).small();
    let wide = button.width(ui);
    let words = paragraph(ui, &text, font(13.0, Weight::Regular), color, width - wide - 16.0, 19.0);
    let height = words.size().y.max(28.0) + 20.0;
    let row = Rect::from_min_size(pos2(area.left() + PAD, area.bottom() - height), vec2(width, height));
    if service.is_none() {
        // These words are the foot of the screen, where the field would be.
        ui.painter().hline(area.x_range(), row.top() + 0.5, Stroke::new(1.0, palette.border));
    }
    let place = paint(ui.painter(), words, Align2::LEFT_CENTER, row.left_center());
    widgets::read_aloud(ui, place, "cannot answer", &text);
    let place = Rect::from_min_size(pos2(row.right() - wide, row.center().y - 14.0), vec2(wide, 28.0));
    if button.show_in(ui, place).clicked() {
        app.act(Action::OpenSettings(Some(Section::Ai)));
    }
    Some(row)
}

/// Nobody is connected who could answer: what is missing, and the way to it.
fn no_model(app: &mut EchoApp, ui: &Ui, area: Rect) {
    let t = app.t();
    let bottom = drop_zone::message(ui, area, &t.questions_title, &t.chat_needs_ai);
    let place = Rect::from_center_size(pos2(area.center().x, bottom + 38.0), vec2(170.0, 36.0));
    if Button::new(&t.connect_ai, ButtonKind::Primary).icon(icons::SPARKLE).show_in(ui, place).clicked() {
        app.act(Action::OpenSettings(Some(Section::Ai)));
    }
}

/// Nothing was asked yet: what this is for, and three questions to begin with.
fn nothing_asked(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    // A little above the middle: the questions under the words belong to them.
    let above = area.with_max_y(area.bottom() - 130.0);
    let bottom = drop_zone::message(ui, above, &t.questions_title, &t.chat_empty_hint);
    let mut top = bottom + 26.0;
    for question in [&t.chat_suggest_decided, &t.chat_suggest_tasks, &t.chat_suggest_prepare] {
        let label = line(ui, question, font(14.0, Weight::Medium), palette.foreground, area.width() - 80.0);
        let place = Rect::from_center_size(pos2(area.center().x, top + 17.0), vec2(label.size().x + 32.0, 34.0));
        let response = widgets::clickable(ui, place, ("suggestion", question), question);
        let hover = widgets::feedback(ui, &response).hover;
        ui.painter().rect_filled(place, radius::LG, widgets::blend(palette.card, palette.highlight, hover));
        paint(ui.painter(), label, Align2::CENTER_CENTER, place.center());
        if response.clicked() {
            app.act(Action::AskChat(question.clone()));
        }
        top += 42.0;
    }
}

/// The questions and their answers, the newest at the bottom.
fn conversation(app: &mut EchoApp, ui: &mut Ui, scope: &Scope) {
    let area = ui.max_rect();
    let mut actions = Vec::new();
    ScrollArea::vertical().id_salt("turns").stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            ui.vertical(|ui| {
                ui.set_width((area.width() - 2.0 * PAD).min(WIDEST));
                let Some(thread) = app.chat.thread(scope) else { return };
                for (index, turn) in thread.conversation.turns.iter().enumerate() {
                    ui.push_id(("turn", index), |ui| {
                        question(ui, &turn.question);
                        markdown::words(ui, &turn.answer, 15.0);
                        sources(app, ui, &turn.sources, &mut actions);
                        written(app, ui, turn);
                    });
                    ui.add_space(26.0);
                }
                if let Some(asking) = &thread.asking {
                    ui.push_id("asking", |ui| self::asking(app, ui, asking, &mut actions));
                }
            });
        });
        ui.add_space(16.0);
    });
    app.actions.append(&mut actions);
}

/// A question, above its answer.
fn question(ui: &mut Ui, question: &str) {
    let palette = colors(ui);
    let width = ui.available_width();
    let words = paragraph(ui, question, font(15.0, Weight::Semibold), palette.foreground, width, 22.0);
    let row = strip(ui, words.size().y + 8.0);
    let place = paint(ui.painter(), words, Align2::LEFT_TOP, row.min);
    // The question is only painted. Without it a screen reader would find answers to nothing.
    widgets::read_aloud(ui, place, "question", question);
}

/// The day of a moment that is written down as ISO 8601, where this computer is.
fn day(moment: &str) -> Option<jiff::ZonedDateTime> {
    let moment: jiff::Timestamp = moment.parse().ok()?;
    Some(moment.to_zoned_datetime(jiff::tz::TimeZone::system()))
}

/// The recordings whose places the model was given with a question, as small buttons with name and day. A click
/// opens the recording at the place that fits the question best, without playing it.
fn sources(app: &EchoApp, ui: &mut Ui, sources: &[Source], actions: &mut Vec<Action>) {
    if sources.is_empty() {
        return;
    }
    const GAP: f32 = 6.0;
    const ROW: f32 = 26.0;
    let t = app.t();
    let palette = colors(ui);
    ui.add_space(8.0);
    let width = ui.available_width();
    let caption = line(ui, &t.chat_from, font(12.0, Weight::Regular), palette.secondary, width);
    let named: Vec<(&Source, String, bool)> = sources
        .iter()
        .map(|source| {
            // A recording may have been renamed since, or deleted. Then the name is the one it had.
            let entry = app.entry(&source.entry);
            let name = entry.map_or(source.name.as_str(), |entry| entry.base_name());
            let date = day(&source.created_at).map(|day| app.language.date(day.date()));
            let label = [Some(name.to_owned()), date].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            (source, label, entry.is_some())
        })
        .collect();
    // From the left, and on to the next row where one is full.
    let mut places = Vec::new();
    let (mut left, mut row) = (caption.size().x + GAP + 2.0, 0.0_f32);
    for (_, label, _) in &named {
        let wide = Button::new(label, ButtonKind::Outline).small().width(ui).min(width);
        if left > 0.0 && left + wide > width {
            (left, row) = (0.0, row + 1.0);
        }
        places.push((left, row, wide));
        left += wide + GAP;
    }
    let area = strip(ui, (row + 1.0) * ROW + row * GAP);
    let place = paint(ui.painter(), caption, Align2::LEFT_CENTER, pos2(area.left(), area.top() + ROW / 2.0));
    widgets::read_aloud(ui, place, "from", &t.chat_from);
    for ((source, label, is_there), (left, row, wide)) in named.iter().zip(places) {
        let min = area.min + vec2(left, row * (ROW + GAP));
        let place = Rect::from_min_size(min, vec2(wide, ROW));
        let button = Button::new(label, ButtonKind::Outline).small().enabled(*is_there);
        let response = ui.push_id(("source", &source.entry), |ui| button.show_in(ui, place)).inner;
        if response.clicked() {
            actions.push(Action::OpenAt(source.entry.clone(), source.at));
        }
        if *is_there {
            response.on_hover_text(&t.chat_open_source);
        }
    }
}

/// Who wrote an answer and when, quietly, and the button that copies it.
fn written(app: &EchoApp, ui: &mut Ui, turn: &Turn) {
    let t = app.t();
    let palette = colors(ui);
    ui.add_space(6.0);
    let row = strip(ui, 22.0);
    let when = day(&turn.asked_at).map(|day| format!("{}, {}", app.language.date(day.date()), day.strftime("%H:%M")));
    let by = [turn.model.clone(), when].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let copy = Rect::from_center_size(pos2(row.right() - 11.0, row.center().y), Vec2::splat(22.0));
    if !by.is_empty() {
        let words = line(ui, &by, font(12.0, Weight::Regular), palette.secondary, copy.left() - 8.0 - row.left());
        let place = paint(ui.painter(), words, Align2::LEFT_CENTER, row.left_center());
        widgets::read_aloud(ui, place, "written", &by);
    }
    if icon_button(ui, copy, icons::COPY, 13.0, &t.copy_hint).clicked() {
        ui.ctx().copy_text(turn.answer.clone());
    }
}

/// The question that is being answered: what is written so far, with the button that stops it, or why there is
/// no answer, with another try.
fn asking(app: &EchoApp, ui: &mut Ui, asking: &Asking, actions: &mut Vec<Action>) {
    let t = app.t();
    let palette = colors(ui);
    question(ui, &asking.question);
    if !asking.text.trim().is_empty() {
        markdown::words(ui, asking.text.trim(), 15.0);
    }
    sources(app, ui, &asking.sources, actions);
    match &asking.problem {
        Some(problem) => {
            ui.add_space(if asking.text.trim().is_empty() { 0.0 } else { 8.0 });
            let text = ai::explain(problem, Some(asking.connection.service), t);
            let width = ui.available_width();
            let words = paragraph(ui, &text, font(13.0, Weight::Regular), palette.destructive_text, width, 19.0);
            let row = strip(ui, words.size().y + 42.0);
            let place = paint(ui.painter(), words, Align2::LEFT_TOP, row.min);
            widgets::read_aloud(ui, place, "answer problem", &text);
            let button = Rect::from_min_size(pos2(row.left(), row.bottom() - 32.0), vec2(120.0, 28.0));
            // Another try is of no use where something has to be set first, or where nobody is connected any more.
            let is_missing = matches!(problem, Problem::NoModel | Problem::WrongKey(_) | Problem::NoAddress);
            let needs_settings = is_missing || ai::service(&app.settings).is_none();
            let label = if needs_settings { &t.settings } else { &t.try_again };
            if Button::new(label, ButtonKind::Outline).small().show_in(ui, button).clicked() {
                let settings = Action::OpenSettings(Some(Section::Ai));
                actions.push(if needs_settings { settings } else { Action::AskChat(asking.question.clone()) });
            }
        }
        None => {
            ui.add_space(4.0);
            let row = strip(ui, 24.0);
            widgets::waiting_dots(ui, pos2(row.left() + 3.0, row.center().y + 2.0));
            if let Some((part, all)) = asking.reading.filter(|_| asking.text.is_empty()) {
                let label = fill(&t.reading_part, &[("n", &part.to_string()), ("all", &all.to_string())]);
                let label = line(ui, &label, font(13.0, Weight::Medium), palette.secondary, row.width() - 80.0);
                paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left() + 40.0, row.center().y));
            }
            let stop = Rect::from_center_size(pos2(row.right() - 11.0, row.center().y), Vec2::splat(22.0));
            // During a call the strip above has a button that stops the call. This one says what it stops.
            if icon_button(ui, stop, icons::STOP, 11.0, &t.chat_stop).clicked() {
                actions.push(Action::StopChat);
            }
        }
    }
}

/// How high the lines of the field for a question are.
fn field_line(ui: &Ui) -> f32 {
    ui.fonts_mut(|fonts| fonts.row_height(&font(14.0, Weight::Regular)))
}

/// How high the foot of the screen is: the field with as many lines as the question has, up to a limit, and the
/// air around it.
fn foot_height(app: &EchoApp, ui: &Ui, scope: &Scope, width: f32) -> f32 {
    let typed = app.chat.thread(scope).map_or("", |thread| thread.typed.as_str());
    let (field, _) = field_room(width);
    let color = colors(ui).foreground;
    let line = field_line(ui);
    let lines = if typed.is_empty() {
        1.0
    } else {
        // A line break at the end begins a line that has nothing on it yet, and that line is counted too.
        let written = paragraph(ui, typed, font(14.0, Weight::Regular), color, field - 20.0, line).size().y / line;
        written.round().clamp(1.0, LINES)
    };
    let field = if lines > 1.0 { lines * line + 18.0 } else { 36.0 };
    field + 28.0
}

/// How wide the field is next to the model and the button that sends, and how wide the model may be.
fn field_room(width: f32) -> (f32, f32) {
    let model = (width * 0.3).min(220.0);
    (width - model - 8.0 - 36.0, model)
}

/// The foot of the screen: the model that answers, the field for a question, and the button that sends it. Enter
/// sends as well, and Shift with Enter begins a new line.
fn ask(app: &mut EchoApp, ui: &mut Ui, scope: &Scope) {
    let t = app.t();
    let area = ui.max_rect().shrink2(vec2(0.0, 14.0));
    let (_, room) = field_room(area.width());
    let model = ModelButton::new(app, ui, Purpose::Answers, room).opens_upwards();
    let model_place =
        Rect::from_min_size(pos2(area.left(), area.bottom() - 32.0), vec2(model.width, model_button::HEIGHT));
    let field_left = model_place.right() + 8.0;
    model.show(app, ui, model_place);
    let send = Rect::from_center_size(pos2(area.right() - 15.0, area.bottom() - 18.0), Vec2::splat(30.0));
    let field = Rect::from_min_max(pos2(field_left, area.top()), pos2(send.left() - 6.0, area.bottom()));
    let hint = match scope_name(app, scope) {
        Some(name) => fill(&t.chat_ask_folder, &[("name", name)]),
        None => t.chat_ask_all.clone(),
    };
    let Some(thread) = app.chat.threads.get_mut(scope) else { return };
    let typed = widgets::message_area(ui, field, "question", &mut thread.typed, &hint);
    let enter = typed.has_focus() && ui.input(|input| input.key_pressed(Key::Enter) && !input.modifiers.shift);
    let clicked = icon_button(ui, send, icons::PAPER_PLANE_RIGHT, 16.0, &t.send).clicked();
    // One after the other. What is typed in the meantime waits in the field.
    if (enter || clicked) && !thread.typed.trim().is_empty() && !thread.is_answering() {
        let question = std::mem::take(&mut thread.typed).trim().to_owned();
        typed.request_focus();
        app.act(Action::AskChat(question));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    fn knowledge(documents: usize, calls: usize, searched: usize) -> Knowledge {
        Knowledge { known: Known { documents, calls }, searched, background: Arc::default(), project: None }
    }

    #[test]
    fn what_the_model_knows_and_what_is_searched_for_it_is_said_in_the_words_of_every_language() {
        let said = |language: Language, documents, calls, searched| {
            knows(language.strings(), &knowledge(documents, calls, searched))
        };
        let russian = Language::Russian;
        assert_eq!(said(russian, 12, 6, 28), "знает 12 документов и 6 созвонов · ищет в тексте 28 записей");
        assert_eq!(said(russian, 0, 1, 1), "знает 1 созвон · ищет в тексте 1 записи");
        assert_eq!(said(russian, 2, 0, 0), "знает 2 документа");
        // Nothing to tell from the beginning, and the text of the recordings is still searched.
        assert_eq!(said(russian, 0, 0, 3), "ищет в тексте 3 записей");
        assert_eq!(said(russian, 0, 0, 0), "знает только то, что вы расскажете");
        assert_eq!(said(Language::English, 1, 2, 1), "knows 1 document and 2 calls · searches the text of 1 recording");
        assert_eq!(said(Language::English, 0, 0, 0), "knows only what you tell it");
        for (language, ..) in Language::ALL {
            for numbers in [(0, 0, 0), (0, 0, 5), (3, 0, 0), (0, 4, 2), (7, 8, 9)] {
                let said = said(language, numbers.0, numbers.1, numbers.2);
                assert!(!said.is_empty() && !said.contains('{'), "{language:?} {numbers:?}: {said}");
            }
        }
    }

    #[test]
    fn the_places_of_a_question_take_a_small_part_of_the_room_of_any_model() {
        use echo_ai::Service;
        for service in Service::ALL {
            let connection = Connection::new(service, None);
            let (room, places) = (connection.room(), places_room(&connection));
            assert!((1_500..=12_000).contains(&places), "{service:?}: {places}");
            // What a model knows from the beginning, the conversation so far and the places of a question fit
            // together, with room left for the answer.
            let together = talk::background_room(&connection) + conversation_room(&connection) + places;
            assert!(together <= room * 2 / 3, "{service:?}: {together} of {room}");
        }
    }
}
