//! What a language model does for a finished recording: it sums it up, and answers questions about it.

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, prompts};
use echo_core::documents::Project;
use echo_core::model::{Folder, now_iso};
use echo_core::text::{self, SpeakerNames};
use echo_core::{Entry, Library, Note, Summary};
use egui::{Align2, Key, Rect, ScrollArea, Ui, Vec2, pos2, vec2};

use crate::ai::{self, Purpose};
use crate::app::{Action, EchoApp, strip};
use crate::i18n::{Strings, fill};
use crate::markdown::{self, Click};
use crate::model_button::{self, ModelButton};
use crate::settings_window::Section;
use crate::talk::{background, background_room};
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, icon, icon_button, line, paint, paragraph, row_icon_button};

/// The parts of a finished recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Text,
    Summary,
    Questions,
    /// How the call went: see `analysis.rs`.
    Analysis,
}

/// The work on one recording. It goes on when another one is opened.
#[derive(Default)]
pub struct Study {
    pub summary: Option<Answer>,
    /// Remembers the recording and the questions, so a second question needs no explanation.
    assistant: Option<Assistant>,
    /// What the assistant is connected to. `None` if it has to be replaced before the next question.
    connection: Option<Connection>,
    pub asked: Option<Answer>,
    /// Typed, but not sent yet.
    pub question: String,
    /// A model is looking for the moments that say how the recording went: see `analysis.rs`.
    pub analysis: Option<crate::analysis::Reading>,
}

/// An answer on its way.
#[derive(Default)]
pub struct Answer {
    /// The assistant of a summary. Questions share one.
    assistant: Option<Assistant>,
    id: u64,
    pub question: String,
    pub text: String,
    /// Who writes it, for people.
    author: String,
    /// Which part of a long recording is being read, and of how many.
    pub reading: Option<(usize, usize)>,
    pub problem: Option<Problem>,
}

/// What an answer has turned into.
pub enum Finished {
    Summary(Summary),
    Note(Note),
    Analysis(echo_core::analysis::Analysis),
}

/// Everything a model needs to know about a recording.
pub struct Material {
    pub entry: std::sync::Arc<Entry>,
    pub library: Library,
    pub project: Option<Folder>,
}

/// How much of a project a model is told before it reads the recording.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Telling {
    /// Everything, as far as it fits: a question may be about any of it.
    Whole,
    /// What helps to understand what was said.
    Digest,
}

impl Material {
    pub(crate) fn role(self, connection: Connection, instructions: &'static str, telling: Telling) -> Role {
        /// For the passages of a digest.
        const PASSAGES: usize = 8_000;
        let room = background_room(&connection);
        let background = Box::new(move || {
            let project = self.project.and_then(|folder| Project::open(&self.library, &folder, |_, _| {}).ok());
            let names = Some(SpeakerNames { me: "Me", others: "Others" });
            let said = text::timestamped(&self.entry.segments, names);
            let project = match (project, telling) {
                (Some(project), Telling::Digest) => project.digest(&said, PASSAGES),
                (project, _) => background(project.as_ref(), &[], room),
            };
            format!(
                "{project}\n# Recording: {}, {}\n\n{said}\n",
                self.entry.base_name(),
                self.entry.created_at.get(..10).unwrap_or_default(),
            )
        });
        // Somebody waits for all of this. With more thinking a summary takes twice as long, its first word comes
        // after seven seconds in the place of two, and it says the same.
        Role { connection, instructions, background, effort: Effort::Low }
    }
}

impl Study {
    pub fn summarize(
        &mut self,
        material: Material,
        connection: Connection,
        author: String,
        wake: impl Fn() + Send + 'static,
    ) {
        let mut assistant = Assistant::new(material.role(connection, prompts::SUMMARY, Telling::Digest), wake);
        let id = assistant.ask(String::new(), prompts::SUMMARIZE.to_owned());
        self.summary = Some(Answer { assistant: Some(assistant), id, author, ..Answer::default() });
    }

    pub fn ask(
        &mut self,
        question: String,
        material: Material,
        connection: Connection,
        author: String,
        wake: impl Fn() + Send + 'static,
    ) {
        if self.connection.as_ref() != Some(&connection) {
            (self.assistant, self.connection) = (None, Some(connection.clone()));
        }
        let open = || Assistant::new(material.role(connection, prompts::ASK, Telling::Whole), wake);
        let assistant = self.assistant.get_or_insert_with(open);
        let id = assistant.ask(String::new(), question.clone());
        self.asked = Some(Answer { id, question, author, ..Answer::default() });
    }

    #[doc(hidden)]
    pub fn for_test(summary: Answer) -> Self {
        Self { summary: Some(summary), ..Self::default() }
    }

    /// The text or the connection has changed, so the next question begins a new conversation. An answer that is being
    /// written may finish.
    pub fn forget(&mut self) {
        self.connection = None;
    }

    pub fn is_busy(&self) -> bool {
        self.is_answering()
            || self.summary.as_ref().is_some_and(|summary| summary.problem.is_none())
            || self.analysis.as_ref().is_some_and(crate::analysis::Reading::is_busy)
    }

    pub fn is_answering(&self) -> bool {
        self.asked.as_ref().is_some_and(|answer| answer.problem.is_none())
    }

    /// Whether there is anything here that would be missed.
    pub fn is_needed(&self) -> bool {
        self.is_busy() || !self.question.trim().is_empty()
    }

    /// Takes in what has arrived, and returns what is complete.
    pub fn update(&mut self) -> Vec<Finished> {
        let mut finished = Vec::new();
        if let Some(answer) = &mut self.summary {
            let events: Vec<Event> =
                std::iter::from_fn(|| answer.assistant.as_ref().and_then(Assistant::event)).collect();
            if events.into_iter().any(|event| answer.receive(event)) {
                let (text, model) = (answer.text.trim().to_owned(), std::mem::take(&mut answer.author));
                finished.push(Finished::Summary(Summary { text, model, created_at: now_iso() }));
                self.summary = None;
            }
        }
        if let Some(assistant) = &self.assistant {
            let events: Vec<Event> = std::iter::from_fn(|| assistant.event()).collect();
            for event in events {
                if let Some(answer) = &mut self.asked
                    && answer.receive(event)
                {
                    let model = Some(std::mem::take(&mut answer.author)).filter(|author| !author.is_empty());
                    let (question, answer) = (std::mem::take(&mut answer.question), answer.text.trim().to_owned());
                    finished.push(Finished::Note(Note { question, answer, at: None, model }));
                    self.asked = None;
                }
            }
        }
        // The moments of an analysis, see `analysis.rs`.
        if let Some(analysis) = self.analysis.as_mut().and_then(crate::analysis::Reading::update) {
            finished.push(Finished::Analysis(analysis));
            self.analysis = None;
        }
        finished
    }
}

impl Answer {
    /// Returns `true` when the answer is complete.
    fn receive(&mut self, event: Event) -> bool {
        match event {
            Event::Reading(id, part, all) if id == self.id => self.reading = Some((part, all)),
            Event::Text(id, text) if id == self.id => self.text += &text,
            Event::Done(id) if id == self.id => {
                if !self.text.trim().is_empty() {
                    return true;
                }
                self.problem = Some(Problem::Empty);
            }
            Event::Failed(id, problem) if id == self.id => self.problem = Some(problem),
            _ => {}
        }
        false
    }

    #[doc(hidden)]
    pub fn for_test(question: &str, text: &str, problem: Option<Problem>) -> Self {
        Self { question: question.into(), text: text.into(), problem, ..Self::default() }
    }
}

const PAD: f32 = 28.0;
/// Longer lines are hard to read.
const WIDEST: f32 = 760.0;

/// Shows a text and lets its moments be played.
fn text(ui: &mut Ui, entry: &Entry, text: &str, is_summary: bool, actions: &mut Vec<Action>) {
    match markdown::show(ui, text, 15.0) {
        Some(Click::Time(seconds)) => actions.push(Action::Play(seconds)),
        Some(Click::Task(line)) if is_summary => {
            let summary = entry.summary.clone().map(|old| Summary { text: markdown::toggle_task(text, line), ..old });
            actions.extend(summary.map(|summary| Action::SaveSummary(entry.id.clone(), summary)));
        }
        _ => {}
    }
}

/// A column that is not too wide.
fn column(ui: &mut Ui, id: &str, bottom: bool, content: impl FnOnce(&mut Ui)) {
    let area = ui.max_rect();
    ScrollArea::vertical().id_salt(id).stick_to_bottom(bottom).auto_shrink(false).show(ui, |ui| {
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            ui.vertical(|ui| {
                ui.set_width((area.width() - 2.0 * PAD).min(WIDEST));
                content(ui);
            });
        });
        ui.add_space(24.0);
    });
}

pub fn summary(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let palette = colors(ui);
    let service = ai::service(&app.settings);
    let mut actions = Vec::new();
    let writing = app.studies.get(&entry.id).and_then(|study| study.summary.as_ref());
    let failed = writing.and_then(|answer| answer.problem.as_ref());
    match (writing.filter(|_| failed.is_none()), &entry.summary) {
        (None, None) if failed.is_some() => {
            failure(ui, failed.map(|problem| (problem, ai::explain(problem, service, t))), &entry.id, t, &mut actions);
        }
        (Some(answer), _) => column(ui, "summary", false, |ui| {
            let row = strip(ui, 36.0);
            widgets::spinner(ui, pos2(row.left() + 8.0, row.top() + 10.0), 15.0, palette.secondary);
            let label = match answer.reading {
                Some((part, all)) if answer.text.is_empty() => {
                    fill(&t.reading_part, &[("n", &part.to_string()), ("all", &all.to_string())])
                }
                _ => t.writing_summary.clone(),
            };
            let label = line(ui, &label, font(13.0, Weight::Medium), palette.secondary, row.width() - 40.0);
            paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(row.left() + 24.0, row.top() + 10.0));
            text(ui, entry, answer.text.trim(), false, &mut actions);
        }),
        (None, Some(summary)) => column(ui, "summary", false, |ui| {
            if let Some(problem) = failed {
                // The old one is still there, only no new one.
                let problem = ai::explain(problem, service, t);
                let width = ui.available_width();
                let words = paragraph(ui, &problem, font(13.0, Weight::Regular), palette.destructive_text, width, 19.0);
                let row = strip(ui, words.size().y + 14.0);
                let place = paint(ui.painter(), words, Align2::LEFT_TOP, row.min);
                widgets::read_aloud(ui, place, "summary problem", &problem);
            }
            text(ui, entry, &summary.text, true, &mut actions);
            ui.add_space(20.0);
            let written = summary.created_at.parse::<jiff::Timestamp>().ok();
            let written =
                written.map(|time| app.language.date(time.to_zoned_datetime(jiff::tz::TimeZone::system()).date()));
            let by = [Some(summary.model.clone()), written].into_iter().flatten().collect::<Vec<_>>().join(", ");
            let row = strip(ui, 18.0);
            let by = line(ui, &by, font(12.0, Weight::Regular), palette.secondary, row.width());
            paint(ui.painter(), by, Align2::LEFT_CENTER, row.left_center());
        }),
        (None, None) => {
            let area = ui.max_rect();
            let bottom = crate::drop_zone::message(ui, area, &t.summary_title, &t.summary_hint);
            let button = Rect::from_center_size(pos2(area.center().x, bottom + 38.0), vec2(200.0, 36.0));
            let connected = service.is_some();
            let label = if connected { &t.make_summary } else { &t.connect_ai };
            if Button::new(label, ButtonKind::Primary).icon(icons::SPARKLE).show_in(ui, button).clicked() {
                let settings = Action::OpenSettings(Some(Section::Ai));
                actions.push(if connected { Action::Summarize(entry.id.clone()) } else { settings });
            }
        }
    }
    app.actions.append(&mut actions);
}

/// Says what went wrong, and what can be done about it.
fn failure(ui: &Ui, failed: Option<(&Problem, String)>, entry: &str, t: &Strings, actions: &mut Vec<Action>) {
    let Some((problem, text)) = failed else { return };
    let palette = colors(ui);
    let area = ui.max_rect();
    let center = area.center();
    icon(ui.painter(), center - vec2(0.0, 66.0), icons::WARNING_CIRCLE, 30.0, IconStyle::Light, palette.secondary);
    let width = (area.width() - 48.0).min(440.0);
    let words = widgets::centered(ui, &text, font(14.0, Weight::Regular), palette.foreground, width, 21.0);
    let place = paint(ui.painter(), words, Align2::CENTER_TOP, center - vec2(0.0, 36.0));
    widgets::read_aloud(ui, place, "failure", &text);
    let text = place;
    let is_connection =
        !matches!(problem, Problem::Said(_) | Problem::Ended | Problem::Empty | Problem::Unreachable(_));
    let shift = if is_connection { 81.0 } else { 0.0 };
    let button = |x: f32| Rect::from_center_size(pos2(x, text.bottom() + 34.0), vec2(150.0, 34.0));
    if is_connection && Button::new(&t.settings, ButtonKind::Outline).show_in(ui, button(center.x - shift)).clicked() {
        actions.push(Action::OpenSettings(Some(Section::Ai)));
    }
    // Always there, because nobody can see from here that the connection has been repaired.
    if Button::new(&t.try_again, ButtonKind::Outline).show_in(ui, button(center.x + shift)).clicked() {
        actions.push(Action::Summarize(entry.to_owned()));
    }
}

pub fn questions(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let service = ai::service(&app.settings);
    let mut actions = Vec::new();
    let asked = app.studies.get(&entry.id).and_then(|study| study.asked.as_ref());
    if entry.notes.is_empty() && asked.is_none() {
        nothing_asked(ui, entry, service.is_some(), t, &mut actions);
        app.actions.append(&mut actions);
        return;
    }
    column(ui, "questions", true, |ui| {
        for (index, note) in entry.notes.iter().enumerate() {
            let question = if note.question.is_empty() { &t.what_to_say } else { &note.question };
            if heading(ui, question, (note.at, note.model.as_deref()), index, t, &mut actions) {
                actions.push(Action::DeleteNote(entry.id.clone(), note.clone()));
            }
            ui.push_id(("note", index), |ui| text(ui, entry, &note.answer, false, &mut actions));
            ui.add_space(26.0);
        }
        if let Some(answer) = asked {
            heading(ui, &answer.question, (None, None), usize::MAX, t, &mut actions);
            text(ui, entry, answer.text.trim(), false, &mut actions);
            match &answer.problem {
                Some(problem) => {
                    let palette = colors(ui);
                    let problem = ai::explain(problem, service, t);
                    let width = ui.available_width();
                    let text =
                        paragraph(ui, &problem, font(13.0, Weight::Regular), palette.destructive_text, width, 19.0);
                    let row = strip(ui, text.size().y + 42.0);
                    let place = paint(ui.painter(), text, Align2::LEFT_TOP, row.min);
                    widgets::read_aloud(ui, place, "answer problem", &problem);
                    let button = Rect::from_min_size(pos2(row.left(), row.bottom() - 32.0), vec2(120.0, 28.0));
                    if Button::new(&t.try_again, ButtonKind::Outline).small().show_in(ui, button).clicked() {
                        actions.push(Action::AskAbout(entry.id.clone(), answer.question.clone()));
                    }
                }
                None => {
                    let row = strip(ui, 26.0);
                    widgets::waiting_dots(ui, pos2(row.left() + 3.0, row.center().y + 2.0));
                }
            }
        }
    });
    app.actions.append(&mut actions);
}

/// The question above an answer, and under it, quietly, when in the call the hint was given and who wrote the
/// answer. Returns `true` when it should be deleted.
fn heading(
    ui: &mut Ui,
    question: &str,
    (at, author): (Option<f64>, Option<&str>),
    index: usize,
    t: &Strings,
    actions: &mut Vec<Action>,
) -> bool {
    let palette = colors(ui);
    let width = ui.available_width() - 36.0;
    let question = paragraph(ui, question, font(15.0, Weight::Semibold), palette.foreground, width, 22.0);
    let row = strip(ui, question.size().y + 4.0);
    paint(ui.painter(), question, Align2::LEFT_TOP, row.min);
    let hovered = ui.rect_contains_pointer(row.expand2(vec2(0.0, 6.0)));
    let place = Rect::from_center_size(pos2(row.right() - 11.0, row.top() + 11.0), Vec2::splat(22.0));
    let delete = index != usize::MAX
        && hovered
        && row_icon_button(ui, place, &index.to_string(), icons::TRASH, 13.0, &t.delete).clicked();
    if at.is_some() || author.is_some() {
        let row = strip(ui, 20.0);
        let mut left = row.left();
        if let Some(at) = at {
            let label = fill(&t.hint_at, &[("time", &text::timestamp(at))]);
            let label = line(ui, &label, mono(12.0, Weight::Regular), palette.secondary, width);
            let place = paint(ui.painter(), label, Align2::LEFT_CENTER, row.left_center());
            if widgets::clickable(ui, place.expand(3.0), ("hint time", index), &t.play).clicked() {
                actions.push(Action::Play(at));
            }
            left = place.right() + 10.0;
        }
        if let Some(author) = author {
            let words = line(ui, author, font(12.0, Weight::Regular), palette.secondary, row.right() - left);
            let place = paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(left, row.center().y));
            // Painted, like the question: whoever listens to the screen hears who has answered.
            widgets::read_aloud(ui, place, ("author", index), author);
        }
    }
    ui.add_space(4.0);
    delete
}

fn nothing_asked(ui: &mut Ui, entry: &Entry, connected: bool, t: &Strings, actions: &mut Vec<Action>) {
    let area = ui.max_rect();
    let bottom = crate::drop_zone::message(ui, area, &t.questions_title, &t.questions_hint);
    let center = area.center().x;
    if !connected {
        let button = Rect::from_center_size(pos2(center, bottom + 38.0), vec2(170.0, 36.0));
        if Button::new(&t.connect_ai, ButtonKind::Primary).icon(icons::SPARKLE).show_in(ui, button).clicked() {
            actions.push(Action::OpenSettings(Some(Section::Ai)));
        }
        return;
    }
    let palette = colors(ui);
    let mut top = bottom + 26.0;
    for question in [&t.suggest_tasks, &t.suggest_open, &t.suggest_letter] {
        let label = line(ui, question, font(14.0, Weight::Medium), palette.foreground, 320.0);
        let place = Rect::from_center_size(pos2(center, top + 17.0), vec2(label.size().x + 32.0, 34.0));
        let response = widgets::clickable(ui, place, ("suggestion", question), question);
        let hover = widgets::feedback(ui, &response).hover;
        let fill = widgets::blend(palette.card, palette.highlight, hover);
        ui.painter().rect_filled(place, radius::LG, fill);
        paint(ui.painter(), label, Align2::CENTER_CENTER, place.center());
        if response.clicked() {
            actions.push(Action::AskAbout(entry.id.clone(), question.clone()));
        }
        top += 42.0;
    }
}

/// The field for a question, at the bottom of the tab.
pub fn ask_field(app: &mut EchoApp, ui: &mut Ui, area: Rect, entry: &Entry) {
    let t = app.t();
    let connected = ai::service(&app.settings).is_some();
    let send = Rect::from_center_size(pos2(area.right() - 16.0, area.center().y), Vec2::splat(30.0));
    if !connected {
        return;
    }
    // The model that answers stands before the field, and is chosen there. A third of the row is its limit.
    let model = ModelButton::new(app, ui, Purpose::Answers, (area.width() * 0.33).min(220.0)).opens_upwards();
    let place = Rect::from_min_size(pos2(area.left(), area.center().y - 14.0), vec2(model.width, model_button::HEIGHT));
    model.show(app, ui, place);
    let field = Rect::from_min_max(
        pos2(place.right() + 8.0, area.center().y - 17.0),
        pos2(send.left() - 6.0, area.center().y + 17.0),
    );
    let study = app.studies.entry(entry.id.clone()).or_default();
    let typed = widgets::input(ui, field, "question", &mut study.question, &t.ask_about_recording);
    let enter = typed.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    let clicked = icon_button(ui, send, icons::PAPER_PLANE_RIGHT, 16.0, &t.send).clicked();
    // One after the other. What is typed in the meantime waits in the field.
    if (enter || clicked) && !study.question.trim().is_empty() && !study.is_answering() {
        let question = std::mem::take(&mut study.question).trim().to_owned();
        app.act(Action::AskAbout(entry.id.clone(), question));
        typed.request_focus();
    }
}
