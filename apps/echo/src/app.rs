//! The state of the window and everything that can happen to it.
//!
//! Screens only draw and collect [`Action`]s. The actions are applied after the frame, in one place, so that no
//! screen has to change data while another part of it is being drawn.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use echo_capture::{CallSource, Config, Microphone, Recorder};
use echo_core::download::{Download, LARGE_TURBO};
use echo_core::library::new_recording_dir;
use echo_core::model::{SUPPORTED_EXTENSIONS, new_id, now_iso};
use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::settings::Settings;
use echo_core::text::{self, SpeakerNames};
use echo_core::tools::{Tools, models_dir};
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Entry, Library, Metadata, Recording, Segment};
use egui::{Rect, Sense, Ui, ViewportCommand, pos2, vec2};

use crate::i18n::{Language, Strings, fill};
use crate::record::{Live, Sources};
use crate::settings_window::Section;
use crate::sidebar::Sidebar;
use crate::theme::colors;
use crate::transcript::Transcript;
use crate::{drop_zone, processing, record, settings_window, sidebar, transcript, widgets};

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Drop,
    Entry(String),
    Session(String),
    Record,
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    Processing,
    Failed(String),
}

/// A call, from the click on "start" until its files are closed.
pub enum Call {
    Starting(Recording, Receiver<anyhow::Result<Recorder>>),
    Running(Recording, Recorder),
    Stopping(Recording, Receiver<anyhow::Result<()>>),
}

pub enum Dialog {
    DeleteEntries(Vec<String>),
    DeleteFolder(String),
    DeleteTag(String),
    CancelSession(String),
    /// The window should close, but work is still going on.
    Quit,
}

pub enum Action {
    Show(View),
    Ask(Dialog),
    PickFiles,
    DownloadModel,
    CancelDownload,
    AddFiles(Vec<PathBuf>),
    Retry(String),
    Transcribe(String),
    Rename(String, String),
    Move(Vec<String>, Option<String>),
    ToggleTag { entry: String, tag: String },
    CreateTag { entry: String, name: String },
    CreateFolder { parent: Option<String>, name: String },
    RenameFolder(String, String),
    Copy(String),
    ExportText(String),
    Reveal(PathBuf),
    StartRecording,
    StopRecording,
    OpenPrivacySettings,
    OpenSettings(Option<Section>),
    SaveSettings,
    SetDark(bool),
    ChooseLibrary,
}

pub struct EchoApp {
    pub settings: Settings,
    settings_path: Option<PathBuf>,
    pub language: Language,
    pub tools: Tools,
    /// The Whisper model on its way.
    pub download: Option<Download>,
    pub library: Library,
    /// Newest first. Shared, because screens hold on to entries with thousands of segments while they draw.
    pub entries: Vec<Arc<Entry>>,
    pub meta: Metadata,
    pub view: View,
    pub sessions: Vec<Session>,
    queue: Queue,
    pub call: Option<Call>,
    /// Levels and time of the running call, refreshed every frame.
    pub live: Option<Live>,
    pub sources: Sources,
    pub sidebar: Sidebar,
    pub transcript: Transcript,
    pub settings_section: Option<Section>,
    pub library_size: u64,
    dialog: Option<Dialog>,
    /// A message at the bottom of the window, with the time it appeared.
    notice: Option<(String, f64)>,
    pub user: String,
    /// The date for "today" and "yesterday". Fixed in tests.
    pub today: Option<jiff::civil::Date>,
    pub actions: Vec<Action>,
    may_quit: bool,
}

impl EchoApp {
    /// `settings_path` is where preferences are saved. `None` keeps them in memory, for tests.
    pub fn new(ctx: &egui::Context, settings_path: Option<PathBuf>, tools: Tools) -> anyhow::Result<Self> {
        let settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        Self::with_settings(ctx, settings, settings_path, tools)
    }

    pub fn with_settings(
        ctx: &egui::Context,
        settings: Settings,
        settings_path: Option<PathBuf>,
        tools: Tools,
    ) -> anyhow::Result<Self> {
        crate::theme::install(ctx);
        if let Some(dark) = settings.dark {
            ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
        }
        let library = Library::open(settings.library_dir())?;
        let repaint = ctx.clone();
        let language = settings.ui_language.as_deref().and_then(Language::from_code).unwrap_or_else(Language::system);
        let mut app = Self {
            language,
            tools,
            download: None,
            entries: library.entries().into_iter().map(Arc::new).collect(),
            meta: library.metadata(),
            view: View::Drop,
            sessions: Vec::new(),
            queue: Queue::new(move || repaint.request_repaint()),
            call: None,
            live: None,
            sources: Sources::default(),
            sidebar: Sidebar::default(),
            transcript: Transcript::default(),
            settings_section: None,
            library_size: 0,
            dialog: None,
            notice: None,
            user: std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default(),
            today: None,
            actions: Vec::new(),
            may_quit: false,
            settings,
            settings_path,
            library,
        };
        // Calls that a crash or a power cut left behind.
        for recording in Recording::unfinished(&app.library) {
            app.enqueue(recording.name.clone(), Source::Call(recording));
        }
        Ok(app)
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

    pub fn act(&mut self, action: Action) {
        self.actions.push(action);
    }

    // One frame

    pub fn show(&mut self, ui: &mut Ui) {
        self.receive_events();
        self.follow_download(ui);
        self.follow_call(ui);
        let palette = colors(ui);
        let area = ui.max_rect();
        let width = self.sidebar.animated_width(ui.ctx());
        let (left, right) = area.split_left_right_at_x(area.left() + width);

        ui.painter().rect_filled(area, 0, palette.canvas);
        ui.painter().rect_filled(left, 0, palette.chrome);
        in_rect(ui, left, "sidebar", |ui| sidebar::show(self, ui));
        self.sidebar.resize_handle(ui, right.left_top(), area.height());
        ui.painter().vline(right.left() + 2.5, area.y_range(), egui::Stroke::new(1.0, palette.border));
        let content = right.with_min_x(right.left() + 3.0);
        in_rect(ui, content, "content", |ui| self.content(ui));

        if self.settings_section.is_some() {
            settings_window::show(self, ui);
        }
        self.show_dialog(ui);
        self.show_notice(ui, content);
        self.accept_dropped_files(ui);
        self.shortcuts(ui);
        self.guard_close(ui);
        for action in std::mem::take(&mut self.actions) {
            self.apply(action, ui);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        match self.view.clone() {
            View::Drop => drop_zone::show(self, ui),
            View::Record => record::show(self, ui),
            View::Session(id) if self.session(&id).is_some() => processing::show(self, ui, &id),
            View::Entry(id) if self.entry(&id).is_some() => transcript::show(self, ui, &id),
            // What was shown is gone, for example deleted.
            _ => self.act(Action::Show(View::Drop)),
        }
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let toggle_sidebar = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Backslash);
        if ui.input_mut(|input| input.consume_shortcut(&toggle_sidebar)) {
            self.sidebar.collapsed = !self.sidebar.collapsed;
        }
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

    pub fn notify(&mut self, ui: &Ui, message: impl Into<String>) {
        self.notice = Some((message.into(), ui.input(|i| i.time)));
    }

    fn show_notice(&mut self, ui: &Ui, content: Rect) {
        const SECONDS: f64 = 6.0;
        let Some((message, since)) = &self.notice else { return };
        let age = ui.input(|i| i.time) - since;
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
                (fill(&t.delete_n_transcriptions, &values), fill(&t.delete_confirm_batch, &values), &t.cancel, &t.delete)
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
            Dialog::Quit if self.call.is_some() => {
                (t.recording.clone(), t.close_warning_detail.clone(), &t.cancel, &t.quit_anyway)
            }
            Dialog::Quit => (
                t.close_warning_title.clone(),
                format!("{} {}", t.close_warning_message, t.close_warning_detail),
                &t.cancel,
                &t.quit_anyway,
            ),
        };
        let Some(confirmed) = widgets::confirm(ui, &title, &text, back, action) else { return };
        let Some(dialog) = self.dialog.take().filter(|_| confirmed) else { return };
        let result = match dialog {
            Dialog::DeleteEntries(ids) => ids.iter().try_for_each(|id| {
                if self.transcript.is_showing(id) {
                    self.transcript = Transcript::default();
                }
                self.library.delete(id)
            }),
            Dialog::DeleteFolder(id) => {
                if self.sidebar.folder.as_ref().is_some_and(|open| self.meta.subtree(&id).contains(open)) {
                    self.sidebar.folder = None;
                }
                self.library.delete_folder(&id)
            }
            Dialog::DeleteTag(id) => {
                self.sidebar.tag = None;
                self.library.delete_tag(&id)
            }
            Dialog::CancelSession(id) => {
                self.cancel_session(&id);
                Ok(())
            }
            Dialog::Quit => {
                self.may_quit = true;
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                Ok(())
            }
        };
        self.sidebar.selected.clear();
        self.report(ui, result);
        self.reload();
    }

    /// Closing the window must not silently end a call or lose half an hour of transcription.
    fn guard_close(&mut self, ui: &Ui) {
        let busy = self.call.is_some() || self.sessions.iter().any(|s| !matches!(s.status, Status::Failed(_)));
        if busy && !self.may_quit && ui.input(|input| input.viewport().close_requested()) {
            ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Quit);
        }
    }

    // Actions

    fn apply(&mut self, action: Action, ui: &Ui) {
        match action {
            Action::Show(view) => {
                if view != self.view {
                    // Leaving a transcript stops its sound, as in the current app.
                    self.transcript = Transcript::default();
                }
                self.view = view;
            }
            Action::Ask(dialog) => self.dialog = Some(dialog),
            Action::PickFiles => {
                let picked = rfd::FileDialog::new().add_filter("Media", &SUPPORTED_EXTENSIONS).pick_files();
                self.add_files(ui, picked.unwrap_or_default());
            }
            Action::DownloadModel => {
                let ctx = ui.ctx().clone();
                self.download = Some(Download::start(&LARGE_TURBO, &models_dir(), move || ctx.request_repaint()));
            }
            Action::CancelDownload => self.download = None,
            Action::AddFiles(files) => self.add_files(ui, files),
            Action::Retry(id) => {
                if let Some(index) = self.sessions.iter().position(|session| session.id == id) {
                    let session = self.sessions.remove(index);
                    let id = self.enqueue(session.name, session.source);
                    self.view = View::Session(id);
                }
            }
            Action::Transcribe(id) => {
                if let Some(entry) = self.entry(&id).cloned() {
                    let id = self.enqueue(entry.file_name.clone(), Source::Entry(Box::new(Entry::clone(&entry))));
                    self.apply(Action::Show(View::Session(id)), ui);
                }
            }
            Action::Rename(id, name) => {
                let result = self.library.rename(&id, &name);
                self.report(ui, result);
                self.reload();
            }
            Action::Move(ids, folder) => {
                let result = ids.iter().try_for_each(|id| self.library.move_to_folder(id, folder.as_deref()).map(drop));
                self.sidebar.selected.clear();
                self.report(ui, result);
                self.reload();
            }
            Action::ToggleTag { entry, tag } => self.toggle_tag(ui, &entry, tag),
            Action::CreateTag { entry, name } => {
                const COLORS: [&str; 8] =
                    ["#ef4444", "#f97316", "#eab308", "#22c55e", "#14b8a6", "#3b82f6", "#8b5cf6", "#ec4899"];
                let color = COLORS[self.meta.tags.len() % COLORS.len()];
                match self.library.create_tag(&name, color) {
                    Ok(tag) => self.toggle_tag(ui, &entry, tag.id),
                    Err(error) => self.report(ui, Err::<(), _>(error)),
                }
            }
            Action::CreateFolder { parent, name } => {
                if let Some(parent) = &parent {
                    self.sidebar.expanded.insert(parent.clone());
                }
                let result = self.library.create_folder(&name, parent.as_deref());
                self.report(ui, result);
                self.reload();
            }
            Action::RenameFolder(id, name) => {
                let result = self.library.rename_folder(&id, &name);
                self.report(ui, result);
                self.reload();
            }
            Action::Copy(id) => {
                if let Some(entry) = self.entry(&id) {
                    ui.ctx().copy_text(text::plain(&entry.segments, Some(self.speaker_names())));
                }
            }
            Action::ExportText(id) => self.export(ui, &id),
            Action::Reveal(path) => reveal(&path),
            Action::StartRecording => self.start_call(),
            Action::StopRecording => self.stop_call(),
            Action::OpenPrivacySettings => open_privacy_settings(ui),
            Action::OpenSettings(section) => {
                if section == Some(Section::Storage) {
                    self.library_size = self.library.size();
                }
                self.settings_section = section;
            }
            Action::SaveSettings => self.save_settings(),
            Action::SetDark(dark) => {
                self.settings.dark = Some(dark);
                ui.ctx().set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
                self.save_settings();
            }
            Action::ChooseLibrary => {
                let picked = rfd::FileDialog::new().set_directory(self.library.root()).pick_folder();
                if let Some(dir) = picked {
                    match Library::open(&dir) {
                        Ok(library) => {
                            self.library = library;
                            self.settings.library_dir = Some(dir);
                            self.save_settings();
                            self.view = View::Drop;
                            self.reload();
                            self.library_size = self.library.size();
                        }
                        Err(error) => self.report(ui, Err::<(), _>(error)),
                    }
                }
            }
        }
    }

    fn report<T>(&mut self, ui: &Ui, result: anyhow::Result<T>) {
        if let Err(error) = result {
            log::error!("{error:#}");
            self.notify(ui, format!("{error:#}"));
        }
    }

    fn save_settings(&mut self) {
        if let Some(path) = &self.settings_path
            && let Err(error) = self.settings.save(path)
        {
            log::error!("cannot save settings: {error:#}");
        }
    }

    pub fn reload(&mut self) {
        self.entries = self.library.entries().into_iter().map(Arc::new).collect();
        self.meta = self.library.metadata();
    }

    fn toggle_tag(&mut self, ui: &Ui, entry: &str, tag: String) {
        let Some(mut tags) = self.entry(entry).map(|entry| entry.tag_ids.clone()) else { return };
        match tags.iter().position(|t| *t == tag) {
            Some(index) => {
                tags.remove(index);
            }
            None => tags.push(tag),
        }
        let result = self.library.set_tags(entry, tags);
        self.report(ui, result);
        self.reload();
    }

    fn export(&mut self, ui: &Ui, id: &str) {
        let Some(entry) = self.entry(id) else { return };
        let names = Some(self.speaker_names());
        let dialog = rfd::FileDialog::new()
            .set_file_name(format!("{}_transcript.txt", entry.base_name()))
            .add_filter("TXT", &["txt"])
            .add_filter("SRT", &["srt"]);
        let Some(path) = dialog.save_file() else { return };
        let is_srt = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("srt"));
        let content =
            if is_srt { text::srt(&entry.segments, names) } else { text::timestamped(&entry.segments, names) };
        let result = std::fs::write(&path, content).map_err(anyhow::Error::from);
        self.report(ui, result);
    }

    fn follow_download(&mut self, ui: &Ui) {
        let Some(download) = &self.download else { return };
        match download.finished() {
            None => ui.ctx().request_repaint_after(Duration::from_millis(250)),
            Some(result) => {
                self.download = None;
                self.tools = Tools::find();
                self.report(ui, result);
            }
        }
    }

    // Transcription

    fn add_files(&mut self, ui: &Ui, files: Vec<PathBuf>) {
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
                self.notify(ui, fill(&t.unsupported_format, &[("name", &name)]));
            }
            (_, true) => {
                let formats = SUPPORTED_EXTENSIONS.join(", ");
                self.notify(ui, fill(&t.files_not_supported, &[("n", &n), ("formats", &formats)]));
            }
            (_, false) => self.notify(ui, fill(&t.files_skipped, &[("n", &n)])),
        }
        let mut first = None;
        for path in good {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let id = self.enqueue(name, Source::File(path));
            first.get_or_insert(id);
        }
        if let Some(id) = first {
            self.apply(Action::Show(View::Session(id)), ui);
        }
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
        });
        id
    }

    fn cancel_session(&mut self, id: &str) {
        if let Some(session) = self.session(id) {
            session.cancel.cancel();
        }
        self.sessions.retain(|session| session.id != id);
        if self.view == View::Session(id.to_owned()) {
            self.view = View::Drop;
        }
    }

    fn receive_events(&mut self) {
        while let Ok((id, event)) = self.queue.events.try_recv() {
            self.on_event(&id, event);
        }
    }

    pub fn on_event(&mut self, id: &str, event: Event) {
        let is_shown = self.view == View::Session(id.to_owned());
        if let Event::Saved(_) = event {
            self.reload();
            return;
        }
        let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) else {
            // Cancelled a moment ago. A call still has an entry of its own by now.
            if matches!(event, Event::Done(_) | Event::Cancelled) {
                self.reload();
            }
            return;
        };
        match event {
            Event::Started => session.status = Status::Processing,
            Event::Fraction { fraction, eta } => (session.fraction, session.eta) = (fraction, eta),
            Event::Language(language) => session.language = Some(language),
            Event::Segments(segments) => session.live.extend(segments),
            Event::Failed(message) => {
                session.status = Status::Failed(message);
                self.reload();
            }
            Event::Done(entry) => {
                self.sessions.retain(|session| session.id != id);
                self.reload();
                if is_shown {
                    self.view = View::Entry(entry.id);
                }
            }
            Event::Cancelled => {
                self.sessions.retain(|session| session.id != id);
                self.reload();
            }
            Event::Saved(_) => {}
        }
    }

    // Recording

    fn start_call(&mut self) {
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
        let prepared = new_recording_dir(&self.library, &name).and_then(|dir| {
            let recording = Recording { dir, name, created_at: now_iso(), app };
            recording.save_note()?;
            Ok(recording)
        });
        let (sender, receiver) = mpsc::channel();
        match prepared {
            Ok(recording) => {
                let config = Config { dir: recording.dir.clone(), call: Some(source), microphone };
                // Opening a Bluetooth headset can take a second. The window must not freeze for it.
                std::thread::spawn(move || sender.send(Recorder::start(config)));
                self.call = Some(Call::Starting(recording, receiver));
            }
            Err(error) => {
                log::error!("cannot prepare a recording: {error:#}");
                self.sources.error = Some(format!("{error:#}"));
            }
        }
        self.view = View::Record;
        self.transcript = Transcript::default();
    }

    fn stop_call(&mut self) {
        match self.call.take() {
            Some(Call::Running(recording, recorder)) => {
                self.live = None;
                let (sender, receiver) = mpsc::channel();
                std::thread::spawn(move || sender.send(recorder.stop().map(drop)));
                self.call = Some(Call::Stopping(recording, receiver));
            }
            other => self.call = other,
        }
    }

    /// Moves a call along as its devices open and its files close.
    fn follow_call(&mut self, ui: &Ui) {
        const SOON: Duration = Duration::from_millis(50);
        let next = match self.call.take() {
            None => return,
            Some(Call::Starting(recording, receiver)) => match receiver.try_recv() {
                Ok(Ok(recorder)) => {
                    self.sources.error = None;
                    Some(Call::Running(recording, recorder))
                }
                Err(TryRecvError::Empty) => Some(Call::Starting(recording, receiver)),
                failed => {
                    let error = match failed {
                        Ok(Err(error)) => format!("{error:#}"),
                        _ => "the recording thread ended".into(),
                    };
                    log::error!("the recording did not start: {error}");
                    self.sources.error = Some(error);
                    // Nothing has been recorded, so the empty folder is of no use.
                    let _ = std::fs::remove_dir_all(&recording.dir);
                    None
                }
            },
            Some(Call::Stopping(recording, receiver)) => match receiver.try_recv() {
                Err(TryRecvError::Empty) => Some(Call::Stopping(recording, receiver)),
                result => {
                    if !matches!(result, Ok(Ok(()))) {
                        log::error!("a track was not closed properly: {result:?}");
                        self.notify(ui, self.t().recording_lost.clone());
                    }
                    // Even then whatever is on disk is worth saving.
                    let id = self.enqueue(recording.name.clone(), Source::Call(recording));
                    if self.view == View::Record {
                        self.view = View::Session(id);
                    }
                    None
                }
            },
            Some(Call::Running(recording, recorder)) => {
                self.live.get_or_insert_default().update(&recorder);
                Some(Call::Running(recording, recorder))
            }
        };
        self.call = next;
        if self.call.is_some() {
            ui.ctx().request_repaint_after(SOON);
        }
    }
}

impl eframe::App for EchoApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    /// Echo keeps its own settings. egui's memory would bring back half-open menus.
    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// Draws a part of the window that may not paint outside its place.
fn in_rect(ui: &mut Ui, rect: Rect, id: &str, content: impl FnOnce(&mut Ui)) {
    widgets::inside(ui, rect, id, |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        content(ui);
    });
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

fn open_privacy_settings(ui: &Ui) {
    let page = if cfg!(target_os = "macos") {
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
    } else {
        "ms-settings:privacy-microphone"
    };
    ui.ctx().open_url(egui::OpenUrl::same_tab(page));
}
