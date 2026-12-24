//! "Разбор": how a call went.
//!
//! No number without its evidence. What can be counted from the two tracks is counted here, without a model. A model
//! only points at moments, each with a quote, and a quote that is not in the text takes its moment along. The score
//! is the sum of what was found and counted, and the screen shows what it is made of. All of it is about what was
//! said and done in the call, never about what somebody is like, and nothing is guessed from a voice.

use std::ops::Range;
use std::sync::Arc;

use echo_ai::chat::{Connection, Problem};
use echo_ai::{Assistant, Event, prompts};
use echo_core::analysis::{self, Analysis, Checked, Kind, Level, Line, Moment, Monologue, Numbers, Of, Score};
use echo_core::model::{Folder, Segment, Speaker, now_iso};
use echo_core::queue::Source;
use echo_core::text::{self, SpeakerNames};
use echo_core::{Entry, Library};
use egui::{Align2, Color32, CursorIcon, Galley, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::ai;
use crate::app::{Action, EchoApp, Status, strip};
use crate::i18n::{Language, Strings, fill};
use crate::settings_window::Section;
use crate::study::{Material, Telling};
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, icon, line, paint, paragraph};

// The work of a model

/// Why a model has found nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// The service or its program, as the settings would say it.
    Model(Problem),
    /// The model has answered, and nothing of its answer was a moment, or the dash that says "there is none".
    /// Nobody may read that as a calm call.
    Unreadable,
}

/// A model reads a recording and points at its moments. They arrive line by line, and each is looked for in the text.
pub struct Reading {
    /// The recording as it was when the reading began: the quotes are looked for in these lines.
    entry: Arc<Entry>,
    library: Library,
    /// Told with a recording that the model takes in whole, and not with its parts.
    project: Option<Folder>,
    is_whole: bool,
    connection: Connection,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The lines that the model is given at a time. A recording that is too long for it is read in parts: notes
    /// about a part, which is what a summary is made from, would have none of the words that a quote needs.
    parts: Vec<Range<usize>>,
    part: usize,
    assistant: Option<Assistant>,
    id: u64,
    /// The answer about this part as far as it has arrived, how much of it was read, and how many of its lines
    /// have named a moment.
    said: String,
    read: usize,
    named: usize,
    /// The moments that were found so far, in the order of the call.
    pub moments: Vec<Moment>,
    /// How many were named whose words are not in the text.
    unfound: usize,
    author: String,
    pub problem: Option<Trouble>,
}

/// The lines of a recording in the parts that a model with this much room is given, and whether it takes the
/// recording whole, with what belongs to it from the project. Lines that only fit without the project are one part,
/// and are told without it: with it they would be more than the model holds, and it would be given notes.
fn parts_of(segments: &[Segment], room: usize) -> (Vec<Range<usize>>, bool) {
    /// What comes on top of the lines of a whole recording: the instructions and the digest of a project.
    const BESIDES: usize = 16_000;
    /// A line as the model reads it has its moment and its speaker before the words.
    const AROUND: usize = 24;
    let size = |line: &Segment| line.text.len() + AROUND;
    // As much as an assistant tells at once. Beyond its whole room it would make notes instead.
    let most = room * 2 / 3;
    let is_whole = segments.iter().map(size).sum::<usize>() + BESIDES <= most;
    // A part is told without the project, so that its room is for the lines. What fits is never cut.
    let limit = if is_whole { usize::MAX } else { most.saturating_sub(1_000).max(2_000) };
    let mut parts = Vec::new();
    let (mut from, mut taken) = (0, 0);
    for (index, line) in segments.iter().enumerate() {
        if taken + size(line) > limit && index > from {
            parts.push(from..index);
            (from, taken) = (index, 0);
        }
        taken += size(line);
    }
    parts.push(from..segments.len());
    (parts, is_whole)
}

impl Reading {
    pub fn start(
        material: Material,
        connection: Connection,
        author: String,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let Material { entry, library, project } = material;
        let (parts, is_whole) = parts_of(&entry.segments, connection.room());
        let mut reading = Self {
            entry,
            library,
            project,
            is_whole,
            connection,
            wake: Arc::new(wake),
            parts,
            part: 0,
            assistant: None,
            id: 0,
            said: String::new(),
            read: 0,
            named: 0,
            moments: Vec::new(),
            unfound: 0,
            author,
            problem: None,
        };
        reading.ask();
        reading
    }

    /// Asks about the part whose turn it is, in a conversation of its own.
    fn ask(&mut self) {
        let entry = match self.parts.len() {
            1 => self.entry.clone(),
            _ => {
                let lines = self.entry.segments[self.parts[self.part].clone()].to_vec();
                Arc::new(Entry { segments: lines, ..Entry::clone(&self.entry) })
            }
        };
        let project = self.project.clone().filter(|_| self.is_whole);
        let material = Material { entry, library: self.library.clone(), project };
        let wake = self.wake.clone();
        let role = material.role(self.connection.clone(), prompts::ANALYSIS, Telling::Digest);
        let mut assistant = Assistant::new(role, move || wake());
        self.id = assistant.ask(String::new(), prompts::analyze(self.entry.detected_language.as_deref()));
        self.assistant = Some(assistant);
        (self.said, self.read, self.named) = (String::new(), 0, 0);
    }

    /// A model is at work. One that has failed is not.
    pub fn is_busy(&self) -> bool {
        self.problem.is_none()
    }

    /// Which part of a long recording is being read, and of how many.
    pub fn part(&self) -> Option<(usize, usize)> {
        (self.parts.len() > 1).then_some((self.part + 1, self.parts.len()))
    }

    /// Takes in what has arrived, and returns the analysis once the last part is read.
    pub fn update(&mut self) -> Option<Analysis> {
        let events: Vec<Event> = std::iter::from_fn(|| self.assistant.as_ref().and_then(Assistant::event)).collect();
        for event in events {
            match event {
                Event::Text(id, text) if id == self.id => {
                    self.said += &text;
                    self.read_lines(false);
                }
                Event::Done(id) if id == self.id => {
                    self.read_lines(true);
                    if let Some(trouble) = self.trouble() {
                        return self.fail(trouble);
                    }
                    self.part += 1;
                    if self.part == self.parts.len() {
                        self.assistant = None;
                        return Some(Analysis {
                            moments: std::mem::take(&mut self.moments),
                            model: std::mem::take(&mut self.author),
                            created_at: now_iso(),
                            unfound: self.unfound,
                        });
                    }
                    self.ask();
                }
                Event::Failed(id, problem) if id == self.id => return self.fail(Trouble::Model(problem)),
                _ => {}
            }
        }
        None
    }

    fn fail(&mut self, trouble: Trouble) -> Option<Analysis> {
        (self.problem, self.assistant) = (Some(trouble), None);
        None
    }

    /// Reads the lines that are complete by now.
    fn read_lines(&mut self, to_the_end: bool) {
        while let Some(line) = next_line(&self.said[self.read..], to_the_end) {
            let line = line.to_owned();
            self.read += line.len();
            match analysis::take(&mut self.moments, &line, &self.entry.segments) {
                Line::Nothing => {}
                Line::Unfound => (self.unfound, self.named) = (self.unfound + 1, self.named + 1),
                Line::Known | Line::Taken => self.named += 1,
            }
        }
    }

    /// What is wrong with an answer that has ended, if anything. One without a moment has to say so with a dash.
    fn trouble(&self) -> Option<Trouble> {
        match () {
            () if self.named > 0 || analysis::says_nothing_found(&self.said) => None,
            () if self.said.trim().is_empty() => Some(Trouble::Model(Problem::Empty)),
            () => Some(Trouble::Unreadable),
        }
    }
}

/// The next line of an answer that is still arriving, with its line break. A line is complete once its line break is
/// there: half a line is half a quote, and would be looked for in vain. What is left when the answer has ended is
/// the last line.
fn next_line(rest: &str, to_the_end: bool) -> Option<&str> {
    match rest.find('\n') {
        Some(end) => Some(&rest[..=end]),
        None if to_the_end && !rest.is_empty() => Some(rest),
        None => None,
    }
}

// What the tab remembers

/// What "Разбор" remembers between two pictures.
#[derive(Default)]
pub struct Shown {
    /// Only the moments of this kind are listed. `None` lists all of them.
    pub filter: Option<Kind>,
    /// What was counted for the recording that is open. A call has thousands of lines: they are counted once, and
    /// not for every picture.
    counted: Option<Counted>,
    /// How often lines were counted, for the test that looks after that.
    pub counts: usize,
}

struct Counted {
    entry: Arc<Entry>,
    numbers: Option<Numbers>,
    /// The moments of the analysis that the text still has.
    checked: Option<Checked>,
    /// What both add up to, once a model has looked.
    score: Option<Score>,
    length: f64,
    /// Who talked when, for the line of the call.
    talk: Vec<Stretch>,
}

/// Somebody talks from one second to another. Lines that follow each other closely are one stretch.
struct Stretch {
    who: Option<Speaker>,
    from: f64,
    to: f64,
}

impl Counted {
    fn of(entry: Arc<Entry>) -> Self {
        let numbers = analysis::count(&entry.segments);
        let checked = entry.analysis.as_ref().map(|analysis| analysis.checked(&entry.segments));
        let length = analysis::length_of(&entry);
        let score = checked.as_ref().map(|checked| Score::of(&checked.moments, numbers.as_ref(), length));
        let talk = stretches(&entry.segments, length);
        Self { entry, numbers, checked, score, length, talk }
    }
}

/// Who talked when, with the lines of one side joined where the eye could not tell them apart: closer than a
/// thousandth of the recording.
fn stretches(segments: &[Segment], length: f64) -> Vec<Stretch> {
    let close = length / 1000.0;
    let mut talk: Vec<Stretch> = Vec::new();
    for who in [Some(Speaker::Me), Some(Speaker::Others), None] {
        let mut lines: Vec<&Segment> = segments.iter().filter(|line| line.speaker == who).collect();
        lines.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
        let mut last: Option<usize> = None;
        for line in lines {
            match last.map(|index| &mut talk[index]) {
                Some(stretch) if line.start_time - stretch.to <= close => stretch.to = stretch.to.max(line.end_time),
                _ => {
                    talk.push(Stretch { who, from: line.start_time, to: line.end_time });
                    last = Some(talk.len() - 1);
                }
            }
        }
    }
    talk
}

// The screen

/// Between the edge of the screen and what stands on it.
const PAD: f32 = 24.0;
/// A strip that is wider than this is not read from one end to the other any more.
const WIDEST: f32 = 1000.0;
/// Between two parts of the screen, and between two things that belong together.
const BETWEEN: f32 = 26.0;
const GAP: f32 = 12.0;
/// Between the edge of a card and what is written on it.
const CARD_PAD: f32 = 16.0;
const DASH: &str = "—";

/// The kinds of moments with their words: one of them in a row, and all of them above a list.
fn kind_words(t: &Strings, kind: Kind) -> (&str, &str) {
    match kind {
        Kind::Tension => (&t.analysis_kind_tension, &t.analysis_part_tension),
        Kind::Objection => (&t.analysis_kind_objection, &t.analysis_part_objections),
        Kind::Relief => (&t.analysis_kind_relief, &t.analysis_part_relief),
        Kind::Agreement => (&t.analysis_kind_agreement, &t.analysis_agreements),
    }
}

fn weight_word(t: &Strings, weight: u8) -> &str {
    match weight {
        ..=1 => &t.analysis_weight_slight,
        2 => &t.analysis_weight_clear,
        _ => &t.analysis_weight_strong,
    }
}

fn level_word(t: &Strings, level: Level) -> &str {
    match level {
        Level::Calm => &t.analysis_calm,
        Level::Working => &t.analysis_working,
        Level::Tense => &t.analysis_tense,
    }
}

fn who_word(names: SpeakerNames<'_>, who: Option<Speaker>) -> Option<&str> {
    who.map(|who| if who == Speaker::Me { names.me } else { names.others })
}

/// A number with one place after its point, written the way the language writes it.
fn tenths(language: Language, number: f64) -> String {
    let written = format!("{number:.1}");
    if language == Language::English { written } else { written.replace('.', ",") }
}

/// A moment in one sentence, for a pointer that rests on its sign and for whoever listens to the screen:
/// "12:34, Собеседники, напряжение, сильно: «мы уйдём к другим»".
fn moment_words(t: &Strings, names: SpeakerNames, moment: &Moment) -> String {
    let who = who_word(names, moment.who);
    let time = text::timestamp(moment.at);
    let about = [Some(time.as_str()), who, Some(kind_words(t, moment.kind).0)];
    let about = about.into_iter().flatten().chain([weight_word(t, moment.weight)]).collect::<Vec<_>>().join(", ");
    format!("{about}: «{}»", moment.quote)
}

pub fn show(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    let is_counted = app.analysis.counted.as_ref().is_some_and(|counted| std::ptr::eq(&*counted.entry, entry));
    if !is_counted {
        let Some(entry) = app.entry(&entry.id).cloned() else { return };
        app.analysis.counted = Some(Counted::of(entry));
        app.analysis.counts += 1;
    }
    // The player moves while it plays, and the line of the call shows where.
    let Some(counted) = app.analysis.counted.take() else { return };
    ScrollArea::vertical().id_salt(("analysis", &entry.id)).auto_shrink(false).show(ui, |ui| {
        ui.add_space(14.0);
        let width = (ui.available_width() - 2.0 * PAD).min(WIDEST);
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            ui.vertical(|ui| {
                ui.set_width(width);
                page(app, ui, entry, &counted);
            });
        });
        ui.add_space(PAD);
    });
    app.analysis.counted = Some(counted);
}

/// What the page is about right now.
enum State<'a> {
    /// A model has looked, and this is what the text still has of it.
    Analysed(&'a Checked, &'a Score),
    /// A model is looking. Its moments arrive one by one.
    Reading(&'a Reading),
    /// Nobody has looked yet, or the last try has failed.
    Open,
}

fn page(app: &mut EchoApp, ui: &mut Ui, entry: &Entry, counted: &Counted) {
    let names = app.speaker_names();
    let reading = app.studies.get(&entry.id).and_then(|study| study.analysis.as_ref());
    let trouble = reading.and_then(|reading| reading.problem.clone());
    let state = match (reading.filter(|reading| reading.is_busy()), &counted.checked, &counted.score) {
        (Some(reading), ..) => State::Reading(reading),
        (None, Some(checked), Some(score)) => State::Analysed(checked, score),
        _ => State::Open,
    };
    let moments: Vec<Moment> = match &state {
        State::Analysed(checked, _) => checked.moments.clone(),
        State::Reading(reading) => reading.moments.clone(),
        State::Open => Vec::new(),
    };
    let unfound = entry.analysis.as_ref().map_or(0, |analysis| analysis.unfound);
    let is_analysed = matches!(state, State::Analysed(..));
    let is_reading = matches!(state, State::Reading(_));
    let is_listed = !matches!(state, State::Open);
    let mut actions = Vec::new();

    if let Some(trouble) = &trouble {
        failure(app, ui, entry, trouble, is_analysed, &mut actions);
    }
    match state {
        State::Analysed(checked, score) => {
            if checked.lost > 0 {
                lost(app, ui, entry, checked.lost, &mut actions);
            }
            verdict(app, ui, entry, score);
        }
        State::Reading(reading) => waiting(app, ui, reading.part()),
        // What went wrong is said above, with what can be done about it.
        State::Open if trouble.is_some() => {}
        State::Open => invitation(app, ui, entry, &mut actions),
    }

    ui.add_space(BETWEEN);
    course(app, ui, counted, &moments, is_reading, names, &mut actions);
    if is_listed {
        ui.add_space(BETWEEN);
        listed(app, ui, &moments, is_analysed, unfound, names, &mut actions);
    }
    ui.add_space(BETWEEN);
    talked(app, ui, entry, counted, names, &mut actions);
    app.actions.append(&mut actions);
}

/// The name of a part of the page. Returns its row, for what stands at the right end of it.
fn heading(ui: &mut Ui, title: &str) -> Rect {
    let palette = colors(ui);
    let row = strip(ui, 28.0);
    let name = line(ui, title, font(13.0, Weight::Semibold), palette.secondary, row.width());
    let place = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left(), row.top() + 10.0));
    widgets::read_aloud(ui, place, ("heading", title), title);
    row
}

/// A card: a ground of its own with a round corner, as the tiles of the overview have it.
fn card(ui: &Ui, place: Rect) {
    ui.painter().rect_filled(place, radius::LG, colors(ui).card);
}

/// Quiet words that are painted, and read aloud. Returns where they end.
fn quiet(ui: &Ui, at: Pos2, width: f32, words: &str, id: impl egui::AsIdSalt) -> f32 {
    let palette = colors(ui);
    let text = paragraph(ui, words, font(12.5, Weight::Regular), palette.secondary, width, 18.0);
    let place = paint(ui.painter(), text, Align2::LEFT_TOP, at);
    widgets::read_aloud(ui, place, id, words);
    place.bottom()
}

// The score

/// The score, and next to it what it is made of. In a narrow window the second card stands under the first.
fn verdict(app: &EchoApp, ui: &mut Ui, entry: &Entry, score: &Score) {
    const SIDE_BY_SIDE: f32 = 620.0;
    let t = app.t();
    let palette = colors(ui);
    let width = ui.available_width();
    let wide = width >= SIDE_BY_SIDE;
    let first = if wide { (width * 0.44).clamp(280.0, 400.0) } else { width };
    let second = if wide { width - first - GAP } else { width };
    let inner = first - 2.0 * CARD_PAD;

    // What is written on the first card decides how high it is.
    let estimate = paragraph(ui, &t.analysis_estimate, font(12.0, Weight::Regular), palette.secondary, inner, 17.0);
    let written = entry.analysis.as_ref().and_then(|analysis| {
        let day = analysis.created_at.parse::<jiff::Timestamp>().ok();
        let day = day.map(|time| app.language.date(time.to_zoned_datetime(jiff::tz::TimeZone::system()).date()));
        let by = [Some(analysis.model.clone()).filter(|model| !model.is_empty()), day];
        Some(by.into_iter().flatten().collect::<Vec<_>>().join(", ")).filter(|by| !by.is_empty())
    });
    let score_height = 124.0 + estimate.size().y + if written.is_some() { 26.0 } else { 0.0 } + CARD_PAD;
    let rows = score.parts.len().max(1) as f32;
    let parts_height = 44.0 + rows * 26.0 + if score.parts.is_empty() { 8.0 } else { 38.0 } + CARD_PAD - 6.0;
    let height = if wide { score_height.max(parts_height) } else { score_height };
    let place = strip(ui, if wide { height } else { score_height + GAP + parts_height });
    let score_card = Rect::from_min_size(place.min, vec2(first, height));
    let parts_card = match wide {
        true => Rect::from_min_size(pos2(score_card.right() + GAP, place.top()), vec2(second, height)),
        false => Rect::from_min_size(pos2(place.left(), score_card.bottom() + GAP), vec2(second, parts_height)),
    };

    // The number, its word, and where it stands on the scale.
    card(ui, score_card);
    let left = score_card.left() + CARD_PAD;
    let title = line(ui, &t.analysis_score, font(12.0, Weight::Medium), palette.secondary, inner);
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(left, score_card.top() + 22.0));
    let level = score.level();
    let tone = if level == Level::Tense { palette.destructive_text } else { palette.foreground };
    let number = line(ui, &score.total.to_string(), mono(40.0, Weight::Semibold), palette.foreground, inner);
    let number = paint(ui.painter(), number, Align2::LEFT_CENTER, pos2(left, score_card.top() + 60.0));
    let word = line(ui, level_word(t, level), font(15.0, Weight::Semibold), tone, inner - number.width() - 12.0);
    let word = paint(ui.painter(), word, Align2::LEFT_BOTTOM, pos2(number.right() + 12.0, number.bottom() - 7.0));
    let out_of = fill(&t.analysis_out_of, &[("n", &score.total.to_string())]);
    let said = format!("{}, {}", out_of, level_word(t, level));
    let said = fill(&t.named_value, &[("name", &t.analysis_score), ("value", &said)]);
    widgets::read_aloud(ui, number.union(word), "score", &said);
    let scale = Rect::from_min_size(pos2(left, score_card.top() + 92.0), vec2(inner, 6.0));
    self::scale(ui, t, scale, score.total, level);
    let mut top = paint(ui.painter(), estimate, Align2::LEFT_TOP, pos2(left, score_card.top() + 124.0)).bottom();
    widgets::read_aloud(
        ui,
        Rect::from_min_max(pos2(left, score_card.top() + 124.0), pos2(left + inner, top)),
        "estimate",
        &t.analysis_estimate,
    );
    if let Some(written) = written {
        top += 8.0;
        quiet(ui, pos2(left, top), inner, &written, "written");
    }

    // What it is made of: the parts, and their sum under a line.
    card(ui, parts_card);
    let (left, right) = (parts_card.left() + CARD_PAD, parts_card.right() - CARD_PAD);
    let title = line(ui, &t.analysis_made_of, font(12.0, Weight::Medium), palette.secondary, right - left);
    let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(left, parts_card.top() + 22.0));
    widgets::read_aloud(ui, title, "made of", &t.analysis_made_of);
    let mut y = parts_card.top() + 44.0;
    if score.parts.is_empty() {
        quiet(ui, pos2(left, y), right - left, &t.analysis_nothing_added, "nothing added");
        return;
    }
    let signed = |points: i32| match points {
        ..0 => format!("\u{2212}{}", -points),
        _ => format!("+{points}"),
    };
    for part in &score.parts {
        let name = match part.of {
            Of::Tension => &t.analysis_part_tension,
            Of::Objections => &t.analysis_part_objections,
            Of::Interruptions => &t.analysis_part_interruptions,
            Of::Relief => &t.analysis_part_relief,
        };
        let row = Rect::from_min_max(pos2(left, y), pos2(right, y + 26.0));
        let points = line(ui, &signed(part.points), mono(13.0, Weight::Semibold), palette.foreground, 80.0);
        let points = paint(ui.painter(), points, Align2::RIGHT_CENTER, row.right_center());
        let count = line(ui, &part.count.to_string(), mono(12.0, Weight::Regular), palette.secondary, 60.0);
        let label = line(ui, name, font(13.5, Weight::Regular), palette.foreground, points.left() - left - 48.0);
        let label = paint(ui.painter(), label, Align2::LEFT_CENTER, row.left_center());
        paint(ui.painter(), count, Align2::LEFT_CENTER, pos2(label.right() + 8.0, row.center().y));
        let value = format!("{}, {}", part.count, signed(part.points));
        widgets::read_aloud(ui, row, ("part", name), &fill(&t.named_value, &[("name", name), ("value", &value)]));
        y += 26.0;
    }
    ui.painter().hline(left..=right, y + 6.0, Stroke::new(1.0, palette.card_divider));
    let row = Rect::from_min_max(pos2(left, y + 10.0), pos2(right, y + 36.0));
    let total = line(ui, &score.total.to_string(), mono(15.0, Weight::Semibold), palette.foreground, 80.0);
    paint(ui.painter(), total, Align2::RIGHT_CENTER, row.right_center());
    let label = line(ui, &t.analysis_total, font(13.5, Weight::Semibold), palette.foreground, right - left - 90.0);
    paint(ui.painter(), label, Align2::LEFT_CENTER, row.left_center());
    let said = fill(&t.named_value, &[("name", &t.analysis_total), ("value", &score.total.to_string())]);
    widgets::read_aloud(ui, row, "total", &said);
}

/// The scale under the score: three parts, as long as the scores they stand for, with a mark where this call is and
/// the word of each part under it. The part of the call is the loud one.
fn scale(ui: &Ui, t: &Strings, place: Rect, score: i32, level: Level) {
    let palette = colors(ui);
    let ends = [0, Level::CALM_UP_TO + 1, Level::WORKING_UP_TO + 1, 101];
    let x = |score: i32| place.left() + place.width() * score as f32 / 100.0;
    for (index, of) in [Level::Calm, Level::Working, Level::Tense].into_iter().enumerate() {
        let part = Rect::from_x_y_ranges(x(ends[index]) + 1.0..=x(ends[index + 1].min(100)) - 1.0, place.y_range());
        let is_here = of == level;
        let tone = match (is_here, of) {
            (true, Level::Tense) => palette.destructive_text,
            (true, _) => palette.foreground,
            (false, _) => palette.border_strong,
        };
        ui.painter().rect_filled(part, 3.0, tone);
        let color = if is_here { palette.foreground } else { palette.secondary };
        let weight = if is_here { Weight::Medium } else { Weight::Regular };
        // The first word begins where the scale begins, the last one ends where it ends, and the one between
        // them stands under the middle of its part: the parts are short, and so the words keep apart.
        let word = line(ui, level_word(t, of), font(11.0, weight), color, place.width() / 3.0);
        let (align, x) = match of {
            Level::Calm => (Align2::LEFT_TOP, place.left()),
            Level::Working => (Align2::CENTER_TOP, part.center().x),
            Level::Tense => (Align2::RIGHT_TOP, place.right()),
        };
        paint(ui.painter(), word, align, pos2(x, place.bottom() + 6.0));
    }
    // The mark: a line across the scale, with the ground of the card around it.
    let at = x(score).clamp(place.left() + 2.0, place.right() - 2.0);
    let mark = Rect::from_center_size(pos2(at, place.center().y), vec2(3.0, 14.0));
    ui.painter().rect_filled(mark.expand(1.5), 2.0, palette.card);
    ui.painter().rect_filled(mark, 1.5, palette.foreground);
}

// In the place of the score

/// A card with a sentence, and with what can be done about it.
fn word_card(
    ui: &mut Ui,
    title: Option<&str>,
    words: &str,
    color: Color32,
    buttons: &[(&str, ButtonKind)],
) -> Option<usize> {
    let palette = colors(ui);
    let width = ui.available_width();
    let inner = width - 2.0 * CARD_PAD;
    let text = paragraph(ui, words, font(13.5, Weight::Regular), color, inner.min(620.0), 20.0);
    let head = if title.is_some() { 28.0 } else { 0.0 };
    let foot = if buttons.is_empty() { 0.0 } else { 46.0 };
    let place = strip(ui, CARD_PAD + head + text.size().y + foot + CARD_PAD);
    card(ui, place);
    let left = place.left() + CARD_PAD;
    if let Some(title) = title {
        let name = line(ui, title, font(15.0, Weight::Semibold), palette.foreground, inner);
        let name = paint(ui.painter(), name, Align2::LEFT_TOP, pos2(left, place.top() + CARD_PAD));
        widgets::read_aloud(ui, name, ("title", title), title);
    }
    let said = paint(ui.painter(), text, Align2::LEFT_TOP, pos2(left, place.top() + CARD_PAD + head));
    widgets::read_aloud(ui, said, ("words", words), words);
    let mut clicked = None;
    let mut x = left;
    for (index, (label, kind)) in buttons.iter().enumerate() {
        let button = Button::new(label, *kind);
        let button = if *kind == ButtonKind::Primary { button.icon(icons::SPARKLE) } else { button };
        let size = vec2(button.width(ui).max(120.0), 32.0);
        let at = Rect::from_min_size(pos2(x, said.bottom() + 14.0), size);
        if button.show_in(ui, at).clicked() {
            clicked = Some(index);
        }
        x = at.right() + 8.0;
    }
    clicked
}

/// Whether the text of a recording is being made right now: the exact one after a call, or a new one that somebody
/// has asked for. What is here now will not stay, so nobody is offered a look at it.
fn is_refining(app: &EchoApp, entry: &Entry) -> bool {
    app.sessions.iter().any(|session| {
        let is_this = session.entry.as_deref() == Some(&entry.id)
            || matches!(&session.source, Source::Entry(known) if known.id == entry.id);
        is_this && !matches!(session.status, Status::Failed(_))
    })
}

/// Nobody has looked at the recording yet: what is missing for that, or the button that begins.
fn invitation(app: &EchoApp, ui: &mut Ui, entry: &Entry, actions: &mut Vec<Action>) {
    let t = app.t();
    let palette = colors(ui);
    let is_connected = ai::service(&app.settings).is_some();
    if is_refining(app, entry) {
        let by_itself = is_connected && app.settings.ai.auto_analysis && entry.is_meeting();
        let words = if by_itself { &t.analysis_waits_for_text } else { &t.analysis_after_text };
        word_card(ui, None, words, palette.secondary, &[]);
    } else if !is_connected {
        if word_card(ui, None, &t.analysis_needs_ai, palette.secondary, &[(&t.connect_ai, ButtonKind::Primary)])
            .is_some()
        {
            actions.push(Action::OpenSettings(Some(Section::Ai)));
        }
    } else {
        let button = [(t.analysis_start.as_str(), ButtonKind::Primary)];
        if word_card(ui, Some(&t.analysis_none), &t.analysis_none_hint, palette.secondary, &button).is_some() {
            actions.push(Action::Analyze(entry.id.clone()));
        }
    }
}

/// A model is looking: the score waits for the last moment, and says so.
fn waiting(app: &EchoApp, ui: &mut Ui, part: Option<(usize, usize)>) {
    let t = app.t();
    let palette = colors(ui);
    let place = strip(ui, 2.0 * CARD_PAD + 44.0);
    card(ui, place);
    let left = place.left() + CARD_PAD;
    widgets::spinner(ui, pos2(left + 8.0, place.top() + CARD_PAD + 10.0), 15.0, palette.secondary);
    let words = match part {
        Some((part, all)) => {
            let reading = fill(&t.reading_part, &[("n", &part.to_string()), ("all", &all.to_string())]);
            format!("{} {reading}", t.analysis_reading)
        }
        None => t.analysis_reading.clone(),
    };
    let room = place.width() - 2.0 * CARD_PAD - 26.0;
    let text = line(ui, &words, font(14.0, Weight::Medium), palette.foreground, room);
    let said = paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(left + 26.0, place.top() + CARD_PAD + 10.0));
    widgets::read_aloud(ui, said, "reading", &words);
    quiet(
        ui,
        pos2(left, place.top() + CARD_PAD + 28.0),
        place.width() - 2.0 * CARD_PAD,
        &t.analysis_score_waits,
        "waits",
    );
}

/// The last try has found nothing: why, and what can be done. An analysis from before stays where it is.
fn failure(app: &EchoApp, ui: &mut Ui, entry: &Entry, trouble: &Trouble, has_old: bool, actions: &mut Vec<Action>) {
    let t = app.t();
    let palette = colors(ui);
    let (words, is_connection) = match trouble {
        Trouble::Unreadable => (t.analysis_unreadable.clone(), false),
        Trouble::Model(problem) => {
            let is_answer =
                matches!(problem, Problem::Said(_) | Problem::Ended | Problem::Empty | Problem::Unreachable(_));
            (ai::explain(problem, ai::service(&app.settings), t), !is_answer)
        }
    };
    // Always there, because nobody can see from here that the connection has been repaired.
    let again = (t.try_again.as_str(), ButtonKind::Outline);
    let buttons = if is_connection { vec![(t.settings.as_str(), ButtonKind::Outline), again] } else { vec![again] };
    match word_card(ui, None, &words, palette.destructive_text, &buttons) {
        Some(index) if is_connection && index == 0 => actions.push(Action::OpenSettings(Some(Section::Ai))),
        Some(_) => actions.push(Action::Analyze(entry.id.clone())),
        None => {}
    }
    if has_old {
        ui.add_space(GAP);
    }
}

/// The text was written down anew since a model has looked: what that has cost, and the way to a new look.
fn lost(app: &EchoApp, ui: &mut Ui, entry: &Entry, count: usize, actions: &mut Vec<Action>) {
    let t = app.t();
    let words = fill(&t.analysis_lost, &[("n", &count.to_string())]);
    let can_look = ai::service(&app.settings).is_some() && !is_refining(app, entry);
    let buttons = [(t.analysis_again.as_str(), ButtonKind::Outline)];
    let buttons = if can_look { &buttons[..] } else { &[] };
    if word_card(ui, None, &words, colors(ui).foreground, buttons).is_some() {
        actions.push(Action::Analyze(entry.id.clone()));
    }
    ui.add_space(GAP);
}

// The call as a line

/// How large the sign of a moment is, by its weight.
fn sign_size(weight: u8) -> f32 {
    7.0 + 2.0 * f32::from(weight.clamp(1, 3))
}

/// The sign of a kind of moment. The shape tells the kinds apart, also for whoever sees no colors: a triangle is
/// friction and a circle is ease, and the filled one of each pair is the one that weighs more.
fn sign(ui: &Ui, center: Pos2, kind: Kind, size: f32, faint: bool) {
    let palette = colors(ui);
    let dim = |color: Color32| if faint { color.gamma_multiply(0.35) } else { color };
    let half = size / 2.0;
    let corners = vec![
        center + vec2(0.0, -half),
        center + vec2(half * 1.05, half * 0.85),
        center + vec2(-half * 1.05, half * 0.85),
    ];
    match kind {
        Kind::Tension => {
            let tone = dim(palette.destructive_text);
            ui.painter().add(Shape::convex_polygon(corners, tone, Stroke::new(1.0, tone)));
        }
        Kind::Objection => {
            ui.painter().add(Shape::closed_line(corners, Stroke::new(1.5, dim(palette.foreground))));
        }
        Kind::Relief => {
            ui.painter().circle_stroke(center, half - 0.75, Stroke::new(1.5, dim(palette.foreground)));
        }
        Kind::Agreement => {
            ui.painter().circle_filled(center, half, dim(palette.foreground));
        }
    }
}

/// The call from its first second to its last: who talked when, mine above and theirs below, and the moments as
/// signs above them. A sign says its quote to a pointer that rests on it, and a click plays the recording from
/// there. Where the sound stands is marked. `expects_signs` keeps their row free while a model is still looking, so
/// that the first moment moves nothing.
fn course(
    app: &EchoApp,
    ui: &mut Ui,
    counted: &Counted,
    moments: &[Moment],
    expects_signs: bool,
    names: SpeakerNames,
    actions: &mut Vec<Action>,
) {
    /// The row of the signs, and what is left of it when there is none to show.
    const SIGNS: f32 = 20.0;
    const NO_SIGNS: f32 = 4.0;
    const LANE: f32 = 12.0;
    const AXIS: f32 = 20.0;
    let t = app.t();
    let palette = colors(ui);
    let head = heading(ui, &t.analysis_timeline);
    // A lane for each side that has said something. A file has one, for whoever talks in it.
    let sides: Vec<Speaker> = [Speaker::Me, Speaker::Others]
        .into_iter()
        .filter(|who| counted.talk.iter().any(|stretch| stretch.who == Some(*who)))
        .collect();
    let has_sides = !sides.is_empty();
    let lanes = sides.len().max(1) as f32;
    let length = counted.length.max(1.0);

    // Who is who, at the right end of the row of the name: a patch of each tone with its name.
    if has_sides {
        let mut right = head.right();
        for who in sides.iter().rev() {
            let (tone, name) = match who {
                Speaker::Me => (palette.part_me, names.me),
                Speaker::Others => (palette.part_others, names.others),
            };
            let text = line(ui, name, font(12.0, Weight::Regular), palette.secondary, 200.0);
            let place = paint(ui.painter(), text, Align2::RIGHT_CENTER, pos2(right, head.top() + 10.0));
            let patch = Rect::from_center_size(pos2(place.left() - 10.0, head.top() + 10.0), vec2(8.0, 8.0));
            ui.painter().rect_filled(patch, 2.0, tone);
            widgets::read_aloud(ui, patch.union(place), ("lane", name), name);
            right = patch.left() - 14.0;
        }
    }

    let signs = if moments.is_empty() && !expects_signs { NO_SIGNS } else { SIGNS };
    let place = strip(ui, signs + lanes * LANE + (lanes - 1.0) * 3.0 + AXIS);
    let track =
        Rect::from_min_size(place.min + vec2(0.0, signs), vec2(place.width(), lanes * LANE + (lanes - 1.0) * 3.0));
    let x = |seconds: f64| track.left() + track.width() * (seconds / length).clamp(0.0, 1.0) as f32;
    let lane = |who: Option<Speaker>| {
        let index = sides.iter().position(|side| Some(*side) == who).unwrap_or(0);
        let top = track.top() + index as f32 * (LANE + 3.0);
        Rect::from_min_size(pos2(track.left(), top), vec2(track.width(), LANE))
    };
    for index in 0..lanes as usize {
        ui.painter().rect_filled(lane(sides.get(index).copied()), 3.0, palette.surface);
    }
    for stretch in &counted.talk {
        let row = lane(stretch.who);
        let tone = match stretch.who {
            Some(Speaker::Me) => palette.part_me,
            Some(Speaker::Others) => palette.part_others,
            None => palette.part_unsplit,
        };
        // A word is seen, however short it is next to an hour.
        let (from, to) = (x(stretch.from), x(stretch.to).max(x(stretch.from) + 1.0));
        ui.painter().rect_filled(Rect::from_x_y_ranges(from..=to, row.y_range()), 1.5, tone);
    }

    // A click anywhere on the line plays from there. The keys reach the same through the player under the page.
    let has_sound = app.transcript.position().is_some();
    if has_sound {
        let response =
            ui.interact(track, ui.scope_id().with("course"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if let Some(pointer) = response.interact_pointer_pos().filter(|_| response.clicked()) {
            actions.push(Action::Play(f64::from((pointer.x - track.left()) / track.width()) * length));
        }
    }

    for (index, moment) in moments.iter().enumerate() {
        let center = pos2(x(moment.at), place.top() + signs / 2.0 - 1.0);
        let faint = app.analysis.filter.is_some_and(|kind| kind != moment.kind);
        let said = moment_words(t, names, moment);
        let reach = Rect::from_center_size(center, vec2(18.0, signs));
        let response = match has_sound {
            true => clickable(ui, reach, ("sign", index), &said),
            false => widgets::read_aloud(ui, reach, ("sign", index), &said),
        };
        if response.clicked() {
            actions.push(Action::Play(moment.at));
        }
        let grown = if response.hovered() { 2.0 } else { 0.0 };
        sign(ui, center, moment.kind, sign_size(moment.weight) + grown, faint);
        response.on_hover_text(&said);
    }

    // Where the sound stands, once it has been asked for: a line across the lanes, under the signs, so that the
    // sign of the moment that is being played stays whole.
    let position = app.transcript.position().filter(|_| app.transcript.is_showing(&counted.entry.id));
    if let Some(position) = position.filter(|position| *position > 0.0) {
        let at = x(position);
        let mark = Rect::from_x_y_ranges(at - 1.0..=at + 1.0, track.top() - 3.0..=track.bottom() + 3.0);
        ui.painter().rect_filled(mark.expand(1.0), 1.0, palette.canvas);
        ui.painter().rect_filled(mark, 1.0, palette.foreground);
        let said = fill(&t.named_value, &[("name", &t.position), ("value", &text::timestamp(position))]);
        widgets::read_aloud(ui, mark.expand(3.0), "playhead", &said);
    }

    let small = mono(11.0, Weight::Regular);
    let y = track.bottom() + 11.0;
    let start = line(ui, &text::timestamp(0.0), small.clone(), palette.secondary, 80.0);
    paint(ui.painter(), start, Align2::LEFT_CENTER, pos2(track.left(), y));
    let end = line(ui, &text::timestamp(length), small, palette.secondary, 80.0);
    paint(ui.painter(), end, Align2::RIGHT_CENTER, pos2(track.right(), y));

    // What the signs mean, for the kinds that are there: in one row, or in as many as a narrow page needs.
    let kinds = Kind::ALL.into_iter().filter(|kind| moments.iter().any(|moment| moment.kind == *kind));
    let mut row: Option<Rect> = None;
    let mut left = 0.0;
    for kind in kinds {
        let word = kind_words(t, kind).0;
        let text = line(ui, word, font(12.0, Weight::Regular), palette.secondary, 200.0);
        // A word that does not fit behind the others begins the next row.
        let place = match row.filter(|row| left + 16.0 + text.size().x <= row.right()) {
            Some(row) => row,
            None => {
                let next = strip(ui, 22.0);
                left = next.left();
                *row.insert(next)
            }
        };
        sign(ui, pos2(left + 6.0, place.center().y), kind, 10.0, false);
        let said = paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(left + 16.0, place.center().y));
        widgets::read_aloud(ui, said.with_min_x(left), ("legend", word), word);
        left = said.right() + 18.0;
    }
}

// The moments

/// The moments as a list: when, who, what kind and how strong, the words that were said, and why they count.
fn listed(
    app: &mut EchoApp,
    ui: &mut Ui,
    moments: &[Moment],
    is_analysed: bool,
    unfound: usize,
    names: SpeakerNames,
    actions: &mut Vec<Action>,
) {
    let t = app.t();
    let palette = colors(ui);
    heading(ui, &t.analysis_moments);
    let kinds: Vec<(Kind, usize)> = Kind::ALL
        .into_iter()
        .map(|kind| (kind, moments.iter().filter(|moment| moment.kind == kind).count()))
        .filter(|(_, count)| *count > 0)
        .collect();
    // A kind that is not there any more cannot stay chosen.
    if app.analysis.filter.is_some_and(|chosen| !kinds.iter().any(|(kind, _)| *kind == chosen)) {
        app.analysis.filter = None;
    }
    if kinds.len() > 1 {
        let row = strip(ui, 30.0);
        widgets::inside(ui, row.with_max_y(row.top() + 22.0), "kinds", |ui| {
            widgets::chip_row(ui, palette.canvas, |ui| {
                let all = format!("{} {}", t.filter_all, moments.len());
                if widgets::pill(ui, "all kinds", &all, app.analysis.filter.is_none(), palette.surface).clicked() {
                    app.analysis.filter = None;
                }
                for (kind, count) in &kinds {
                    let label = format!("{} {count}", kind_words(t, *kind).1);
                    let is_chosen = app.analysis.filter == Some(*kind);
                    if widgets::pill(ui, ("kind", *kind), &label, is_chosen, palette.surface).clicked() {
                        app.analysis.filter = Some(*kind);
                    }
                }
            });
        });
        ui.add_space(4.0);
    }
    if moments.is_empty() && is_analysed {
        // A result, and no empty screen: a model has read the call and has found nothing of the kind.
        let room = ui.available_width() - 36.0;
        let hint =
            paragraph(ui, &t.analysis_no_moments_hint, font(12.5, Weight::Regular), palette.secondary, room, 18.0);
        let place = strip(ui, 46.0 + hint.size().y);
        icon(
            ui.painter(),
            pos2(place.left() + 12.0, place.top() + 20.0),
            icons::CHECK_CIRCLE,
            22.0,
            IconStyle::Light,
            palette.secondary,
        );
        let title =
            line(ui, &t.analysis_no_moments, font(15.0, Weight::Semibold), palette.foreground, place.width() - 36.0);
        let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(place.left() + 34.0, place.top() + 20.0));
        widgets::read_aloud(ui, title, "no moments", &t.analysis_no_moments);
        quiet(ui, pos2(place.left() + 34.0, place.top() + 36.0), room, &t.analysis_no_moments_hint, "no moments hint");
    }
    let has_sound = app.transcript.position().is_some();
    for (index, moment) in moments.iter().enumerate() {
        if app.analysis.filter.is_some_and(|kind| kind != moment.kind) {
            continue;
        }
        ui.push_id(("moment", index), |ui| self::moment(ui, t, names, moment, has_sound, actions));
    }
    if unfound > 0 && is_analysed {
        let words = fill(&t.analysis_unfound, &[("n", &unfound.to_string())]);
        let width = ui.available_width();
        let height = paragraph(ui, &words, font(12.5, Weight::Regular), palette.secondary, width, 18.0).size().y;
        let place = strip(ui, height + 6.0);
        quiet(ui, place.min, width, &words, "unfound");
    }
}

/// One moment: its sign, its time, which plays it, who said it, its kind and how much it weighs. Under that the
/// words themselves, and quietly what makes them count.
fn moment(ui: &mut Ui, t: &Strings, names: SpeakerNames, moment: &Moment, has_sound: bool, actions: &mut Vec<Action>) {
    const INDENT: f32 = 26.0;
    let palette = colors(ui);
    let width = ui.available_width() - INDENT;
    let head = strip(ui, 24.0);
    let y = head.center().y;
    sign(ui, pos2(head.left() + 8.0, y), moment.kind, sign_size(moment.weight), false);
    let time = text::timestamp(moment.at);
    let stamp = line(ui, &time, mono(12.0, Weight::Regular), palette.foreground, 80.0);
    let stamp = paint(ui.painter(), stamp, Align2::LEFT_CENTER, pos2(head.left() + INDENT, y));
    let listen = fill(&t.analysis_play_from, &[("time", &time)]);
    if has_sound {
        let response = clickable(ui, stamp.expand2(vec2(4.0, 3.0)), "time", &listen);
        ui.painter().hline(stamp.x_range(), stamp.bottom() + 0.5, Stroke::new(1.0, palette.link_line()));
        if response.clicked() {
            actions.push(Action::Play(moment.at));
        }
        response.on_hover_text(&listen);
    } else {
        widgets::read_aloud(ui, stamp, "time", &time);
    }
    let (kind, weight) = (kind_words(t, moment.kind).0, weight_word(t, moment.weight));
    let about = [who_word(names, moment.who), Some(kind)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let about_text = line(ui, &about, font(12.5, Weight::Medium), palette.secondary, width - stamp.width() - 60.0);
    let said = paint(ui.painter(), about_text, Align2::LEFT_CENTER, pos2(stamp.right() + 12.0, y));
    // How much it weighs: three steps, as many of them filled.
    let mut left = said.right() + 10.0;
    for step in 1..=3 {
        let bar = Rect::from_min_size(pos2(left, y - 4.0), vec2(4.0, 8.0));
        let tone = if step <= moment.weight { palette.foreground } else { palette.border_strong };
        ui.painter().rect_filled(bar, 1.0, tone);
        left += 6.0;
    }
    let spoken = format!("{about}, {weight}");
    widgets::read_aloud(ui, said.with_max_x(left), "about", &spoken);

    let quote = format!("«{}»", moment.quote);
    let words = paragraph(ui, &quote, font(14.5, Weight::Regular), palette.foreground, width, 21.0);
    let row = strip(ui, words.size().y + 2.0);
    let place = paint(ui.painter(), words, Align2::LEFT_TOP, pos2(row.left() + INDENT, row.top()));
    widgets::read_aloud(ui, place, "quote", &quote);
    if !moment.why.is_empty() {
        let height = paragraph(ui, &moment.why, font(12.5, Weight::Regular), palette.secondary, width, 18.0).size().y;
        let row = strip(ui, height + 2.0);
        quiet(ui, pos2(row.left() + INDENT, row.top() + 2.0), width, &moment.why, "why");
    }
    ui.add_space(14.0);
}

// How we talked

/// A tile of the last part of the page: one number, or one for each side, with quiet words under it.
struct Tile {
    title: String,
    /// One value, or mine and theirs with a word under each.
    values: Vec<(String, Option<String>)>,
    /// My share of the talking, for a thin bar under the number.
    share: Option<f32>,
    note: Option<String>,
    /// Where a click goes, in seconds into the recording.
    goes_to: Option<f64>,
}

impl Tile {
    /// The whole tile in one sentence, for whoever listens to the screen. A number that cannot be said is a dash
    /// for the eye, with the reason under it. In the sentence the reason stands where the number would.
    fn said(&self, t: &Strings) -> String {
        let reason = self.note.as_deref().map(|note| note.trim_start_matches(DASH).trim()).unwrap_or_default();
        let is_unknown = |(value, _): &(String, Option<String>)| value == DASH;
        let value = |known: &(String, Option<String>)| match known {
            (_, Some(word)) if is_unknown(known) => format!("{word}: {reason}"),
            (_, None) if is_unknown(known) => reason.to_owned(),
            (value, Some(word)) => format!("{word} {value}"),
            (value, None) => value.clone(),
        };
        let values: Vec<String> = match self.values.iter().all(is_unknown) {
            // Nothing can be said for either side: once is enough.
            true => vec![reason.to_owned()],
            false if self.values.iter().any(is_unknown) => self.values.iter().map(value).collect(),
            false => self.values.iter().map(value).chain(self.note.clone()).collect(),
        };
        fill(&t.named_value, &[("name", &self.title), ("value", &values.join(", "))])
    }
}

/// The tiles: my share, who cut whom short how often, the longest time that one side talked, how fast both talk,
/// and how long I wait before I answer. What cannot be said is not a zero: its tile says why.
fn tiles_of(language: Language, numbers: &Numbers, names: SpeakerNames) -> Vec<Tile> {
    let t = language.strings();
    let percent = |share: f32| format!("{}%", (share * 100.0).round() as u32);
    let share = Tile {
        title: t.overview_i_speak.clone(),
        values: vec![(percent(numbers.my_share), None)],
        share: Some(numbers.my_share),
        note: Some(format!("{} {}", names.others, percent(1.0 - numbers.my_share))),
        goes_to: None,
    };
    let cuts = Tile {
        title: t.analysis_part_interruptions.clone(),
        values: vec![
            (numbers.me.interruptions.len().to_string(), Some(t.analysis_i_cut.clone())),
            (numbers.others.interruptions.len().to_string(), Some(t.analysis_they_cut.clone())),
        ],
        share: None,
        note: None,
        goes_to: None,
    };
    let longest = [(numbers.me.monologue, names.me), (numbers.others.monologue, names.others)];
    let longest = longest.into_iter().filter_map(|(monologue, who)| Some((monologue?, who)));
    let longest: Option<(Monologue, &str)> = longest.max_by(|(a, _), (b, _)| a.seconds.total_cmp(&b.seconds));
    let monologue = Tile {
        title: t.analysis_monologue.clone(),
        values: vec![(longest.map_or(DASH.to_owned(), |(found, _)| language.length(found.seconds)), None)],
        share: None,
        note: longest
            .map(|(found, who)| fill(&t.analysis_monologue_at, &[("who", who), ("time", &text::timestamp(found.at))])),
        goes_to: longest.map(|(found, _)| found.at),
    };
    let pace = |pace: Option<f64>| pace.map_or(DASH.to_owned(), |pace| format!("{pace:.0}"));
    let (mine, theirs) = (numbers.me.pace(), numbers.others.pace());
    let pace = Tile {
        title: t.analysis_pace.clone(),
        values: vec![(pace(mine), Some(names.me.to_owned())), (pace(theirs), Some(names.others.to_owned()))],
        share: None,
        note: (mine.is_none() || theirs.is_none()).then(|| format!("{DASH} {}", t.analysis_pace_unknown)),
        goes_to: None,
    };
    let pause = Tile {
        title: t.analysis_pause.clone(),
        values: vec![(
            numbers
                .answer_after
                .map_or(DASH.to_owned(), |pause| format!("{} {}", tenths(language, pause), t.unit_seconds)),
            None,
        )],
        share: None,
        note: Some(
            if numbers.answer_after.is_some() { &t.analysis_pause_note } else { &t.analysis_pause_unknown }.clone(),
        ),
        goes_to: None,
    };
    vec![share, cuts, monologue, pace, pause]
}

/// What the two tracks say without a model. A recording without two sides has nothing of it, and says why.
fn talked(
    app: &EchoApp,
    ui: &mut Ui,
    entry: &Entry,
    counted: &Counted,
    names: SpeakerNames,
    actions: &mut Vec<Action>,
) {
    const NARROWEST: f32 = 150.0;
    const HEIGHT: f32 = 132.0;
    let t = app.t();
    let palette = colors(ui);
    heading(ui, &t.analysis_how);
    let Some(numbers) = &counted.numbers else {
        let words = if entry.is_meeting() { &t.analysis_one_side } else { &t.analysis_file };
        let width = ui.available_width().min(620.0);
        let height = paragraph(ui, words, font(12.5, Weight::Regular), palette.secondary, width, 18.0).size().y;
        let place = strip(ui, height + 4.0);
        quiet(ui, place.min, width, words, "no sides");
        return;
    };
    let tiles = tiles_of(app.language, numbers, names);
    let room = ui.available_width();
    let fit = (((room + GAP) / (NARROWEST + GAP)).floor() as usize).clamp(2, tiles.len());
    // Five in a row, or three and two: never four and one that is left alone.
    let in_a_row = if fit == 4 { 3 } else { fit };
    let width = (room - (in_a_row - 1) as f32 * GAP) / in_a_row as f32;
    let rows = tiles.len().div_ceil(in_a_row);
    let place = strip(ui, rows as f32 * HEIGHT + (rows - 1) as f32 * GAP);
    for (index, tile) in tiles.iter().enumerate() {
        let (row, column) = ((index / in_a_row) as f32, (index % in_a_row) as f32);
        let min = place.min + vec2(column * (width + GAP), row * (HEIGHT + GAP));
        let at = Rect::from_min_size(min, vec2(width, HEIGHT));
        if self::tile(ui, t, at, index, tile)
            && let Some(seconds) = tile.goes_to
        {
            actions.push(Action::OpenAt(entry.id.clone(), seconds));
        }
    }
}

/// Draws a tile. Returns whether it was clicked: one that leads somewhere is a button.
fn tile(ui: &Ui, t: &Strings, place: Rect, index: usize, tile: &Tile) -> bool {
    const PAD: f32 = 14.0;
    let palette = colors(ui);
    let said = tile.said(t);
    let response = match tile.goes_to {
        Some(_) => clickable(ui, place, ("tile", index), &said).on_hover_text(&t.analysis_show_in_text),
        None => widgets::read_aloud(ui, place, ("tile", index), &said),
    };
    let hover = if tile.goes_to.is_some() { widgets::feedback(ui, &response).hover } else { 0.0 };
    ui.painter().rect_filled(place, radius::LG, widgets::blend(palette.card, palette.highlight, hover * 0.6));
    let (left, width) = (place.left() + PAD, place.width() - 2.0 * PAD);
    // A tile that leads somewhere says so in its corner, as the rows of the list of recordings do.
    let corner = if tile.goes_to.is_some() { 16.0 } else { 0.0 };
    if tile.goes_to.is_some() {
        let tone = widgets::blend(palette.secondary, palette.foreground, hover);
        let at = pos2(place.right() - PAD - 4.0, place.top() + 20.0);
        icon(ui.painter(), at, icons::CARET_RIGHT, 12.0, IconStyle::Bold, tone);
    }
    let title = paragraph(ui, &tile.title, font(12.0, Weight::Medium), palette.secondary, width - corner, 16.0);
    paint(ui.painter(), title, Align2::LEFT_TOP, pos2(left, place.top() + 12.0));
    let mut top = place.top() + 86.0;
    if let [(value, _)] = &tile.values[..] {
        let value = line(ui, value, font(22.0, Weight::Semibold), palette.foreground, width);
        paint(ui.painter(), value, Align2::LEFT_CENTER, pos2(left, place.top() + 66.0));
    } else {
        // A row for each side: its number, and after it whose it is.
        let numbers: Vec<Arc<Galley>> = tile
            .values
            .iter()
            .map(|(value, _)| line(ui, value, font(18.0, Weight::Semibold), palette.foreground, width / 2.0))
            .collect();
        let widest = numbers.iter().map(|number| number.size().x).fold(0.0, f32::max);
        for (row, ((_, word), number)) in tile.values.iter().zip(numbers).enumerate() {
            let y = place.top() + 60.0 + 25.0 * row as f32;
            paint(ui.painter(), number, Align2::LEFT_CENTER, pos2(left, y));
            if let Some(word) = word {
                let word = line(ui, word, font(12.0, Weight::Regular), palette.secondary, width - widest - 10.0);
                paint(ui.painter(), word, Align2::LEFT_CENTER, pos2(left + widest + 10.0, y + 1.0));
            }
        }
        top = place.top() + 60.0 + 25.0 * (tile.values.len() as f32 - 1.0) + 16.0;
    }
    if let Some(mine) = tile.share {
        // Mine and theirs in the two tones of the line above.
        let bar = Rect::from_min_size(pos2(left, top + 2.0), vec2(width, 4.0));
        let split = bar.left() + (bar.width() - 2.0) * mine.clamp(0.0, 1.0);
        ui.painter().rect_filled(bar.with_max_x(split), 2.0, palette.part_me);
        ui.painter().rect_filled(bar.with_min_x(split + 2.0), 2.0, palette.part_others);
        top += 14.0;
    }
    if let Some(note) = &tile.note {
        let note = paragraph(ui, note, font(11.5, Weight::Regular), palette.secondary, width, 15.0);
        paint(ui.painter(), note, Align2::LEFT_TOP, pos2(left, top));
    }
    response.clicked()
}

/// What stands at the foot of the tab: the way to a new look at a recording that has had one. Not while a model is
/// looking or the text is being made, and not where the page offers the same already, next to the moments that the
/// text has lost.
pub fn bottom(app: &mut EchoApp, ui: &mut Ui, area: Rect, entry: &Entry) {
    let t = app.t();
    let is_reading =
        app.studies.get(&entry.id).is_some_and(|study| study.analysis.as_ref().is_some_and(Reading::is_busy));
    let has_lost = app.analysis.counted.as_ref().is_some_and(|counted| {
        std::ptr::eq(&*counted.entry, entry) && counted.checked.as_ref().is_some_and(|checked| checked.lost > 0)
    });
    let can_look = ai::service(&app.settings).is_some() && !is_refining(app, entry);
    if entry.analysis.is_none() || is_reading || has_lost || !can_look {
        return;
    }
    widgets::inside(ui, area, "bottom", |ui| {
        ui.horizontal_centered(|ui| {
            if Button::new(&t.analysis_again, ButtonKind::Quiet).show(ui).clicked() {
                app.act(Action::Analyze(entry.id.clone()));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(who: Speaker, start: f64, end: f64, text: &str) -> Segment {
        Segment { id: format!("{start}"), start_time: start, end_time: end, text: text.into(), speaker: Some(who) }
    }

    /// A model with a short memory cannot hold a long call. Notes about its parts would have none of the words
    /// that a quote needs, so the call is cut between its lines and every part is asked about on its own.
    #[test]
    fn a_recording_that_is_too_long_for_a_model_is_read_in_parts_that_lose_no_line() {
        let phrase = "И какой у вас срок по этой части работы";
        let call: Vec<Segment> =
            (0..600).map(|n| line(Speaker::Others, f64::from(n) * 4.0, f64::from(n) * 4.0 + 3.0, phrase)).collect();
        let size = phrase.len() + 24;
        // From which line to which each part goes, and whether the project is told with the recording.
        let asked = |lines: &[Segment], room: usize| -> (Vec<(usize, usize)>, bool) {
            let (parts, is_whole) = parts_of(lines, room);
            (parts.iter().map(|part| (part.start, part.end)).collect(), is_whole)
        };
        // A model with all the room in the world takes it whole, with its project.
        assert_eq!(asked(&call, 1_500_000), (vec![(0, 600)], true));
        assert_eq!(asked(&call, (600 * size + 16_000) * 3 / 2 + 2), (vec![(0, 600)], true), "just fits");
        // Lines that only fit without the project are told without it, in one piece.
        assert_eq!(asked(&call, (600 * size + 16_000) * 3 / 2 - 2), (vec![(0, 600)], false));
        assert_eq!(asked(&call, (600 * size + 1_000) * 3 / 2 + 2), (vec![(0, 600)], false), "to the last line");
        assert_eq!(asked(&call, (600 * size + 1_000) * 3 / 2 - 2), (vec![(0, 599), (599, 600)], false));
        // One with 24 KB of room is told 15 KB at a time: 159 lines of 94 bytes.
        let (parts, _) = parts_of(&call, 24_000);
        assert_eq!(asked(&call, 24_000), (vec![(0, 159), (159, 318), (318, 477), (477, 600)], false));
        assert!(parts.iter().all(|part| part.len() * size <= 24_000 * 2 / 3 - 1_000));
        // Every line is in one part, and in one only, whatever the room.
        for room in [3_000, 9_999, 45_000, 100_000] {
            let (parts, _) = parts_of(&call, room);
            assert_eq!(parts.first().map(|part| part.start), Some(0), "{room}");
            assert_eq!(parts.last().map(|part| part.end), Some(600), "{room}");
            assert!(parts.windows(2).all(|pair| pair[0].end == pair[1].start && !pair[0].is_empty()), "{room}");
        }
        // A line that is longer than a part is a part of its own, and nothing waits forever.
        let long = [line(Speaker::Me, 0.0, 9.0, &"слово ".repeat(2_000)), line(Speaker::Others, 9.0, 12.0, "Понятно")];
        assert_eq!(asked(&long, 3_000), (vec![(0, 1), (1, 2)], false));
        assert_eq!(asked(&[], 3_000).0, [(0, 0)]);
    }

    #[test]
    fn a_line_of_an_answer_is_read_once_its_line_break_is_there_and_the_last_one_when_the_answer_ends() {
        let whole = "{\"at\": \"00:14\"}\n";
        // Half a line is no line yet, however much of it is there.
        assert_eq!(next_line("{\"at\": \"00:1", false), None);
        assert_eq!(next_line(whole, false), Some(whole));
        // One line at a time, and what follows it waits for its own end.
        assert_eq!(next_line("-\n{\"at\"", false), Some("-\n"));
        assert_eq!(next_line("\n", false), Some("\n"), "an empty line is a line");
        // A model that ends its answer without a line break has still said its last line.
        assert_eq!(next_line("{\"at\": \"00:14\"}", true), Some("{\"at\": \"00:14\"}"));
        assert_eq!(next_line("", true), None, "and an answer that has ended has no line after its last");
    }

    #[test]
    fn a_tile_that_cannot_say_a_number_says_why_in_its_place() {
        let t = Language::Russian.strings();
        let tile = |values: &[(&str, Option<&str>)], note: Option<&str>| Tile {
            title: "Темп, слов в минуту".into(),
            values: values.iter().map(|(value, word)| ((*value).to_owned(), word.map(str::to_owned))).collect(),
            share: None,
            note: note.map(str::to_owned),
            goes_to: None,
        };
        let both = tile(&[("50", Some("Я")), ("52", Some("Собеседники"))], None);
        assert_eq!(both.said(t), "Темп, слов в минуту: Я 50, Собеседники 52");
        let one = tile(&[(DASH, Some("Я")), ("52", Some("Собеседники"))], Some("— меньше минуты речи"));
        assert_eq!(one.said(t), "Темп, слов в минуту: Я: меньше минуты речи, Собеседники 52");
        let none = tile(&[(DASH, Some("Я")), (DASH, Some("Собеседники"))], Some("— меньше минуты речи"));
        assert_eq!(none.said(t), "Темп, слов в минуту: меньше минуты речи");
        let pause = tile(&[(DASH, None)], Some("меньше пяти ответов"));
        assert_eq!(pause.said(t), "Темп, слов в минуту: меньше пяти ответов");
        // A number that is there keeps the words under it.
        let known = tile(&[("2,0 с", None)], Some("половина моих ответов начинается раньше"));
        assert_eq!(known.said(t), "Темп, слов в минуту: 2,0 с, половина моих ответов начинается раньше");
    }

    #[test]
    fn the_line_of_a_call_joins_what_the_eye_could_not_tell_apart() {
        // An hour: lines of one side that are three seconds apart are one stretch, and ten seconds are a gap.
        let call = [
            line(Speaker::Others, 0.0, 10.0, "Добрый день"),
            line(Speaker::Others, 13.0, 20.0, "Начнём"),
            line(Speaker::Me, 21.0, 30.0, "Да"),
            line(Speaker::Others, 40.0, 50.0, "Тогда так"),
        ];
        let seen: Vec<(Option<Speaker>, f64, f64)> =
            stretches(&call, 3600.0).iter().map(|stretch| (stretch.who, stretch.from, stretch.to)).collect();
        assert_eq!(
            seen,
            [(Some(Speaker::Me), 21.0, 30.0), (Some(Speaker::Others), 0.0, 20.0), (Some(Speaker::Others), 40.0, 50.0)]
        );
        // In a call of a minute the same three seconds can be seen.
        assert_eq!(stretches(&call, 60.0).len(), 4);
    }

    #[test]
    fn a_number_with_a_point_is_written_as_the_language_writes_it() {
        assert_eq!(tenths(Language::English, 1.25), "1.2");
        assert_eq!(tenths(Language::Russian, 1.25), "1,2");
        assert_eq!(tenths(Language::Russian, 12.0), "12,0");
    }
}
