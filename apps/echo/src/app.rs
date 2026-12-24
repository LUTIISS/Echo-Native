//! The state of the window and everything that can happen to it.
//!
//! Screens only draw and collect [`Action`]s. The actions are applied after the frame, in one place, so that no
//! screen has to change data while another part of it is being drawn.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use echo_ai::chat::Problem;
use echo_capture::{CallSource, Config, Denied, Microphone, Recorder};
use echo_core::documents;
use echo_core::download::{Download, LARGE_TURBO, Model};
use echo_core::library::new_recording_dir;
use echo_core::live;
use echo_core::model::{Folder, SUPPORTED_EXTENSIONS, new_id};
use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::settings::Settings;
use echo_core::text::{self, SpeakerNames};
use echo_core::tools::{Tools, models_dir};
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Entry, Library, Metadata, Note, Recording, Segment, Summary};
use echo_keys::screen::Desktop;
use egui::{Context, Rect, Sense, Ui, Vec2, ViewportCommand, pos2, vec2};

use crate::ai::{self, Ai, Purpose};
use crate::bar::{self, Bar, Hiding, Units};
use crate::chat::{self, Chat};
use crate::chooser::Chooser;
use crate::dictation::{self, Dictation};
use crate::export::{self, Format};
use crate::hotkey::{Key, Keys};
use crate::i18n::{Language, Strings, fill};
use crate::microphone::{self, SystemWide, Wake};
use crate::overview::{self, Overview};
use crate::project_window::ProjectWindow;
use crate::record::{Live, Sources};
use crate::rows::Rows;
use crate::settings_window::Section;
use crate::setup::{Sound, SoundCheck};
use crate::sidebar::Sidebar;
use crate::store::{News, Store};
use crate::study::{Finished, Material, Study, Tab};
use crate::talk::{self, Talk};
use crate::theme::colors;
use crate::tour::{self, Tour};
use crate::transcript::Transcript;
use crate::{call_screen, drop_zone, frame, media, project_window, record, settings_window, setup, transcript};
use crate::{watchdog, widgets};

/// What the window is used for. Each mode keeps what was open in it while another one is looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The recordings that are finished: one of them, or none.
    #[default]
    Records,
    /// A call: the form that begins it, and the call while it goes on.
    Live,
    /// Files on their way to becoming text.
    Media,
    /// What the recordings add up to, and the tasks that are still open after them.
    Overview,
    /// A conversation with a model about a project, a folder or all recordings, without a call.
    Chat,
    /// Dictation into any program: where it is switched on, tried and looked back at.
    Dictation,
}

impl Mode {
    pub const ALL: [Self; 6] = [Self::Records, Self::Live, Self::Media, Self::Overview, Self::Chat, Self::Dictation];

    pub fn name(self, t: &Strings) -> &str {
        match self {
            Self::Records => &t.mode_records,
            Self::Live => &t.mode_live,
            Self::Media => &t.mode_media,
            Self::Overview => &t.mode_overview,
            Self::Chat => &t.mode_chat,
            Self::Dictation => &t.mode_dictation,
        }
    }

    /// Opens the mode together with Cmd on a Mac, and with Ctrl elsewhere.
    fn key(self) -> egui::Key {
        match self {
            Self::Records => egui::Key::Num1,
            Self::Live => egui::Key::Num2,
            Self::Media => egui::Key::Num3,
            Self::Overview => egui::Key::Num4,
            Self::Chat => egui::Key::Num5,
            Self::Dictation => egui::Key::Num6,
        }
    }
}

/// What the open mode shows.
#[derive(Clone, Debug, PartialEq)]
pub enum View {
    /// "Записи" with nothing open.
    Records,
    /// "Записи" with a recording.
    Entry(String),
    /// "Эфир": the form that begins a call, or the call.
    Live,
    /// "Медиа": the place for new files, and all that are in work.
    Media,
    /// "Медиа": one file in work.
    Session(String),
    /// "Обзор": the numbers of a period, and the open tasks.
    Overview,
    /// "Чат": the conversation about the chosen folder, or about all recordings.
    Chat,
    /// "Диктовка": its switch, its state, a field to try it in and what was dictated.
    Dictation,
}

/// Something that is being transcribed, or waits for it, or has failed.
pub struct Session {
    pub id: String,
    pub name: String,
    pub source: Source,
    pub status: Status,
    pub fraction: f32,
    pub eta: Option<u64>,
    pub language: Option<String>,
    pub live: Vec<Segment>,
    pub cancel: Cancel,
    /// The entry that is already in the library while its text is still being made.
    pub entry: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    Processing,
    Failed(String),
}

/// Whether the library can be shown.
#[derive(Clone, Debug, PartialEq)]
pub enum Access {
    /// Since when, in seconds of the interface clock.
    Opening(Option<f64>),
    Open,
    Closed(String),
}

/// A call, from the click on "start" until its files are closed.
#[expect(clippy::large_enum_variant, reason = "there is only ever one")]
pub enum Call {
    Starting(Receiver<anyhow::Result<(Recording, Recorder)>>),
    Running(Recording, Recorder),
    /// Comes back with the last words. An error means that a track was not closed properly.
    Stopping(Receiver<(Recording, anyhow::Result<()>)>),
}

/// Where a window was, and how big.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Before {
    pub size: Vec2,
    /// Its upper left corner, counted the way the system counts its screens: see [`Units`].
    pub position: Option<egui::Pos2>,
    pub maximized: bool,
}

/// Whether the running call has somebody to ask for hints.
#[derive(Clone, Debug, PartialEq)]
pub enum Hinting {
    /// Nobody: the call writes no text down, or no language model is connected.
    Nobody,
    /// Somebody who cannot answer, and why.
    Broken(Problem),
    Ready,
}

pub enum Dialog {
    DeleteEntries(Vec<String>),
    DeleteFolder(String),
    DeleteTag(String),
    CancelSession(String),
    /// A new conversation takes the place of the one about the chosen folder, which has something to lose.
    NewChat,
    /// The window should close, but work is still going on.
    Quit,
    /// A microphone that Echo switched off is still off, and no call runs: switch it on?
    MicrophoneLeftOff,
}

/// What a running recording is asked to go on with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Follow {
    /// The microphone that the system gives to every program from now on.
    Microphone,
    /// Another source for the sound of the call: an app by its id, or the whole computer.
    Source(Option<String>),
}

pub enum Action {
    /// Opens a mode with something in it.
    Show(View),
    /// Opens a mode as it was left.
    Switch(Mode),
    /// The list shows the recordings of this folder and of the folders inside it, or all of them.
    Choose(Option<String>),
    Ask(Dialog),
    PickFiles,
    DownloadModel,
    CancelDownload,
    /// Records a few seconds to see whether the microphone and the sound of the computer arrive.
    CheckSound,
    /// The first steps are put aside for good, or brought back.
    FinishSetup,
    ShowSetup,
    AddFiles(Vec<PathBuf>),
    Retry(String),
    Transcribe(String),
    Rename(String, String),
    Move(Vec<String>, Option<String>),
    ToggleTag {
        entry: String,
        tag: String,
    },
    CreateTag {
        entry: String,
        name: String,
    },
    /// Takes a recording into the memory of its project or folder, or out of it.
    Remember(String, bool),
    CreateFolder {
        parent: Option<String>,
        name: String,
    },
    RenameFolder(String, String),
    Copy(String),
    /// Saves a recording as a file of this kind, wherever the user says.
    Export(String, Format),
    Reveal(PathBuf),
    StartRecording,
    StopRecording,
    /// The window becomes the control bar of the call, above all other windows, or the usual window again.
    SetBar(bool),
    /// Opens the bar, to show the hints and what else is under its head, or closes it.
    ExpandBar(bool),
    /// What the bar shows is this high. The window follows if it is not that high already.
    FitBar(f32),
    /// The handle of the bar is being dragged: the system moves the window along with the pointer.
    MoveBar,
    /// Asks for a hint.
    Help(talk::Kind),
    /// What should I say now? Asked while another program is in front.
    HelpFromElsewhere,
    /// The key for the recording was pressed while another program is in front: begin one, or stop the one that
    /// runs.
    RecordFromElsewhere,
    /// Switches the microphone off for every program, or on again.
    ToggleMicrophone,
    /// Makes another microphone the one that every program gets, by its id in the system. The recording follows.
    UseMicrophone(String),
    /// Records the other side of the call from another app, or from the whole computer.
    UseCallSource(Option<String>),
    /// The answer to the question about a microphone that was left off: switch it on, or leave it.
    SettleMicrophone(bool),
    /// Takes the control bar off the screen, or puts it back.
    ToggleBar,
    StopHint,
    /// Plays the open recording from this second.
    Play(f64),
    /// Opens a recording at the line that is said at this second. Nothing is played.
    OpenAt(String, f64),
    Summarize(String),
    /// Has a model look for the moments that say how a recording went.
    Analyze(String),
    SaveSummary(String, Summary),
    AskAbout(String, String),
    DeleteNote(String, Note),
    /// Asks the model of the answers about the chosen folder, or about all recordings.
    AskChat(String),
    /// Stops the answer that is being written there.
    StopChat,
    /// Begins a new conversation there. Asks first if the old one has anything to lose.
    NewChat,
    /// Finds out whether the chosen model can be used. A new key is saved first.
    CheckAi(Option<String>),
    SignIn,
    OpenWebsite(&'static str),
    OpenProject(String),
    /// Asks for a folder with documents on the disk and connects it: to the folder that is chosen, or, with all
    /// recordings chosen, to a new project that gets the name of that folder.
    ConnectDocuments,
    AddDocuments {
        folder: bool,
    },
    SaveProject,
    OpenPrivacySettings,
    OpenSettings(Option<Section>),
    SaveSettings,
    /// Something about dictation: its switch, its history, the key that begins and ends it.
    Dictation(dictation::screen::Change),
    SetDark(bool),
    ChooseLibrary,
    /// Tries again to open the library, for example after the user has allowed it.
    OpenLibrary,
    /// The tour of the window: asked for, a stop on or back, or brought to its end.
    Tour(tour::Step),
}

/// Asks where a file of some kind shall be saved, and suggests a name for it. `None` if the user backs out.
pub type SaveDialog = Box<dyn Fn(&str, Format) -> Option<PathBuf>>;
/// Asks the user for folders, and returns none when the user gives up.
pub type FolderDialog = Box<dyn Fn() -> Option<Vec<PathBuf>>>;

/// Asks the system where its displays are, and what the Dock, the menu bar or the taskbar leave free on each. A Mac
/// answers on the main thread only, which is the one that draws the window.
pub type Displays = Box<dyn Fn() -> anyhow::Result<Desktop>>;

pub struct EchoApp {
    pub settings: Settings,
    settings_path: Option<PathBuf>,
    pub language: Language,
    pub tools: Tools,
    /// The Whisper model on its way.
    pub download: Option<Download>,
    /// Which model is downloaded, and into which folder. Tests take a small one from this computer.
    pub model_source: (&'static Model, PathBuf),
    /// Why the last download did not get to its end. It stays on the screen until the next try.
    pub download_problem: Option<String>,
    /// Whether sound can be recorded here, as the first steps have found out.
    pub sound_check: SoundCheck,
    /// How long that look takes. Tests are in more of a hurry.
    pub sound_check_time: Duration,
    /// For paths only. Reading and writing go through `store`.
    pub library: Library,
    store: Store,
    pub access: Access,
    /// Newest first. Shared, because screens hold on to entries with thousands of segments while they draw.
    pub entries: Vec<Arc<Entry>>,
    pub meta: Metadata,
    pub mode: Mode,
    /// The recording that is open in "Записи".
    pub opened: Option<String>,
    /// The file whose progress "Медиа" shows. Without one it shows the place for new files and all that are in work.
    pub watched: Option<String>,
    pub sessions: Vec<Session>,
    queue: Queue,
    pub call: Option<Call>,
    /// Opens the devices of a call. Tests put made-up sound in their place.
    pub recorder: fn(Config) -> anyhow::Result<Recorder>,
    /// Asks where a file shall go, with a name to begin with. Tests answer in the place of the system's dialog.
    pub save_dialog: SaveDialog,
    /// Asks for folders with documents. Tests answer in the place of the system's dialog.
    pub folder_dialog: FolderDialog,
    /// Makes a file and writes it, on a thread of its own. Tests put a slow disk in its place.
    pub exporter: fn(&export::Job) -> anyhow::Result<()>,
    /// The files that are being written, by their names.
    exports: Vec<(String, Receiver<anyhow::Result<()>>)>,
    /// Levels and time of the running call, refreshed every frame.
    pub live: Option<Live>,
    /// The text and the hints of the running call, if they are wanted.
    pub talk: Option<Talk>,
    pub live_rows: Rows,
    /// The window while it is the control bar of the call.
    pub bar: Option<Bar>,
    /// The window shall become the bar as soon as it has left the full screen.
    wants_bar: bool,
    /// What this system does when it is asked to keep a window out of a shared screen. Tests show both answers.
    pub hiding: Hiding,
    /// In what this system counts the places on its screens. Tests show both kinds.
    pub units: Units,
    /// The displays of this computer, for the place of the control bar. Tests make them up.
    pub displays: Displays,
    /// What the window was last asked: to stay out of a shared screen, or not.
    is_hidden: bool,
    /// The keys that work while another program is in front.
    pub keys: Keys,
    /// Dictation into any program. In a window that is made for a test it touches nothing of the system: the one
    /// that is started for a user gets the real keys, microphone and clipboard in `main.rs`.
    pub dictation: Dictation,
    /// What the mode "Диктовка" remembers between two pictures.
    pub dictation_screen: dictation::screen::Screen,
    /// The microphone that every program gets: whether it is switched on, and which one it is.
    pub microphone: SystemWide,
    /// The recorder is opening another device in the middle of the call: what for, and where it will say whether
    /// it could.
    following: Vec<(Follow, Receiver<anyhow::Result<()>>)>,
    /// Why the recording could not go on with another device. It goes on with the one it had.
    pub call_problem: Option<(Follow, String)>,
    /// The call was begun with the key, from another program: it shows the bar and not the big window.
    begun_by_key: bool,
    was_in_call: bool,
    pub ai: Ai,
    /// Who has written the hints of the running call, and from when on.
    hint_authors: ai::Authors,
    /// What models are doing for finished recordings, by entry.
    pub studies: HashMap<String, Study>,
    pub tab: Tab,
    pub project_window: Option<ProjectWindow>,
    pub sources: Sources,
    pub sidebar: Sidebar,
    pub(crate) chooser: Chooser,
    /// The numbers of "Обзор", and what was ticked there.
    pub overview: Overview,
    /// The conversations of "Чат", by the folder that each is about.
    pub chat: Chat,
    /// What the tab "Разбор" of a recording remembers.
    pub analysis: crate::analysis::Shown,
    pub transcript: Transcript,
    pub settings_section: Option<Section>,
    /// Counted in the background once the settings are open.
    pub library_size: Option<u64>,
    counting: Option<Receiver<u64>>,
    dialog: Option<Dialog>,
    /// The tour of the window, while it is shown.
    pub tour: Option<Tour>,
    /// Somebody new has put the first steps aside, and is shown around as soon as nothing else needs an answer.
    wants_tour: bool,
    /// A message at the bottom of the window, with the time since when it can be seen.
    notice: Option<(String, Option<f64>)>,
    pub user: String,
    /// The date for "today" and "yesterday". Fixed in tests.
    pub today: Option<jiff::civil::Date>,
    pub actions: Vec<Action>,
    may_quit: bool,
    had_focus: bool,
    /// Only in the real app. Tests leave the screen alone.
    #[cfg(target_os = "macos")]
    pub menu: Option<crate::menu::Menu>,
}

impl EchoApp {
    /// `settings_path` is where preferences are saved. `None` keeps them in memory, for tests.
    pub fn new(ctx: &egui::Context, settings_path: Option<PathBuf>, tools: Tools) -> Self {
        let settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        Self::with_settings(ctx, settings, settings_path, tools)
    }

    pub fn with_settings(
        ctx: &egui::Context,
        settings: Settings,
        settings_path: Option<PathBuf>,
        tools: Tools,
    ) -> Self {
        crate::theme::install(ctx);
        if let Some(dark) = settings.dark {
            ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        }
        let library = Library::at(settings.library_dir());
        let repaint = ctx.clone();
        let language = settings.ui_language.as_deref().and_then(Language::from_code).unwrap_or_else(Language::system);
        Self {
            language,
            tools,
            download: None,
            model_source: (&LARGE_TURBO, models_dir()),
            download_problem: None,
            sound_check: SoundCheck::NotYet,
            sound_check_time: Duration::from_secs(3),
            store: open_store(ctx, &library),
            access: Access::Opening(None),
            entries: Vec::new(),
            meta: Metadata::default(),
            mode: Mode::default(),
            opened: None,
            watched: None,
            sessions: Vec::new(),
            queue: Queue::new(move || repaint.request_repaint()),
            call: None,
            recorder: Recorder::start,
            save_dialog: Box::new(export::ask_where),
            folder_dialog: Box::new(|| rfd::FileDialog::new().pick_folders()),
            exporter: export::save,
            exports: Vec::new(),
            live: None,
            talk: None,
            live_rows: Rows::default(),
            bar: None,
            wants_bar: false,
            // Until somebody has looked, a Mac is not relied on.
            hiding: if cfg!(target_os = "macos") { Hiding::NotFromWholeScreen } else { Hiding::Kept },
            units: Units::of_this_system(),
            displays: Box::new(echo_keys::screen::desktop),
            is_hidden: false,
            keys: Keys::default(),
            dictation: Dictation::made_up(&dictation::screen::folder(settings_path.as_deref()), waker(ctx)),
            dictation_screen: dictation::screen::Screen::default(),
            // Nobody is asked until a window is given sound settings: the one that is started for a user gets
            // those of the computer, a test makes some up.
            microphone: SystemWide::new(Arc::new(microphone::Unconnected), notes_folder(settings_path.as_deref())),
            following: Vec::new(),
            call_problem: None,
            begun_by_key: false,
            was_in_call: false,
            ai: Ai::default(),
            hint_authors: ai::Authors::default(),
            studies: HashMap::new(),
            tab: Tab::default(),
            project_window: None,
            sources: Sources::default(),
            sidebar: Sidebar::default(),
            chooser: Chooser::default(),
            overview: Overview::default(),
            chat: Chat::default(),
            analysis: crate::analysis::Shown::default(),
            transcript: Transcript::default(),
            settings_section: None,
            library_size: None,
            counting: None,
            dialog: None,
            tour: None,
            wants_tour: false,
            notice: None,
            user: std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default(),
            today: None,
            actions: Vec::new(),
            may_quit: false,
            had_focus: true,
            #[cfg(target_os = "macos")]
            menu: None,
            settings,
            settings_path,
            library,
        }
    }

    /// The library is still working on something. For tests, which have to wait for it.
    pub fn is_busy(&self) -> bool {
        self.store.is_busy()
    }

    /// A file is being written, or nobody has been told yet how that ended.
    pub fn is_exporting(&self) -> bool {
        !self.exports.is_empty()
    }

    pub fn t(&self) -> &'static Strings {
        self.language.strings()
    }

    pub fn speaker_names(&self) -> SpeakerNames<'static> {
        let t = self.t();
        SpeakerNames { me: &t.speaker_me, others: &t.speaker_others }
    }

    pub fn entry(&self, id: &str) -> Option<&Arc<Entry>> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    pub fn today(&self) -> jiff::civil::Date {
        self.today.unwrap_or_else(|| jiff::ZonedDateTime::now().date())
    }

    /// What the open mode shows right now.
    pub fn view(&self) -> View {
        match self.mode {
            Mode::Records => self.opened.clone().map_or(View::Records, View::Entry),
            Mode::Live => View::Live,
            Mode::Media => self.watched.clone().map_or(View::Media, View::Session),
            Mode::Overview => View::Overview,
            Mode::Chat => View::Chat,
            Mode::Dictation => View::Dictation,
        }
    }

    /// Whether this recording is on the screen right now.
    pub fn shows_entry(&self, id: &str) -> bool {
        self.mode == Mode::Records && self.opened.as_deref() == Some(id)
    }

    /// Whether the progress of this file in work is on the screen right now.
    pub fn shows_session(&self, id: &str) -> bool {
        self.mode == Mode::Media && self.watched.as_deref() == Some(id)
    }

    /// Where the running call will be kept: its project, or its folder where there is no project. `None` for a
    /// call that goes into no folder.
    pub fn call_place(&self) -> Option<&Folder> {
        let folder = match &self.call {
            Some(Call::Running(recording, _)) => recording.folder_id.as_deref(),
            // Not begun yet, or already being closed: where the form says the next call goes.
            _ => self.settings.call_folder.as_deref(),
        };
        self.meta.memory_of(folder)
    }

    /// Whether the running call has somebody to ask for hints, and whether that one can answer.
    pub fn hinting(&self) -> Hinting {
        match &self.talk {
            Some(talk) if ai::service(&self.settings).is_some() => {
                talk.problem.clone().map_or(Hinting::Ready, Hinting::Broken)
            }
            _ => Hinting::Nobody,
        }
    }

    /// Whether the system is asked to keep the control bar out of a shared screen. What the user has said counts.
    /// Until then Echo asks where the system does it, and does not ask where it shows the bar anyway.
    pub fn hides_bar(&self) -> bool {
        self.settings.bar.hidden.unwrap_or(self.hiding == Hiding::Kept)
    }

    /// The same for the window of Echo: only if the settings say so, and only where the system does it.
    pub fn hides_window(&self) -> bool {
        self.settings.hide_window && self.hiding == Hiding::Kept
    }

    pub fn act(&mut self, action: Action) {
        self.actions.push(action);
    }

    // One frame

    /// Everything that has to go on while the window cannot be seen. During a call it usually cannot: the browser is in
    /// front of it, and then nothing is drawn at all.
    pub fn work(&mut self, ctx: &Context) {
        let _busy = watchdog::busy("working");
        #[cfg(target_os = "macos")]
        if let Some(menu) = &mut self.menu {
            menu.follow(ctx, self.language);
        }
        self.receive_news(ctx);
        self.receive_events();
        self.follow_exports(ctx);
        self.follow_download(ctx);
        self.sound_check.update();
        self.follow_call(ctx);
        self.follow_bar(ctx);
        self.follow_microphone(ctx);
        self.follow_keys(ctx);
        dictation::screen::follow(self, ctx);
        self.follow_models(ctx);
        self.follow_chat(ctx);
        self.guard_close(ctx);
        self.apply_actions(ctx);
    }

    fn apply_actions(&mut self, ctx: &Context) {
        for action in std::mem::take(&mut self.actions) {
            self.apply(action, ctx);
        }
        if !self.actions.is_empty() {
            // One thing has led to another.
            ctx.request_repaint();
        }
        // The tour gives way to whatever has just come before it: a question, a window above the screens, a call.
        // The one that follows the first steps waits until none of them is there.
        if self.comes_before_tour() {
            self.end_tour(ctx);
        } else if self.wants_tour {
            self.wants_tour = false;
            self.begin_tour(ctx, true);
        }
        // Whatever has just changed, the bar or a setting, the window is told in the same frame. The first frame
        // tells it what the settings say.
        self.hide_from_sharing(ctx);
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let _busy = watchdog::busy("drawing");
        let palette = colors(ui);
        let area = ui.max_rect();
        // In the picture in which the window becomes the bar it is still as big as before, so that picture shows
        // what it showed, and the bar is drawn from the next one on.
        let now = ui.input(|input| input.time);
        if self.live.is_some() && self.bar.as_ref().is_some_and(|bar| now > bar.since) {
            // Nothing else has room in the bar. A question brings the big window back before it is asked, and a
            // message waits for it: its six seconds begin when it can be seen.
            widgets::clipped(ui, area, "bar", |ui| call_screen::bar(self, ui));
            self.apply_actions(ui.ctx());
            return;
        }
        ui.painter().rect_filled(area, 0, palette.canvas);
        tour::before_the_screens(self, ui);
        // Until the first steps are put aside the window shows only them: there is nothing to go to yet.
        let content = if self.settings.setup_done { frame::show(self, ui, area) } else { area };
        widgets::clipped(ui, content, "content", |ui| self.content(ui));

        if self.settings_section.is_some() {
            settings_window::show(self, ui);
        }
        project_window::show(self, ui);
        self.show_dialog(ui);
        tour::show(self, ui);
        self.show_notice(ui, content);
        self.accept_dropped_files(ui);
        self.shortcuts(ui);
        self.apply_actions(ui.ctx());
    }

    fn content(&mut self, ui: &mut Ui) {
        if !self.settings.setup_done {
            return setup::show(self, ui);
        }
        match self.view() {
            View::Records => transcript::nothing_open(self, ui),
            View::Entry(id) if self.entry(&id).is_some() => transcript::show(self, ui, &id),
            View::Live => record::show(self, ui),
            View::Media => media::show(self, ui),
            View::Session(id) if self.session(&id).is_some() => media::one(self, ui, &id),
            View::Overview => overview::show(self, ui),
            View::Chat => chat::show(self, ui),
            View::Dictation => dictation::screen::show(self, ui),
            // What was shown is gone, for example deleted. Its mode stays open.
            View::Entry(_) => self.act(Action::Show(View::Records)),
            View::Session(_) => self.act(Action::Show(View::Media)),
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        // The first steps have no list to hide and no modes to go to.
        if !self.settings.setup_done {
            return;
        }
        let toggle_sidebar = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Backslash);
        if ui.input_mut(|input| input.consume_shortcut(&toggle_sidebar)) {
            self.sidebar.collapsed = !self.sidebar.collapsed;
        }
        // A window above the screens keeps the keys: nothing changes behind it.
        let is_covered = self.settings_section.is_some() || self.project_window.is_some() || self.dialog.is_some();
        for mode in Mode::ALL {
            let key = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, mode.key());
            if !is_covered && ui.input_mut(|input| input.consume_shortcut(&key)) {
                self.act(Action::Switch(mode));
            }
        }
        dictation::screen::escape(self, ui);
    }

    fn accept_dropped_files(&mut self, ui: &Ui) {
        let (hovering, dropped) = ui.input(|input| {
            let paths: Vec<PathBuf> = input.raw.dropped_files.iter().map(|file| file.path().to_owned()).collect();
            (!input.raw.hovered_files.is_empty(), paths)
        });
        if hovering {
            drop_zone::overlay(ui, &self.t().drop_title);
        }
        if !dropped.is_empty() {
            self.act(Action::AddFiles(dropped));
        }
    }

    /// Makes a folder the one whose recordings are listed, or all recordings with `None`.
    fn choose(&mut self, folder: Option<String>) {
        self.sidebar.folder = folder.filter(|id| self.meta.folder(id).is_some());
        // The form of a call begins with the folder that is being looked at. "All recordings" is no folder to
        // record into, so it leaves the form as it was.
        if self.sidebar.folder.is_some() && self.settings.call_folder != self.sidebar.folder {
            self.settings.call_folder = self.sidebar.folder.clone();
            self.save_settings();
        }
    }

    /// Shows a folder that was just made, at once and as the chosen one, and has the library write it. Whoever
    /// makes a folder wants to see that it is there, and in a long list its place may be out of sight.
    fn take_in(&mut self, folder: Folder) -> String {
        let id = folder.id.clone();
        self.meta.folders.push(folder.clone());
        self.chooser.reveal = Some(id.clone());
        self.choose(Some(id.clone()));
        self.store.change(move |library| library.add_folder(folder).map(drop));
        id
    }

    /// Asks for a folder with documents and connects it, in one go. It goes to the folder that is chosen. With all
    /// recordings chosen there is none: then a project is made for it, with the name of the folder on the disk,
    /// unless one has these documents already. The window of the project shows what was found there.
    fn connect_documents(&mut self, ctx: &Context) {
        let Some(paths) = (self.folder_dialog)().filter(|paths| !paths.is_empty()) else { return };
        let chosen = self.sidebar.folder.clone().filter(|id| self.meta.folder(id).is_some());
        let has_them = |folder: &&Folder| paths.iter().all(|path| folder.documents.contains(path));
        let id = match chosen.or_else(|| self.meta.folders.iter().find(has_them).map(|folder| folder.id.clone())) {
            Some(id) => id,
            None => {
                let name = paths[0].file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                self.take_in(Library::new_folder(&name, None, &self.meta))
            }
        };
        self.choose(Some(id.clone()));
        let Some(folder) = self.meta.folder(&id).cloned() else { return };
        // There is no room for the window of a project in the bar.
        self.set_bar(ctx, false);
        let mut window = ProjectWindow::open(folder, &self.library, ctx);
        window.add(paths, &self.library, ctx);
        // Connected means connected: the documents are written down now, not when the window is closed.
        self.save_project(window.folder.clone());
        self.project_window = Some(window);
    }

    /// Writes down what a project is about and which documents belong to it.
    fn save_project(&mut self, folder: Folder) {
        let (id, about, documents) = (folder.id.clone(), folder.about.trim().to_owned(), folder.documents);
        if let Some(known) = self.meta.folders.iter_mut().find(|known| known.id == id) {
            (known.about, known.documents) = (about.clone(), documents.clone());
        }
        // A document may have been written anew since it was counted.
        self.chooser.documents.forget(Some(&id));
        self.store.change(move |library| library.set_project(&id, about, documents));
    }

    pub fn notify(&mut self, ctx: &Context, message: impl Into<String>) {
        self.notice = Some((message.into(), None));
        ctx.request_repaint();
    }

    fn show_notice(&mut self, ui: &Ui, content: Rect) {
        const SECONDS: f64 = 6.0;
        let Some((message, since)) = &mut self.notice else { return };
        let now = ui.input(|input| input.time);
        let age = now - *since.get_or_insert(now);
        if age > SECONDS {
            self.notice = None;
            return;
        }
        let palette = colors(ui);
        let font = crate::theme::font(13.0, crate::theme::Weight::Medium);
        let width = (content.width() - 80.0).min(520.0);
        let galley = widgets::paragraph(ui, message, font, palette.background, width, 19.0);
        let size = galley.size() + vec2(32.0, 20.0);
        let rect = Rect::from_center_size(pos2(content.center().x, content.bottom() - 80.0 - size.y / 2.0), size);
        widgets::read_aloud(ui, rect, "notice", message);
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("notice"));
        let painter = ui.ctx().layer_painter(layer);
        painter.rect_filled(rect, crate::theme::radius::LG, palette.foreground);
        widgets::paint(&painter, galley, egui::Align2::CENTER_CENTER, rect.center());
        ui.ctx().request_repaint_after(Duration::from_secs_f64(SECONDS - age));
    }

    // Dialogs

    fn show_dialog(&mut self, ui: &Ui) {
        let t = self.t();
        let Some(dialog) = &self.dialog else { return };
        let name_of = |id: &str| self.entry(id).map_or("", |entry| entry.file_name.as_str()).to_owned();
        let (title, text, back, action) = match dialog {
            Dialog::DeleteEntries(ids) if ids.len() == 1 => (
                t.delete_transcription.clone(),
                fill(&t.delete_confirm_single, &[("name", &name_of(&ids[0]))]),
                &t.cancel,
                &t.delete,
            ),
            Dialog::DeleteEntries(ids) => {
                let n = ids.len().to_string();
                let values = [("n", n.as_str())];
                (
                    fill(&t.delete_n_transcriptions, &values),
                    fill(&t.delete_confirm_batch, &values),
                    &t.cancel,
                    &t.delete,
                )
            }
            Dialog::DeleteFolder(id) => {
                let name = self.meta.folder(id).map_or("", |folder| folder.name.as_str());
                (t.delete_folder.clone(), fill(&t.delete_folder_confirm, &[("name", name)]), &t.cancel, &t.delete)
            }
            Dialog::DeleteTag(id) => {
                let name = self.meta.tags.iter().find(|tag| tag.id == *id).map_or("", |tag| tag.name.as_str());
                let text = fill(&t.delete_tag_confirm, &[("name", name)]);
                (format!("{}?", t.remove_tag), text, &t.cancel, &t.delete)
            }
            Dialog::CancelSession(id) => {
                let name = self.session(id).map_or("", |session| session.name.as_str());
                let text = fill(&t.cancel_transcription_confirm, &[("name", name)]);
                (t.cancel_transcription.clone(), text, &t.keep_going, &t.cancel_transcription)
            }
            Dialog::NewChat => (t.chat_new_title.clone(), t.chat_new_text.clone(), &t.cancel, &t.chat_new_action),
            Dialog::Quit if self.call.is_some() => {
                (t.recording.clone(), t.close_warning_detail.clone(), &t.cancel, &t.quit_anyway)
            }
            Dialog::Quit => (
                t.close_warning_title.clone(),
                format!("{} {}", t.close_warning_message, t.close_warning_detail),
                &t.cancel,
                &t.quit_anyway,
            ),
            Dialog::MicrophoneLeftOff => {
                // Nothing is lost by either answer, so neither is the color of a warning. If the system has just
                // refused to switch it on, the question says so.
                let text = match &self.microphone.problem {
                    Some((_, error)) => {
                        format!("{} {}", t.microphone_left_off_text, fill(&t.unmute_failed, &[("error", error)]))
                    }
                    None => t.microphone_left_off_text.clone(),
                };
                let kind = widgets::ButtonKind::Primary;
                let answer =
                    widgets::question(ui, &t.microphone_left_off, &text, &t.leave_muted, (&t.unmute_now, kind));
                if let Some(switch_on) = answer {
                    self.dialog = None;
                    self.act(Action::SettleMicrophone(switch_on));
                }
                return;
            }
        };
        let Some(confirmed) = widgets::confirm(ui, &title, &text, back, action) else { return };
        let Some(dialog) = self.dialog.take().filter(|_| confirmed) else { return };
        match dialog {
            Dialog::DeleteEntries(ids) => {
                if self.opened.as_ref().is_some_and(|open| ids.contains(open)) {
                    self.close_recording();
                }
                // Nobody needs the text or the summary any more.
                let sessions = self.sessions.iter().filter(|s| s.entry.as_ref().is_some_and(|id| ids.contains(id)));
                let sessions: Vec<String> = sessions.map(|session| session.id.clone()).collect();
                sessions.iter().for_each(|id| self.cancel_session(id));
                self.studies.retain(|id, _| !ids.contains(id));
                self.sidebar.selected.clear();
                self.store.change(move |library| ids.iter().try_for_each(|id| library.delete(id)));
            }
            Dialog::DeleteFolder(id) => {
                if self.sidebar.folder.as_ref().is_some_and(|open| self.meta.subtree(&id).contains(open)) {
                    self.sidebar.folder = None;
                }
                self.store.change(move |library| library.delete_folder(&id));
            }
            Dialog::DeleteTag(id) => {
                self.sidebar.tag = None;
                self.store.change(move |library| library.delete_tag(&id));
            }
            Dialog::CancelSession(id) => self.cancel_session(&id),
            Dialog::NewChat => self.new_chat(ui.ctx()),
            Dialog::Quit => {
                self.may_quit = true;
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
            // Answered where it is asked.
            Dialog::MicrophoneLeftOff => {}
        }
    }

    /// Closing the window must not silently end a call or lose half an hour of transcription.
    fn guard_close(&mut self, ctx: &Context) {
        let busy = self.call.is_some() || self.sessions.iter().any(|s| !matches!(s.status, Status::Failed(_)));
        if busy && !self.may_quit && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // The bar has no room for a question.
            self.set_bar(ctx, false);
            // The question has to be seen, also when the window was closed from the taskbar.
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            self.dialog = Some(Dialog::Quit);
        }
    }

    // Actions

    fn apply(&mut self, action: Action, ctx: &Context) {
        let _busy = watchdog::busy("an action");
        match action {
            Action::Show(view) => self.show_view(view),
            Action::Switch(mode) => self.go(|app| app.mode = mode),
            Action::Choose(folder) => self.choose(folder),
            Action::Ask(dialog) => {
                // The bar has no room for a question.
                self.set_bar(ctx, false);
                self.dialog = Some(dialog);
            }
            Action::PickFiles => {
                let picked = rfd::FileDialog::new().add_filter("Media", &SUPPORTED_EXTENSIONS).pick_files();
                self.add_files(ctx, picked.unwrap_or_default());
            }
            Action::DownloadModel => {
                // The old one first: two downloads at once would write into the same file.
                self.download = None;
                self.download_problem = None;
                let (model, dir) = self.model_source.clone();
                let ctx = ctx.clone();
                self.download = Some(Download::start(model, &dir, move || ctx.request_repaint()));
            }
            Action::CancelDownload => (self.download, self.download_problem) = (None, None),
            Action::CheckSound => self.check_sound(ctx),
            Action::FinishSetup => {
                self.set_setup_done(true);
                // Whoever sees the window for the first time is shown around it.
                self.wants_tour = !self.settings.tour_seen;
            }
            Action::ShowSetup => self.set_setup_done(false),
            Action::AddFiles(files) => self.add_files(ctx, files),
            Action::Retry(id) => {
                if self.can_transcribe(ctx)
                    && let Some(index) = self.sessions.iter().position(|session| session.id == id)
                {
                    let session = self.sessions.remove(index);
                    let id = self.enqueue(session.name, session.source);
                    self.show_view(View::Session(id));
                }
            }
            Action::Transcribe(id) => {
                if self.can_transcribe(ctx)
                    && let Some(entry) = self.entry(&id).cloned()
                {
                    let id = self.enqueue(entry.file_name.clone(), Source::Entry(Box::new(Entry::clone(&entry))));
                    self.show_view(View::Session(id));
                }
            }
            Action::Rename(id, name) => self.store.change(move |library| library.rename(&id, &name).map(drop)),
            Action::Move(ids, folder) => {
                self.sidebar.selected.clear();
                self.store.change(move |library| {
                    ids.iter().try_for_each(|id| library.move_to_folder(id, folder.as_deref()).map(drop))
                });
            }
            Action::ToggleTag { entry, tag } => self.store.change(move |library| toggle_tag(library, &entry, tag)),
            Action::CreateTag { entry, name } => {
                const COLORS: [&str; 8] =
                    ["#ef4444", "#f97316", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#8b5cf6", "#ec4899"];
                let color = COLORS[self.meta.tags.len() % COLORS.len()];
                self.store.change(move |library| toggle_tag(library, &entry, library.create_tag(&name, color)?.id));
            }
            Action::Remember(id, remembered) => {
                self.change_entry(&id, |entry| entry.in_project_memory = remembered);
                self.store.change(move |library| library.set_in_project_memory(&id, remembered).map(drop));
            }
            Action::CreateFolder { parent, name } => {
                self.take_in(Library::new_folder(&name, parent.as_deref(), &self.meta));
            }
            Action::RenameFolder(id, name) => self.store.change(move |library| library.rename_folder(&id, &name)),
            Action::Copy(id) => {
                if let Some(entry) = self.entry(&id) {
                    ctx.copy_text(text::plain(&entry.segments, Some(self.speaker_names())));
                }
            }
            Action::Export(id, format) => self.export(ctx, &id, format),
            Action::Reveal(path) => reveal(&path),
            Action::StartRecording => self.start_call(ctx),
            Action::StopRecording => {
                self.set_bar(ctx, false);
                self.stop_call();
            }
            Action::SetBar(on) => self.set_bar(ctx, on),
            Action::ExpandBar(open) => {
                self.settings.bar.stays_closed = !open;
                self.expand_bar(open);
            }
            Action::FitBar(height) => self.fit_bar(ctx, height),
            Action::MoveBar => {
                if let Some(bar) = &mut self.bar {
                    // From here on the bar is where the user puts it.
                    bar.is_held = true;
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
            }
            Action::Help(kind) => {
                self.ask_in_call(kind);
                // The answer is written under the head of the bar, or why there is none. Whoever asks wants to
                // read it, so a bar that was put away comes back.
                if (self.bar.is_some() || self.wants_bar) && self.hinting() != Hinting::Nobody {
                    self.expand_bar(true);
                    self.put_bar_away(ctx, false);
                }
            }
            Action::HelpFromElsewhere => {
                if !ctx.input(|input| input.viewport().focused.unwrap_or(true)) {
                    // The answer has to be seen, and the big window would cover the call.
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    self.set_bar(ctx, true);
                }
                self.apply(Action::Help(talk::Kind::Now), ctx);
            }
            Action::RecordFromElsewhere => self.record_from_elsewhere(ctx),
            Action::ToggleMicrophone => self.microphone.toggle(&wake(ctx)),
            Action::UseMicrophone(id) => self.microphone.choose(id, &wake(ctx)),
            Action::UseCallSource(source) => self.use_call_source(source),
            Action::SettleMicrophone(switch_on) => self.microphone.settle_what_was_left(switch_on, &wake(ctx)),
            Action::ToggleBar => self.toggle_bar(ctx),
            Action::StopHint => self.talk.iter_mut().for_each(Talk::stop),
            Action::Play(seconds) => transcript::play(self, seconds),
            Action::OpenAt(id, seconds) => {
                self.show_view(View::Entry(id));
                // The lines are in the text, whichever part of the recording was open before.
                self.tab = Tab::Text;
                self.transcript.go_to(seconds);
            }
            Action::Summarize(id) => self.summarize(ctx, &id),
            Action::Analyze(id) => self.analyze(ctx, &id),
            Action::SaveSummary(id, summary) => self.save_summary(&id, summary),
            Action::AskAbout(id, question) => self.ask_about(ctx, &id, question),
            Action::DeleteNote(id, note) => {
                self.change_entry(&id, |entry| entry.delete_note(&note));
                self.store.change(move |library| library.delete_note(&id, &note).map(drop));
            }
            Action::AskChat(question) => self.ask_chat(ctx, question),
            Action::StopChat => self.stop_chat(ctx),
            Action::NewChat if self.chat_has_turns() => self.dialog = Some(Dialog::NewChat),
            Action::NewChat => self.new_chat(ctx),
            Action::CheckAi(key) => self.ai.check(ctx, &self.settings, key),
            Action::SignIn => {
                let result = ai::service(&self.settings).map_or(Ok(()), ai::sign_in);
                self.report(ctx, result);
            }
            Action::OpenWebsite(address) => {
                #[cfg(windows)]
                let result = ai::open_apart(address);
                #[cfg(not(windows))]
                let result = {
                    ctx.open_url(egui::OpenUrl::new_tab(address));
                    Ok(())
                };
                self.report(ctx, result);
            }
            Action::OpenProject(id) => {
                if let Some(folder) = self.meta.folder(&id).cloned() {
                    // There is no room for it in the bar.
                    self.set_bar(ctx, false);
                    self.project_window = Some(ProjectWindow::open(folder, &self.library, ctx));
                }
            }
            Action::ConnectDocuments => self.connect_documents(ctx),
            Action::AddDocuments { folder } => {
                let picked = if folder {
                    (self.folder_dialog)()
                } else {
                    rfd::FileDialog::new().add_filter("Documents", &documents::EXTENSIONS).pick_files()
                };
                if let (Some(window), Some(paths)) = (&mut self.project_window, picked) {
                    window.add(paths, &self.library, ctx);
                }
            }
            Action::SaveProject => {
                if let Some(ProjectWindow { folder, .. }) = self.project_window.take() {
                    self.save_project(folder);
                }
            }
            Action::OpenPrivacySettings => open_privacy_settings(ctx),
            Action::OpenSettings(section) => {
                if section == Some(Section::Storage) {
                    self.count_library(ctx);
                }
                if section == Some(Section::Ai) {
                    // It may have changed since the last look, for example by signing out in a terminal.
                    self.ai.look_again(ctx, &self.settings);
                }
                if section.is_some() {
                    // There is no room for them in the bar.
                    self.set_bar(ctx, false);
                }
                self.settings_section = section;
            }
            Action::SaveSettings => {
                self.save_settings();
                self.follow_settings(ctx);
            }
            Action::Dictation(change) => dictation::screen::apply(self, change, ctx),
            Action::SetDark(dark) => {
                self.settings.dark = Some(dark);
                ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
                self.save_settings();
            }
            Action::ChooseLibrary => {
                let picked = rfd::FileDialog::new().set_directory(self.library.root()).pick_folder();
                if let Some(dir) = picked {
                    self.settings.library_dir = Some(dir.clone());
                    self.save_settings();
                    self.library = Library::at(dir);
                    self.apply(Action::OpenLibrary, ctx);
                    self.count_library(ctx);
                }
            }
            Action::OpenLibrary => {
                self.store = open_store(ctx, &self.library);
                self.access = Access::Opening(None);
                (self.entries, self.meta) = (Vec::new(), Metadata::default());
                self.chooser.documents.forget(None);
                self.overview.forget();
                self.chat.forget();
                self.close_recording();
            }
            Action::Tour(step) => self.walk_tour(step, ctx),
        }
    }

    // The tour

    fn walk_tour(&mut self, step: tour::Step, ctx: &Context) {
        match step {
            tour::Step::Begin => {
                // Asked for in the settings, which make room for it.
                self.settings_section = None;
                self.begin_tour(ctx, false);
            }
            tour::Step::Next | tour::Step::Back => {
                let on = step == tour::Step::Next;
                if self.tour.as_mut().is_some_and(|shown| shown.go(on)) {
                    self.show_stop(ctx);
                }
            }
            tour::Step::End => self.end_tour(ctx),
        }
    }

    /// Whether something comes before the tour: the first steps, a window above the screens, a question, a call.
    fn comes_before_tour(&self) -> bool {
        !self.settings.setup_done
            || self.settings_section.is_some()
            || self.project_window.is_some()
            || self.dialog.is_some()
            || self.call.is_some()
            || self.live.is_some()
    }

    /// Shows the window around. `is_first` for the tour that follows the first steps by itself.
    fn begin_tour(&mut self, ctx: &Context, is_first: bool) {
        if self.tour.is_some() || self.comes_before_tour() {
            return;
        }
        self.tour = Some(Tour::new(self.mode, self.sidebar.collapsed, is_first));
        if !self.settings.tour_seen {
            self.settings.tour_seen = true;
            self.save_settings();
        }
        self.show_stop(ctx);
    }

    /// Opens what the stop of the tour speaks about: its mode, and the list if the thing stands in it.
    fn show_stop(&mut self, ctx: &Context) {
        let Some(shown) = &self.tour else { return };
        let (mode, needs_list) = (shown.mode(), shown.needs_list(self.settings.navigation));
        self.go(|app| app.mode = mode);
        if needs_list && self.sidebar.collapsed {
            self.sidebar.open_at_once(ctx);
        }
    }

    /// Takes the veil away. What was open before is open again: the mode, and the list if it was folded away. A
    /// recording that was open has stayed open all the time. Somebody new is taken to where work begins, and is
    /// told where the tour is found again.
    fn end_tour(&mut self, ctx: &Context) {
        let Some(ended) = self.tour.take() else { return };
        let (mode, is_list_folded) = ended.before;
        self.sidebar.collapsed = is_list_folded;
        // A call that has begun meanwhile has opened its own screen.
        if self.call.is_none() {
            let mode = if ended.is_first { Mode::Live } else { mode };
            self.go(|app| app.mode = mode);
        }
        if ended.is_first {
            self.notify(ctx, tour::again(self.t()));
        }
    }

    /// Changes what the window shows. A recording that is closed by that is forgotten with its sound, as in the
    /// current app. One that only leaves the screen, because another mode is looked at, falls silent and keeps
    /// its place: the line that was read, the search and the moment of the sound are there on the way back.
    fn go(&mut self, change: impl FnOnce(&mut Self)) {
        let (before, opened) = (self.view(), self.opened.clone());
        change(self);
        if self.opened != opened {
            self.transcript = Transcript::default();
        } else if self.view() != before {
            self.transcript.fall_silent();
        }
        if self.mode != Mode::Overview {
            // Whatever was ticked there stays in its place only for as long as the mode is looked at.
            self.overview.leave();
        }
    }

    /// Opens a mode with something in it.
    fn show_view(&mut self, view: View) {
        self.go(|app| match view {
            View::Records => (app.mode, app.opened) = (Mode::Records, None),
            View::Entry(id) => (app.mode, app.opened) = (Mode::Records, Some(id)),
            View::Live => app.mode = Mode::Live,
            View::Media => (app.mode, app.watched) = (Mode::Media, None),
            View::Session(id) => (app.mode, app.watched) = (Mode::Media, Some(id)),
            View::Overview => app.mode = Mode::Overview,
            View::Chat => app.mode = Mode::Chat,
            View::Dictation => app.mode = Mode::Dictation,
        });
    }

    /// The open recording is gone, or its library is. "Записи" has nothing open then, whichever mode is looked at.
    fn close_recording(&mut self) {
        self.opened = None;
        self.transcript = Transcript::default();
    }

    /// Puts the first steps aside, or brings them back. They take the whole window, so nothing may go on playing
    /// behind them.
    fn set_setup_done(&mut self, done: bool) {
        self.settings.setup_done = done;
        self.save_settings();
        if !done {
            self.settings_section = None;
            self.transcript = Transcript::default();
        }
    }

    /// Records for a moment and keeps nothing. That shows whether a call would be heard, and it is the moment for
    /// the system to ask its questions about permissions: now, and not when a call begins.
    fn check_sound(&mut self, ctx: &Context) {
        if self.call.is_some() || self.sound_check.is_listening() {
            return;
        }
        let (open, time, wake) = (self.recorder, self.sound_check_time, waker(ctx));
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let dir = std::env::temp_dir().join(format!("echo-check-{}", new_id()));
            let listen = || -> anyhow::Result<Sound> {
                std::fs::create_dir_all(&dir)?;
                let call = Some(CallSource::System);
                let recorder =
                    open(Config { dir: dir.clone(), call, microphone: Microphone::Default, listener: None })?;
                std::thread::sleep(time);
                let call = recorder.call().is_some_and(|track| track.heard);
                let microphone = recorder.microphone().is_some_and(|track| track.heard);
                recorder.stop()?;
                Ok(Sound::Heard { call, microphone })
            };
            let sound = listen().unwrap_or_else(|error| {
                log::warn!("the look at the sound failed: {error:#}");
                if error.is::<Denied>() { Sound::Denied } else { Sound::Failed(format!("{error:#}")) }
            });
            let _ = std::fs::remove_dir_all(&dir);
            let _ = sender.send(sound);
            wake();
        });
        self.sound_check = SoundCheck::Listening(receiver);
    }

    fn report<T>(&mut self, ctx: &Context, result: anyhow::Result<T>) {
        if let Err(error) = result {
            log::error!("{error:#}");
            self.notify(ctx, format!("{error:#}"));
        }
    }

    fn save_settings(&mut self) {
        if let Some(path) = &self.settings_path
            && let Err(error) = self.settings.save(path)
        {
            log::error!("cannot save settings: {error:#}");
        }
    }

    fn receive_news(&mut self, ctx: &Context) {
        if self.access == Access::Opening(None) {
            self.access = Access::Opening(Some(ctx.input(|input| input.time)));
        }
        while let Some(news) = self.store.news() {
            match news {
                News::Contents { entries, meta, .. } => {
                    (self.entries, self.meta, self.access) = (entries, meta, Access::Open);
                    // A folder that is gone, deleted here or in another program, cannot stay chosen: the list
                    // would be empty and nothing would say why.
                    if self.sidebar.folder.as_ref().is_some_and(|id| self.meta.folder(id).is_none()) {
                        self.sidebar.folder = None;
                    }
                }
                News::Unfinished(calls) => {
                    for call in calls {
                        self.enqueue(call.name.clone(), Source::Call(call));
                    }
                }
                News::Closed(message) => self.access = Access::Closed(message),
                News::Failed(message) => self.notify(ctx, message),
            }
        }
        if let Some(size) = self.counting.as_ref().and_then(|counting| counting.try_recv().ok()) {
            (self.library_size, self.counting) = (Some(size), None);
        }
    }

    fn count_library(&mut self, ctx: &Context) {
        let (sender, receiver) = mpsc::channel();
        let (library, ctx) = (self.library.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(library.size());
            ctx.request_repaint();
        });
        self.counting = Some(receiver);
    }

    /// Asks where the file shall go, and has it written while the window goes on.
    fn export(&mut self, ctx: &Context, id: &str, format: Format) {
        let Some(entry) = self.entry(id).cloned() else { return };
        if format == Format::Summary && entry.summary.is_none() {
            return;
        }
        let Some(path) = (self.save_dialog)(&format.file_name(&entry), format) else { return };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let job = export::Job { entry, format, path, language: self.language };
        let (save, wake) = (self.exporter, waker(ctx));
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(save(&job));
            wake();
        });
        self.exports.push((name, receiver));
    }

    /// Says of every file that is finished that it is there, or why it is not.
    fn follow_exports(&mut self, ctx: &Context) {
        let t = self.t();
        let mut said = Vec::new();
        self.exports.retain(|(name, result)| {
            let result = match result.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the thread that wrote the file has ended")),
            };
            said.push(match result {
                Ok(()) => fill(&t.export_saved, &[("name", name)]),
                Err(error) => {
                    log::error!("{name} was not saved: {error:#}");
                    fill(&t.export_failed, &[("name", name), ("error", &format!("{error:#}"))])
                }
            });
            false
        });
        if !said.is_empty() {
            self.notify(ctx, said.join("\n"));
        }
    }

    fn follow_download(&mut self, ctx: &Context) {
        let Some(download) = &self.download else { return };
        match download.finished() {
            None => ctx.request_repaint_after(Duration::from_millis(250)),
            Some(result) => {
                self.download = None;
                let (model, dir) = &self.model_source;
                let file = dir.join(model.file);
                match result {
                    // Nothing else has changed on this computer, so only the model is looked for again.
                    Ok(()) if file.is_file() => self.tools.model = Some(file),
                    Ok(()) => self.tools = Tools::find(),
                    Err(error) => {
                        log::error!("the model was not downloaded: {error:#}");
                        // Not a message that is gone after a few seconds: a download takes minutes, and nobody
                        // watches it all the time.
                        self.download_problem = Some(format!("{error:#}"));
                    }
                }
                ctx.request_repaint();
            }
        }
    }

    // Transcription

    fn add_files(&mut self, ctx: &Context, files: Vec<PathBuf>) {
        let (good, bad): (Vec<_>, Vec<_>) = files.into_iter().partition(|path| {
            let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            path.is_file() && SUPPORTED_EXTENSIONS.contains(&extension.as_str())
        });
        let t = self.t();
        let n = bad.len().to_string();
        match (&bad[..], good.is_empty()) {
            ([], _) => {}
            ([one], true) => {
                let name = one.file_name().unwrap_or_default().to_string_lossy();
                self.notify(ctx, fill(&t.unsupported_format, &[("name", &name)]));
            }
            (_, true) => {
                let formats = SUPPORTED_EXTENSIONS.join(", ");
                self.notify(ctx, fill(&t.files_not_supported, &[("n", &n), ("formats", &formats)]));
            }
            (_, false) => self.notify(ctx, fill(&t.files_skipped, &[("n", &n)])),
        }
        if good.is_empty() || !self.can_transcribe(ctx) {
            return;
        }
        let mut first = None;
        for path in good {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let id = self.enqueue(name, Source::File(path));
            first.get_or_insert(id);
        }
        if let Some(id) = first {
            self.show_view(View::Session(id));
        }
    }

    /// Whether a recording can be turned into text right now. If not, says what is missing and shows the screen
    /// where it can be had. A job that is started nevertheless would only fail, with the words of a program.
    fn can_transcribe(&mut self, ctx: &Context) -> bool {
        let t = self.t();
        let installed = self.tools.ffmpeg.is_some() && self.tools.whisper.is_some();
        let reason = if self.tools.is_ready() {
            return true;
        } else if self.download.is_some() {
            t.model_on_its_way.clone()
        } else if installed {
            fill(&t.model_needed, &[("mode", &t.mode_media)])
        } else {
            self.missing_tools().unwrap_or_default()
        };
        self.notify(ctx, reason);
        self.show_view(View::Media);
        false
    }

    pub fn missing_tools(&self) -> Option<String> {
        let parts = [
            (self.tools.ffmpeg.is_none(), "ffmpeg"),
            (self.tools.whisper.is_none(), "whisper-cli"),
            (self.tools.model.is_none(), self.t().whisper_model.as_str()),
        ];
        let missing: Vec<&str> = parts.iter().filter(|(missing, _)| *missing).map(|(_, name)| *name).collect();
        (!missing.is_empty()).then(|| fill(&self.t().tools_missing, &[("list", &missing.join(", "))]))
    }

    /// A session that shows up in the interface but is never worked on.
    #[doc(hidden)]
    pub fn add_session_for_test(&mut self, name: &str, source: Source) -> String {
        self.add_session(name.to_owned(), source, Cancel::default())
    }

    fn enqueue(&mut self, name: String, source: Source) -> String {
        let cancel = Cancel::default();
        let id = self.add_session(name, source.clone(), cancel.clone());
        self.queue.add(Job {
            id: id.clone(),
            source,
            options: Options { language: self.settings.language.clone(), use_gpu: self.settings.use_gpu },
            tools: self.tools.clone(),
            library: self.library.clone(),
            cancel,
        });
        id
    }

    fn add_session(&mut self, name: String, source: Source, cancel: Cancel) -> String {
        let id = new_id();
        self.sessions.push(Session {
            id: id.clone(),
            name,
            source,
            status: Status::Queued,
            fraction: 0.0,
            eta: None,
            language: None,
            live: Vec::new(),
            cancel,
            entry: None,
        });
        id
    }

    fn cancel_session(&mut self, id: &str) {
        if let Some(session) = self.session(id) {
            session.cancel.cancel();
        }
        self.sessions.retain(|session| session.id != id);
        self.forget_watched(id);
    }

    /// A file in work is no file in work any more. "Медиа" goes back to showing all of them.
    fn forget_watched(&mut self, id: &str) {
        if self.watched.as_deref() == Some(id) {
            self.watched = None;
        }
    }

    /// Whether the sound or the text of a recording is still being made.
    pub fn is_in_work(&self, entry: &str) -> bool {
        self.sessions.iter().any(|session| session.entry.as_deref() == Some(entry))
    }

    fn receive_events(&mut self) {
        while let Ok((id, event)) = self.queue.events.try_recv() {
            self.on_event(&id, event);
        }
    }

    pub fn on_event(&mut self, id: &str, event: Event) {
        let is_shown = self.shows_session(id);
        // Shown at once. Reading the library again brings everything else up to date.
        if let Event::Written(entry) | Event::Saved(entry) | Event::Done(entry) = &event {
            self.entries.retain(|known| known.id != entry.id);
            self.entries.insert(0, Arc::new(Entry::clone(entry)));
            self.store.reload();
        }
        let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) else {
            // Cancelled a moment ago. A call still has an entry of its own by now.
            self.store.reload();
            return;
        };
        match event {
            Event::Started => {
                session.status = Status::Processing;
                (session.fraction, session.eta) = (0.0, None);
                session.live.clear();
            }
            Event::Fraction { fraction, eta } => (session.fraction, session.eta) = (fraction, eta),
            Event::Language(language) => session.language = Some(language),
            Event::Segments(segments) => session.live.extend(segments),
            Event::Failed(message) => {
                session.status = Status::Failed(message);
                self.store.reload();
            }
            Event::Done(entry) => {
                self.sessions.retain(|session| session.id != id);
                // From now on questions are about the exact text.
                self.studies.get_mut(&entry.id).into_iter().for_each(Study::forget);
                if entry.is_meeting() {
                    self.sum_up_by_itself(&entry);
                }
                // A look at the text that this one has replaced proves nothing: whoever asked for it gets a new one.
                // And a call is looked at without being asked. Quotes are looked for in the text that stays.
                let reading = self.studies.get_mut(&entry.id).and_then(|study| study.analysis.take());
                if reading.is_some_and(|reading| reading.is_busy()) {
                    self.act(Action::Analyze(entry.id.clone()));
                } else if entry.is_meeting() {
                    self.analyze_by_itself(&entry);
                }
                self.forget_watched(id);
                // Whoever was watching the work sees what it has made, among the recordings.
                if is_shown {
                    self.show_view(View::Entry(entry.id));
                }
            }
            Event::Cancelled => {
                self.sessions.retain(|session| session.id != id);
                self.forget_watched(id);
                self.store.reload();
            }
            Event::Written(entry) | Event::Saved(entry) => {
                session.entry = Some(entry.id.clone());
                if entry.segments.is_empty() {
                    return;
                }
                // The text was written down during the call. Nobody has to wait for the exact one, or for the sound.
                let has_summary = self.sum_up_by_itself(&entry) || entry.summary.is_some();
                if is_shown {
                    self.show_view(View::Entry(entry.id));
                    self.tab = if has_summary { Tab::Summary } else { Tab::Text };
                }
            }
        }
    }

    // Recording

    fn start_call(&mut self, ctx: &Context) {
        if self.call.is_some() {
            return;
        }
        let now = jiff::ZonedDateTime::now();
        let name = fill(&self.t().call_name, &[("date", &self.language.file_date(&now))]);
        let source = self.settings.call_app.clone().map_or(CallSource::System, CallSource::App);
        let app = self.settings.call_app.as_deref().map(record::app_name);
        let microphone = match self.settings.microphone.as_deref() {
            None => Microphone::Default,
            Some("") => Microphone::Off,
            Some(name) => Microphone::Named(name.to_owned()),
        };
        let folder_id = self.settings.call_folder.clone().filter(|id| self.meta.folder(id).is_some());
        self.live_rows = Rows::default();
        self.talk = self.begin_talk(ctx, folder_id.as_deref());
        self.hint_authors = ai::Authors::default();
        self.follow_hint_author();
        let listener = self.talk.as_ref().and_then(Talk::listener);
        let (sender, receiver) = mpsc::channel();
        let (library, open) = (self.library.clone(), self.recorder);
        // Opening a headset takes a second, and answering the system's questions much longer.
        std::thread::spawn(move || {
            let start = || {
                let dir = new_recording_dir(&library, &name)?;
                let recording = Recording { app, folder_id, ..Recording::new(dir, name) };
                recording.save_note()?;
                let config = Config { dir: recording.dir.clone(), call: Some(source), microphone, listener };
                match open(config) {
                    Ok(recorder) => Ok((recording, recorder)),
                    Err(error) => {
                        // Nothing has been recorded, so the empty folder is of no use.
                        let _ = std::fs::remove_dir_all(&recording.dir);
                        Err(error)
                    }
                }
            };
            let _ = sender.send(start());
        });
        self.call = Some(Call::Starting(receiver));
        self.show_view(View::Live);
    }

    /// Prepares the text and the hints of a call. `None` if only the sound is wanted.
    fn begin_talk(&self, ctx: &Context, folder: Option<&str>) -> Option<Talk> {
        if !self.settings.live_text || self.tools.live.is_none() || self.tools.model.is_none() {
            return None;
        }
        let setup = talk::Setup {
            options: live::Options { language: self.settings.language.clone(), use_gpu: self.settings.use_gpu },
            connection: ai::connection(&self.settings, Purpose::Hints),
            library: self.library.clone(),
            project: self.meta.project_of(folder).cloned(),
            earlier: talk::earlier(&self.meta, self.entries.iter().map(Arc::as_ref), folder),
        };
        Some(Talk::start(&self.tools, setup, waker(ctx)))
    }

    fn stop_call(&mut self) {
        match self.call.take() {
            Some(Call::Running(recording, recorder)) => {
                /// The last words are still being written down.
                const PATIENCE: Duration = Duration::from_secs(8);
                // The service may have said only by now what its model is called.
                self.follow_hint_author();
                self.live = None;
                let talk = self.talk.take();
                let authors = std::mem::take(&mut self.hint_authors);
                let (sender, receiver) = mpsc::channel();
                let finish = move || drop(sender.send(finish_call(recording, recorder, talk, &authors, PATIENCE)));
                std::thread::spawn(finish);
                self.call = Some(Call::Stopping(receiver));
            }
            other => self.call = other,
        }
    }

    /// Makes the window the control bar of the call: narrow, without the frame of the system, above all other
    /// windows, and where it was left the last time. Or gives the usual window back, exactly as it was.
    fn set_bar(&mut self, ctx: &Context, on: bool) {
        let send = |command| ctx.send_viewport_cmd(command);
        self.wants_bar = false;
        // It is the bar of a running call, and of nothing else.
        if on && self.bar.is_none() && self.live.is_some() {
            let window = ctx.input(|input| input.viewport().clone());
            if window.fullscreen == Some(true) {
                // The system takes a moment for it and would forget everything else that it is told now.
                send(ViewportCommand::Fullscreen(false));
                self.wants_bar = true;
                return;
            }
            let maximized = window.maximized == Some(true);
            if maximized {
                send(ViewportCommand::Maximized(false));
            }
            let size = if maximized { SIZE } else { ctx.content_rect().size() };
            // Places are kept the way the system counts them: the bar may be left on a display where a point of
            // egui is another number of pixels, and the big window has to find its way back from there.
            let per_point = self.units.per_point(ctx);
            let before = Before { size, position: window.outer_rect.map(|window| window.min * per_point), maximized };
            let kept = self.settings.bar.place.map(|[x, y]| pos2(x, y));
            let kept = kept.filter(|place| place.x.is_finite() && place.y.is_finite());
            // Where it was left, unless no display is there any more: one was unplugged since, or the settings
            // have come from another desk.
            let closed = vec2(bar::WIDTH, bar::HEAD);
            let remembered = kept.and_then(|left| self.in_sight(ctx, left, closed));
            if kept.is_some() && remembered.is_none() {
                self.settings.bar.place = None;
                self.save_settings();
            }
            // The first time, and after that, it stands in the corner of the big window: on the same screen.
            let corner = |window: Rect| pos2((window.right() - bar::WIDTH).max(window.left()), window.top());
            let first = || window.outer_rect.map(|window| corner(window) * per_point);
            let home = remembered.or_else(|| first().map(|first| self.in_sight(ctx, first, closed).unwrap_or(first)));
            send(ViewportCommand::Decorations(false));
            send(ViewportCommand::Resizable(false));
            send(ViewportCommand::MinInnerSize(vec2(bar::WIDTH, bar::HEAD)));
            // A closed bar. An open one finds out how high it is when it is drawn, and the window follows.
            send(ViewportCommand::InnerSize(vec2(bar::WIDTH, bar::HEAD)));
            if let Some(home) = home {
                send(ViewportCommand::OuterPosition(home / per_point));
            }
            send(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            let (since, hints) = (ctx.input(|input| input.time), self.hints_to_read());
            self.bar = Some(Bar {
                before,
                height: bar::HEAD,
                has_news: false,
                hints,
                has_warned: false,
                lift: 0.0,
                corner: home,
                since,
                moved: since,
                is_held: false,
                is_put_away: false,
            });
        } else if !on && let Some(bar) = self.bar.take() {
            self.remember_bar(&bar);
            if bar.is_put_away {
                // The usual window is never left where nobody can see it.
                send(ViewportCommand::Visible(true));
            }
            send(ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
            send(ViewportCommand::Decorations(true));
            send(ViewportCommand::Resizable(true));
            send(ViewportCommand::InnerSize(bar.before.size));
            send(ViewportCommand::MinInnerSize(MIN_SIZE));
            if let Some(was) = bar.before.position {
                // Where it was, exactly. Unless no display shows any of that place any more: one was unplugged
                // during the call. Then the window comes up where the bar stands, as far in sight as it fits.
                let size = bar.before.size;
                let is_there = self.in_sight(ctx, was, size).is_some();
                let by_the_bar = || bar.corner.and_then(|corner| self.in_sight(ctx, corner, size));
                let position = if is_there { was } else { by_the_bar().unwrap_or(was) };
                send(ViewportCommand::OuterPosition(position / self.units.per_point(ctx)));
            }
            if bar.before.maximized {
                send(ViewportCommand::Maximized(true));
            }
        }
    }

    /// The next bar stands where this one was left.
    fn remember_bar(&mut self, bar: &Bar) {
        let place = bar.home().filter(|home| home.x.is_finite() && home.y.is_finite()).map(|home| [home.x, home.y]);
        if place.is_some() && place != self.settings.bar.place {
            self.settings.bar.place = place;
            self.save_settings();
        }
    }

    /// Opens the bar or closes it, and the next bar begins the same way.
    fn expand_bar(&mut self, open: bool) {
        if open && let Some(bar) = &mut self.bar {
            // Whoever opens the bar sees the hint that has come.
            bar.has_news = false;
        }
        if self.settings.bar.expanded != open {
            self.settings.bar.expanded = open;
            self.save_settings();
        }
    }

    /// Where a window of this size belongs that was left at `left`, both counted the way the system counts its
    /// screens: there, or as near to it as the whole window can be seen. `None` if it is on no display.
    fn in_sight(&self, ctx: &Context, left: egui::Pos2, size: Vec2) -> Option<egui::Pos2> {
        match (self.displays)() {
            Ok(desktop) => bar::in_sight(left, size, ctx.zoom_factor(), self.units, &desktop.displays),
            // A system that cannot be asked about its displays says nothing against the place.
            Err(_) => Some(left),
        }
    }

    /// Where a bar of this height stands when its head belongs at `home`, both counted the way the system counts
    /// its screens: above the Dock or the taskbar of its display. `None` if it is on no display.
    fn bar_place(&self, ctx: &Context, home: egui::Pos2, height: f32) -> Option<egui::Pos2> {
        match (self.displays)() {
            Ok(desktop) => bar::place(home, height, ctx.zoom_factor(), self.units, &desktop.displays),
            // A system that cannot be asked about its displays. egui tells the size of the one the window is on.
            Err(_) => {
                let (per_point, display) =
                    (self.units.per_point(ctx), ctx.input(|input| input.viewport().monitor_size));
                Some(bar::place_by_egui(home / per_point, vec2(bar::WIDTH, height), display) * per_point)
            }
        }
    }

    /// Makes the window as high as what the bar shows.
    fn fit_bar(&mut self, ctx: &Context, height: f32) {
        let height = height.clamp(bar::HEAD, bar::MAX_HEIGHT);
        let Some(bar) = self.bar.as_mut().filter(|bar| (height - bar.height).abs() >= 0.5) else { return };
        bar.height = height;
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(bar::WIDTH, height)));
        let (Some(corner), Some(home)) = (bar.corner, bar.home()) else { return };
        // A bar that is on no display stays where it stands: its display was unplugged while it was open, and
        // the system has put the window somewhere else in the meantime.
        let (place, lift) = match self.bar_place(ctx, home, height) {
            Some(place) => (place, home.y - place.y),
            None => (corner, 0.0),
        };
        let (now, per_point) = (ctx.input(|input| input.time), self.units.per_point(ctx));
        if let Some(bar) = &mut self.bar {
            (bar.lift, bar.corner, bar.moved) = (lift, Some(place), now);
        }
        // Always said, also when the bar stays where it is. Windows keeps the upper left corner of a window that
        // is told another size. Which corner a Mac keeps is not written down, and the head of the bar must not
        // move away from under the pointer that has just opened it.
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place / per_point));
    }

    /// How many hints of the running call can be seen.
    fn hints_to_read(&self) -> usize {
        self.talk.as_ref().map_or(0, |talk| talk.hints.iter().filter(|hint| hint.is_visible()).count())
    }

    /// What the bar has to notice also while nobody draws it: a hint that has come by itself, a side of the call
    /// that is lost, and where the user has put it.
    fn follow_bar(&mut self, ctx: &Context) {
        if self.bar.is_some() && self.live.is_none() {
            // The call is over, and the bar has nothing left to show.
            self.set_bar(ctx, false);
        }
        if self.bar.is_none() {
            return;
        }
        let (hints, per_point) = (self.hints_to_read(), self.units.per_point(ctx));
        let is_open = self.settings.bar.expanded;
        let tracks = self.live.as_ref().map(|live| [live.call, live.microphone]);
        let is_lost = tracks.is_some_and(|tracks| tracks.iter().flatten().any(|track| track.lost));
        let Some(bar) = &mut self.bar else { return };

        // One more hint in a closed bar has come by itself. Whoever is talking has no hand free for a button, so it
        // opens the bar. A bar that the user has closed stays closed, and a sign says that there is something to read.
        let has_come = hints > bar.hints && !is_open;
        bar.has_news |= has_come;
        bar.hints = hints;
        let opens = has_come && !self.settings.bar.stays_closed;
        // A part of the call is not being recorded any more. That opens every bar.
        let warns = is_lost && !bar.has_warned;
        bar.has_warned = is_lost;

        let (now, window) = ctx.input(|input| (input.time, input.viewport().clone()));
        if let Some(seen) = window.outer_rect.map(|window| window.min * per_point) {
            /// How long a system may take to move a window. Until then it names the old place, and the bar is
            /// where Echo has told it to be: otherwise the next change of its height would send it back there.
            const PATIENCE: f64 = 0.5;
            let is_there = bar.corner.is_none_or(|told| told.distance(seen) < 1.0);
            if bar.is_held && !is_there {
                // In the hand of the user, a bar that is not where Echo has told it to be is where the user has
                // put it: at once, and that is where it belongs. An answer that is being written tells the window
                // its place with every line, and would pull it back from under the pointer.
                (bar.corner, bar.lift) = (Some(seen), 0.0);
            } else if is_there || now - bar.moved > PATIENCE {
                bar.corner = Some(seen);
            }
        }
        // Up to the picture in which the button has come up: that one shows where the bar was let go. A system
        // that keeps the release to itself leaves the bar held until the next click, which costs nothing: a held
        // bar that stands where it was told to is treated like any other.
        bar.is_held &= ctx.input(|input| input.pointer.primary_down());
        if opens || warns {
            self.expand_bar(true);
        }
        if warns {
            // Also when the bar was put away: a call that is not recorded any more is worth more than a screen
            // that shows nothing of Echo. A hint is not.
            self.put_bar_away(ctx, false);
        }
    }

    /// Takes the bar off the screen altogether, or puts it back. The window goes on working without being drawn:
    /// the call, the keys and whatever opens the bar by itself do not need a picture.
    fn put_bar_away(&mut self, ctx: &Context, away: bool) {
        if let Some(bar) = self.bar.as_mut().filter(|bar| bar.is_put_away != away) {
            bar.is_put_away = away;
            ctx.send_viewport_cmd(ViewportCommand::Visible(!away));
        }
    }

    /// The key for the bar: off the screen if it is there, and back if it is not. With the usual window in front,
    /// the bar is what comes.
    fn toggle_bar(&mut self, ctx: &Context) {
        if self.live.is_none() {
            return;
        }
        match self.bar.as_ref().map(|bar| bar.is_put_away) {
            Some(is_away) => self.put_bar_away(ctx, !is_away),
            None => {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                self.set_bar(ctx, true);
            }
        }
    }

    /// Asks the system to keep the window out of a shared screen, or not to. The bar and the big window have a
    /// setting each, and the window is told only when the answer changes.
    fn hide_from_sharing(&mut self, ctx: &Context) {
        let wanted = if self.bar.is_some() { self.hides_bar() } else { self.hides_window() };
        if wanted != self.is_hidden {
            self.is_hidden = wanted;
            ctx.send_viewport_cmd(ViewportCommand::ContentProtected(wanted));
        }
    }

    /// What to press for this, from any program. `None` while the key does nothing: the user has switched the
    /// keys off, or another program holds this one.
    pub fn key_name(&self, key: Key) -> Option<String> {
        self.keys.works(key).then(|| key.name())
    }

    /// Takes the keys of the whole computer when Echo starts, gives them back when the settings say so, and does
    /// what a pressed one asks for.
    fn follow_keys(&mut self, ctx: &Context) {
        let wanted = self.settings.global_keys;
        if wanted != self.keys.is_on() {
            if self.sources.frozen {
                // Not in tests: a key belongs to the whole computer, and another program may be using it.
                self.keys.pretend(wanted);
            } else {
                self.keys.set(wanted, waker(ctx));
            }
        }
        for key in self.keys.take_pressed() {
            let in_call = self.live.is_some();
            match key {
                Key::Hint if self.talk.as_ref().is_some_and(Talk::is_connected) => self.act(Action::HelpFromElsewhere),
                Key::Record => self.act(Action::RecordFromElsewhere),
                Key::Microphone if in_call => self.act(Action::ToggleMicrophone),
                Key::Bar if in_call => self.act(Action::ToggleBar),
                // A dictation begins, or the one that listens ends. During a call it says why it does not.
                Key::Dictation => self.act(Action::Dictation(dictation::screen::Change::Toggle)),
                // Outside a call there is nobody to ask, no microphone to keep silent and no bar.
                Key::Hint | Key::Microphone | Key::Bar => {}
            }
        }
    }

    /// The key for the recording, pressed in another program. It does what the button of the form does, and the
    /// call that it begins shows the bar: the user is somewhere else and has not asked for the big window.
    fn record_from_elsewhere(&mut self, ctx: &Context) {
        match &self.call {
            Some(Call::Running(..)) => self.apply(Action::StopRecording, ctx),
            // It is beginning or ending already: one press is enough.
            Some(Call::Starting(_) | Call::Stopping(_)) => {}
            // The first steps are all that the window shows, and they say what is missing.
            None if !self.settings.setup_done => self.come_forward(ctx),
            None => {
                self.begun_by_key = true;
                self.start_call(ctx);
            }
        }
    }

    /// Brings the big window to the front, wherever it was: it has something to say.
    fn come_forward(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Asks the system about its microphone while that matters, and takes in what it has answered.
    fn follow_microphone(&mut self, ctx: &Context) {
        let (wake, now, in_call) = (wake(ctx), ctx.input(|input| input.time), self.live.is_some());
        if self.was_in_call && !in_call {
            // However the call has ended: what Echo has switched off is switched on.
            self.microphone.end_call(&wake);
            (self.following, self.call_problem) = (Vec::new(), None);
        }
        self.was_in_call = in_call;
        for event in self.microphone.update(now, in_call, &wake) {
            match event {
                microphone::Event::Chosen(id) => self.follow_the_chosen_microphone(&id),
            }
        }
        // The question waits for the big window: the bar has no room for it.
        let is_asked = matches!(self.dialog, Some(Dialog::MicrophoneLeftOff));
        if self.microphone.was_left_off && self.dialog.is_none() && !in_call {
            self.dialog = Some(Dialog::MicrophoneLeftOff);
            ctx.request_repaint();
        } else if is_asked && !self.microphone.was_left_off {
            // Somebody has switched it on in the meantime.
            self.dialog = None;
        }
        if self.microphone.is_watched(in_call) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// Every program has just been given another microphone, and Echo is one of them: the recording goes on with
    /// it, and a form that named a microphone follows the system from here on.
    fn follow_the_chosen_microphone(&mut self, id: &str) {
        let records_it = self.settings.microphone.as_deref() != Some("");
        if let Some(Call::Running(_, recorder)) = &self.call
            && records_it
        {
            // By its name: the system makes it the default a moment after it has said so, and a recorder that
            // asked for "the default" in that moment would open the old one again. A name that the recorder does
            // not find is the default for it, as always.
            let inputs = self.microphone.known.iter().flat_map(|known| &known.inputs);
            let chosen =
                inputs.filter(|input| input.id == id).map(|input| Microphone::Named(input.name.clone())).next();
            self.call_problem = None;
            let answer = recorder.use_microphone(chosen.unwrap_or(Microphone::Default));
            self.following.push((Follow::Microphone, answer));
        }
        if records_it && self.settings.microphone.is_some() {
            self.settings.microphone = None;
            self.save_settings();
        }
    }

    /// The other side of the call is recorded from another app, or from the whole computer. A recording that runs
    /// goes on from there, and the form remembers the choice once the recording has it.
    fn use_call_source(&mut self, chosen: Option<String>) {
        if chosen == self.settings.call_app {
            return;
        }
        if let Some(Call::Running(_, recorder)) = &self.call {
            let source = chosen.clone().map_or(CallSource::System, CallSource::App);
            self.call_problem = None;
            self.following.push((Follow::Source(chosen), recorder.use_call(source)));
        } else {
            // Nothing is being recorded yet, so the form is all there is to change.
            self.settings.call_app = chosen;
            self.save_settings();
        }
    }

    /// Whether the recording is being moved to another device right now: the other side of the call if
    /// `is_source`, else the microphone.
    pub fn is_following(&self, is_source: bool) -> bool {
        self.following.iter().any(|(follow, _)| matches!(follow, Follow::Source(_)) == is_source)
    }

    /// Hears from the recorder whether it could go on with the device it was asked to open.
    fn follow_changes(&mut self, recording: &mut Recording) {
        for (follow, answer) in std::mem::take(&mut self.following) {
            let result = match answer.try_recv() {
                Err(TryRecvError::Empty) => {
                    self.following.push((follow, answer));
                    continue;
                }
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("the recording thread ended")),
            };
            match (result, follow) {
                (Ok(()), Follow::Source(chosen)) => {
                    recording.app = chosen.as_deref().map(record::app_name);
                    self.settings.call_app = chosen;
                    self.save_settings();
                }
                (Ok(()), Follow::Microphone) => {}
                (Err(error), follow) => {
                    // The recording comes first: it goes on with the device it had.
                    log::warn!("the recording stays with its device: {error:#}");
                    self.call_problem = Some((follow, format!("{error:#}")));
                }
            }
        }
    }

    fn ask_in_call(&mut self, kind: talk::Kind) {
        let now = self.live.as_ref().map(|live| live.elapsed).unwrap_or_default();
        if let Some(talk) = &mut self.talk {
            talk.ask(kind, now);
        }
    }

    /// Moves a call along as its devices open and its files close.
    fn follow_call(&mut self, ctx: &Context) {
        const SOON: Duration = Duration::from_millis(50);
        if self.wants_bar && ctx.input(|input| input.viewport().fullscreen != Some(true)) {
            self.set_bar(ctx, self.call.is_some());
        }
        let next = match self.call.take() {
            None => return,
            Some(Call::Starting(receiver)) => match receiver.try_recv() {
                Ok(Ok((recording, recorder))) => {
                    self.sources.error = None;
                    Some(Call::Running(recording, recorder))
                }
                Err(TryRecvError::Empty) => Some(Call::Starting(receiver)),
                failed => {
                    self.sources.is_denied = matches!(&failed, Ok(Err(error)) if error.is::<Denied>());
                    let error = match failed {
                        Ok(Err(error)) => format!("{error:#}"),
                        _ => "the recording thread ended".into(),
                    };
                    log::error!("the recording did not start: {error}");
                    self.sources.error = Some(error);
                    self.talk = None;
                    if std::mem::take(&mut self.begun_by_key) {
                        // Asked for from another program, and it did not begin: the form says why.
                        self.come_forward(ctx);
                    }
                    None
                }
            },
            Some(Call::Stopping(receiver)) => match receiver.try_recv() {
                Err(TryRecvError::Empty) => Some(Call::Stopping(receiver)),
                Err(TryRecvError::Disconnected) => {
                    // The next start finds the recording and finishes it.
                    log::error!("the thread that stops the recording ended");
                    self.notify(ctx, self.t().recording_lost.clone());
                    None
                }
                Ok((recording, result)) => {
                    if let Err(error) = result {
                        log::error!("a track was not closed properly: {error:#}");
                        self.notify(ctx, self.t().recording_lost.clone());
                    }
                    // Even then whatever is on disk is worth saving.
                    let id = self.enqueue(recording.name.clone(), Source::Call(recording));
                    // Whoever was at the call sees what becomes of it. From any other mode nobody is pulled away.
                    if self.mode == Mode::Live {
                        self.show_view(View::Session(id));
                    }
                    None
                }
            },
            Some(Call::Running(mut recording, recorder)) => {
                let live = self.live.get_or_insert_default();
                live.update(&recorder);
                if let Some(talk) = &mut self.talk {
                    let is_visible = ctx.input(|input| input.viewport().visible().unwrap_or(true));
                    let is_watched = is_visible && self.bar.is_none() && self.mode == Mode::Live;
                    talk.update(live.elapsed, self.settings.ai.auto_hints, is_watched);
                }
                self.follow_changes(&mut recording);
                if std::mem::take(&mut self.begun_by_key) {
                    // Begun from another program: the bar, above whatever is in front there.
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    self.set_bar(ctx, true);
                }
                Some(Call::Running(recording, recorder))
            }
        };
        self.call = next;
        if self.call.is_some() {
            ctx.request_repaint_after(SOON);
        }
    }
}

// Language models

impl EchoApp {
    fn follow_models(&mut self, ctx: &Context) {
        let was_ready = matches!(self.ai.state, ai::State::Ready(_));
        self.ai.update();
        let is_ready = matches!(self.ai.state, ai::State::Ready(_));
        if is_ready && !was_ready {
            self.follow_settings(ctx);
        }
        // Somebody comes back from signing in or from starting a program.
        let has_focus = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        let is_broken = matches!(self.ai.state, ai::State::Broken(_));
        if has_focus && !self.had_focus && is_broken && self.settings_section == Some(Section::Ai) {
            self.act(Action::CheckAi(None));
        }
        self.had_focus = has_focus;

        let finished: Vec<(String, Finished)> = self
            .studies
            .iter_mut()
            .flat_map(|(id, study)| study.update().into_iter().map(|done| (id.clone(), done)))
            .collect();
        for (id, done) in finished {
            match done {
                Finished::Summary(summary) => self.save_summary(&id, summary),
                Finished::Note(note) => {
                    self.change_entry(&id, |entry| entry.notes.push(note.clone()));
                    self.store.change(move |library| library.add_note(&id, note).map(drop));
                }
                Finished::Analysis(analysis) => {
                    self.change_entry(&id, |entry| entry.analysis = Some(analysis.clone()));
                    self.store.change(move |library| library.set_analysis(&id, analysis).map(drop));
                }
            }
        }
        // A conversation costs memory, and nobody asks about a recording that is not open.
        let open = self.opened.as_ref();
        self.studies.retain(|id, study| study.is_needed() || Some(id) == open);
    }

    /// A running call goes along with the settings: another service, another model, or none at all.
    fn follow_settings(&mut self, ctx: &Context) {
        self.follow_hint_author();
        let Some(talk) = &mut self.talk else { return };
        let wanted = ai::connection(&self.settings, Purpose::Hints);
        // It may also be the same one that did not work before.
        let is_repaired = !talk.is_connected() && matches!(self.ai.state, ai::State::Ready(_));
        if talk.connection() != wanted.as_ref() || (wanted.is_some() && is_repaired) {
            talk.connect(wanted, waker(ctx));
        }
    }

    /// Keeps up with who writes the hints of the running call, so that each of them can say so once the call is
    /// a recording.
    fn follow_hint_author(&mut self) {
        if self.talk.is_none() {
            return;
        }
        // Before the first sound has arrived the call is at its beginning.
        let since = self.live.as_ref().map_or(0.0, |live| live.elapsed.as_secs_f64());
        let name = ai::author(&self.settings, Purpose::Hints, &self.ai.state);
        self.hint_authors.follow(since, ai::model(&self.settings, Purpose::Hints), name);
    }

    /// Shows a change at once. The store makes it on disk and then reads everything again.
    fn change_entry(&mut self, id: &str, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            change(Arc::make_mut(entry));
        }
    }

    fn save_summary(&mut self, id: &str, summary: Summary) {
        self.change_entry(id, |entry| entry.summary = Some(summary.clone()));
        let id = id.to_owned();
        self.store.change(move |library| library.set_summary(&id, summary).map(drop));
    }

    /// Returns whether there will be a summary.
    fn sum_up_by_itself(&mut self, entry: &Entry) -> bool {
        let wanted = self.settings.ai.auto_summary && ai::service(&self.settings).is_some();
        let sums_up = wanted && entry.summary.is_none() && !entry.segments.is_empty();
        if sums_up {
            self.act(Action::Summarize(entry.id.clone()));
        }
        sums_up
    }

    fn material(&self, id: &str) -> Option<Material> {
        let entry = self.entry(id)?.clone();
        let project = self.meta.project_of(entry.folder_id.as_deref()).cloned();
        Some(Material { entry, library: self.library.clone(), project })
    }

    fn summarize(&mut self, ctx: &Context, id: &str) {
        let connection = ai::connection(&self.settings, Purpose::Summary);
        let (Some(material), Some(connection)) = (self.material(id), connection) else { return };
        let author = ai::author(&self.settings, Purpose::Summary, &self.ai.state);
        let study = self.studies.entry(id.to_owned()).or_default();
        if study.summary.as_ref().is_none_or(|answer| answer.problem.is_some()) {
            study.summarize(material, connection, author, waker(ctx));
        }
    }

    /// A call is analysed without being asked once its exact text is there: when nobody has looked at it yet, and
    /// when the text was written down anew and has lost words that a moment rests on.
    fn analyze_by_itself(&mut self, entry: &Entry) {
        let wanted = self.settings.ai.auto_analysis && ai::service(&self.settings).is_some();
        let is_due = entry.analysis.as_ref().is_none_or(|analysis| analysis.checked(&entry.segments).lost > 0);
        if wanted && is_due && !entry.segments.is_empty() {
            self.act(Action::Analyze(entry.id.clone()));
        }
    }

    /// The model of the summaries reads the recording once more, for the moments that say how it went.
    fn analyze(&mut self, ctx: &Context, id: &str) {
        let connection = ai::connection(&self.settings, Purpose::Summary);
        let (Some(material), Some(connection)) = (self.material(id), connection) else { return };
        let author = ai::author(&self.settings, Purpose::Summary, &self.ai.state);
        let study = self.studies.entry(id.to_owned()).or_default();
        if study.analysis.as_ref().is_none_or(|reading| !reading.is_busy()) {
            study.analysis = Some(crate::analysis::Reading::start(material, connection, author, waker(ctx)));
        }
    }

    fn ask_about(&mut self, ctx: &Context, id: &str, question: String) {
        let connection = ai::connection(&self.settings, Purpose::Answers);
        let (Some(material), Some(connection)) = (self.material(id), connection) else { return };
        let author = ai::author(&self.settings, Purpose::Answers, &self.ai.state);
        let study = self.studies.entry(id.to_owned()).or_default();
        if study.asked.as_ref().is_some_and(|answer| answer.problem.is_some()) {
            // Something may have been repaired since then.
            study.forget();
        }
        study.ask(question, material, connection, author, waker(ctx));
    }
}

/// The icon of the window, for the systems that take it from the running program.
///
/// Not on a Mac: there the bundle has an icon of its own, in the shape that the Dock expects. A picture set from here
/// would take its place for as long as Echo runs, and it is square. An empty icon tells eframe to leave the Dock alone.
pub fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        return egui::IconData::default();
    }
    eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png")).unwrap_or_default()
}

/// How large the window is at first.
pub const SIZE: Vec2 = vec2(1300.0, 750.0);
/// The smallest size at which every screen fits, with the rail and the list of recordings next to it: an open
/// recording then has as much room as it had before there was a rail.
pub const MIN_SIZE: Vec2 = vec2(1083.0, 650.0);

/// Closes the files of a call and keeps what was said and answered. `patience` is for the last words.
fn finish_call(
    mut recording: Recording,
    recorder: Recorder,
    talk: Option<Talk>,
    authors: &ai::Authors,
    patience: Duration,
) -> (Recording, anyhow::Result<()>) {
    recording.duration = Some(recorder.elapsed().as_secs_f64());
    let result = recorder.stop().map(drop);
    if let Some(talk) = talk {
        (recording.segments, recording.notes) = talk.finish(patience);
        // Every hint says who wrote it: the model that wrote hints at its moment of the call.
        for note in &mut recording.notes {
            note.model = authors.at(note.at.unwrap_or_default());
        }
    }
    // If the computer loses power now, the text will still be there.
    if let Err(error) = recording.save_note() {
        log::warn!("cannot keep the text of the call: {error:#}");
    }
    (recording, result)
}

/// Draws the window again when something has arrived on another thread.
fn waker(ctx: &Context) -> impl Fn() + Send + Sync + Clone + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

/// The same for the questions to the sound system.
fn wake(ctx: &Context) -> Wake {
    Arc::new(waker(ctx))
}

/// Where the sound system notes which microphones Echo has switched off: next to the settings, so that the note
/// outlives a crash. A window without settings on disk is a test, whose made-up sound system writes nothing.
fn notes_folder(settings: Option<&std::path::Path>) -> PathBuf {
    settings.and_then(std::path::Path::parent).map_or_else(std::env::temp_dir, std::path::Path::to_owned)
}

impl eframe::App for EchoApp {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.work(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    /// The last moment, whatever has ended Echo: its window, the Dock, or a computer that is being shut down.
    fn on_exit(&mut self) {
        const PATIENCE: Duration = Duration::from_secs(1);
        /// For all files together. A PDF of a long call takes less than a second, a disk on a network a little more.
        const EXPORT_PATIENCE: Duration = Duration::from_secs(3);
        if let Some(bar) = self.bar.take() {
            self.remember_bar(&bar);
        }
        // The microphone of a dictation closes, and its bubble ends with the window.
        self.dictation.quit();
        // curl is stopped. What has arrived stays, and the next download goes on from there.
        self.download = None;
        for session in &self.sessions {
            session.cancel.cancel();
        }
        if let Some(Call::Running(recording, recorder)) = self.call.take() {
            // The next start finds the call and finishes it.
            let _ = finish_call(recording, recorder, self.talk.take(), &self.hint_authors, PATIENCE);
        }
        // Nobody is left to switch it on later.
        self.microphone.switch_on_before_exit();
        // An answer of the chat that is being written is kept as far as it has come.
        self.chat.end(&self.library, PATIENCE);
        // On Windows a program that Echo has started would otherwise go on for hours, with nobody to see it.
        self.queue.end();
        let start = Instant::now();
        while self.queue.is_busy() && start.elapsed() < PATIENCE {
            std::thread::sleep(Duration::from_millis(10));
        }
        // A file that is being written is finished first: the user has asked for it, and it takes a moment.
        let start = Instant::now();
        for (_, written) in self.exports.drain(..) {
            let _ = written.recv_timeout(EXPORT_PATIENCE.saturating_sub(start.elapsed()));
        }
    }

    /// Echo keeps its own settings. egui's memory would bring back half-open menus.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

fn open_store(ctx: &egui::Context, library: &Library) -> Store {
    let ctx = ctx.clone();
    Store::open(library.clone(), move || ctx.request_repaint())
}

fn toggle_tag(library: &Library, entry: &str, tag: String) -> anyhow::Result<()> {
    let mut tags = library.entry(entry)?.tag_ids;
    match tags.iter().position(|known| *known == tag) {
        Some(index) => {
            tags.remove(index);
        }
        None => tags.push(tag),
    }
    library.set_tags(entry, tags).map(drop)
}

/// Takes a full-width strip of the given height.
pub fn strip(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover()).0
}

fn reveal(path: &std::path::Path) {
    let mut run = if cfg!(target_os = "macos") {
        let mut run = std::process::Command::new("open");
        if path.is_file() {
            run.arg("-R");
        }
        run.arg(path);
        run
    } else if cfg!(windows) {
        let mut run = std::process::Command::new("explorer");
        if path.is_file() {
            run.arg("/select,");
        }
        run.arg(path);
        run
    } else {
        let mut run = std::process::Command::new("xdg-open");
        run.arg(if path.is_file() { path.parent().unwrap_or(path) } else { path });
        run
    };
    if let Err(error) = run.spawn() {
        log::warn!("cannot show {}: {error}", path.display());
    }
}

fn open_privacy_settings(ctx: &Context) {
    let page = if cfg!(target_os = "macos") {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    } else {
        "ms-settings:privacy-microphone"
    };
    ctx.open_url(egui::OpenUrl::same_tab(page));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While Echo ran, its icon in the Dock was a square picture instead of the one the bundle has.
    #[test]
    fn the_dock_of_a_mac_keeps_the_icon_of_the_bundle() {
        let icon = window_icon();
        if cfg!(target_os = "macos") {
            assert_eq!(icon, egui::IconData::default(), "an empty icon is how eframe is told to leave the Dock alone");
        } else {
            assert!(icon.width > 0 && icon.rgba.len() == (icon.width * icon.height * 4) as usize);
        }
    }
}
