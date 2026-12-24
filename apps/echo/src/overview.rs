//! "Обзор": what the recordings add up to, and what is still to do after them. The numbers of a period, a chart of
//! its days, the projects that it went into, and the open tasks from every summary.
//!
//! Nothing is counted here. `echo_core::overview` does that on a thread of its own, whenever the library, the chosen
//! folder or the period has changed, and until it has answered the last numbers stay on the screen.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use echo_core::analysis::Level;
use echo_core::model::Metadata;
use echo_core::overview::{Bar, MONTHS, Numbers, Period, Place, Question, Rated, Task, Tasks, Time, When, task_at};
use echo_core::{Entry, Summary};
use egui::{Align2, CornerRadius, Frame, Galley, Margin, Rect, ScrollArea, Stroke, Ui, pos2, vec2};
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::app::{Access, Action, EchoApp, Mode, View, strip};
use crate::i18n::{Language, Strings, fill};
use crate::markdown::{self, Click};
use crate::settings_window::Section;
use crate::study::Tab;
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, icon, line, paint};
use crate::{ai, drop_zone};

/// Everything that the numbers are counted from, as it was when they were asked for.
pub struct Job {
    pub entries: Vec<Arc<Entry>>,
    pub meta: Metadata,
    pub question: Question,
}

impl Job {
    /// Whether this is still what the numbers have to be counted from. Recordings are compared by where they are
    /// kept, not by what they say: the library hands out new ones whenever something in it has changed.
    fn is_about(&self, entries: &[Arc<Entry>], meta: &Metadata, question: &Question) -> bool {
        self.question == *question
            && self.meta == *meta
            && self.entries.len() == entries.len()
            && self.entries.iter().zip(entries).all(|(one, other)| Arc::ptr_eq(one, other))
    }
}

/// Counts a library. The window never waits for it.
pub type Count = fn(&Job) -> Numbers;

fn count(job: &Job) -> Numbers {
    echo_core::overview::count(job.entries.iter().map(Arc::as_ref), &job.meta, &job.question)
}

/// The thread that counts, one question after the other.
struct Counter {
    jobs: Sender<(Count, Arc<Job>)>,
    counted: Receiver<(Arc<Job>, Numbers)>,
}

impl Counter {
    fn start(ctx: &egui::Context) -> Self {
        let (jobs, waiting) = mpsc::channel::<(Count, Arc<Job>)>();
        let (sender, counted) = mpsc::channel();
        let ctx = ctx.clone();
        let work = move || {
            while let Ok(mut asked) = waiting.recv() {
                // Whatever was asked before the last question is out of date before it is counted.
                while let Ok(newer) = waiting.try_recv() {
                    asked = newer;
                }
                let (count, job) = asked;
                let numbers = count(&job);
                if sender.send((job, numbers)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        };
        std::thread::Builder::new().name("overview".into()).spawn(work).expect("the system allows one more thread");
        Self { jobs, counted }
    }
}

/// A task that was ticked here, or unticked again, since the list of tasks was opened.
struct Touched {
    line: usize,
    text: String,
    is_done: bool,
}

/// What "Обзор" remembers between two pictures.
pub struct Overview {
    /// How far back the numbers look. Kept while Echo runs, and not in the settings.
    pub period: Period,
    /// Where this computer is. Tests are somewhere else.
    pub zone: Option<TimeZone>,
    /// Counts the library, on a thread of its own. Tests put a slow one in its place.
    pub count: Count,
    counter: Option<Counter>,
    /// What was asked last, and whether the answer has come.
    asked: Option<(Arc<Job>, bool)>,
    /// The last answer, and the question that it answers.
    counted: Option<(Question, Arc<Numbers>)>,
    /// Since when there is nothing to show, in seconds of the interface clock.
    waiting: Option<f64>,
    /// The tasks that were ticked or unticked here, by recording. They stay in the list in their places until it is
    /// opened anew, so that a slip can be taken back.
    touched: HashMap<String, Vec<Touched>>,
    /// How many recordings with tasks are listed. More of them wait behind a button.
    listed: usize,
}

/// How many recordings with tasks the list begins with, and how many more a click adds.
const LISTED: usize = 30;

impl Default for Overview {
    fn default() -> Self {
        Self {
            period: Period::default(),
            zone: None,
            count,
            counter: None,
            asked: None,
            counted: None,
            waiting: None,
            touched: HashMap::new(),
            listed: LISTED,
        }
    }
}

impl Overview {
    /// The numbers on the screen are out of date, or there are none yet, and new ones are being counted.
    pub fn is_counting(&self) -> bool {
        self.asked.as_ref().is_some_and(|(_, is_answered)| !is_answered)
    }

    /// The numbers on the screen are those of the library as it is now: there are some, and no newer ones are on
    /// their way. A library that was just opened has none until the overview has been looked at and has counted.
    #[doc(hidden)]
    pub fn has_counted(&self) -> bool {
        self.counted.is_some() && !self.is_counting()
    }

    /// The mode is left. What was ticked is settled, and nothing of the library is held on to: the numbers stay,
    /// to be shown at once on the way back, while they are counted anew.
    pub(crate) fn leave(&mut self) {
        self.settle();
        self.asked = None;
    }

    /// Another library is opened. Nothing that was counted is true of it.
    pub(crate) fn forget(&mut self) {
        self.leave();
        (self.counter, self.counted, self.waiting) = (None, None, None);
    }

    /// The list of tasks begins anew: without the ticked ones, and at its usual length.
    fn settle(&mut self) {
        self.touched.clear();
        self.listed = LISTED;
    }

    /// Takes the numbers that have been counted, and asks for new ones if something that they depend on has changed.
    fn follow(&mut self, entries: &[Arc<Entry>], meta: &Metadata, question: Question, ctx: &egui::Context) {
        while let Some(counter) = &self.counter
            && let Ok((job, numbers)) = counter.counted.try_recv()
        {
            if let Some((asked, is_answered)) = &mut self.asked {
                *is_answered |= Arc::ptr_eq(asked, &job);
            }
            self.counted = Some((job.question.clone(), Arc::new(numbers)));
        }
        if let Some((asked, _)) = &self.asked {
            if asked.is_about(entries, meta, &question) {
                return;
            }
            // Another folder or another period has another list of tasks.
            if asked.question.scope != question.scope || asked.question.period != question.period {
                self.settle();
            }
        }
        let job = Arc::new(Job { entries: entries.to_vec(), meta: meta.clone(), question });
        let counter = self.counter.get_or_insert_with(|| Counter::start(ctx));
        let _ = counter.jobs.send((self.count, job.clone()));
        self.asked = Some((job, false));
    }
}

/// Between the edge of the screen and what stands on it.
const PAD: f32 = 24.0;
/// The row with the name of the mode and the period.
const HEAD: f32 = 64.0;
/// From this width on the tasks stand in a column of their own, where they are seen without scrolling.
const TWO_COLUMNS: f32 = 920.0;
/// That column, as narrow and as wide as it gets.
const TASKS: RangeInclusive<f32> = 320.0..=440.0;
/// Rows of numbers that are wider than this are hard to follow from one end to the other.
const WIDEST: f32 = 1000.0;
/// Between two parts of the screen.
const BETWEEN: f32 = 28.0;
/// Between two things that belong together.
const GAP: f32 = 12.0;
/// Where a number has nothing to say.
const DASH: &str = "—";

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    if app.access != Access::Open {
        return unopened(app, ui);
    }
    let question = Question {
        scope: app.sidebar.folder.clone(),
        period: app.overview.period,
        today: app.today(),
        zone: app.overview.zone.clone().unwrap_or_else(TimeZone::system),
    };
    app.overview.follow(&app.entries, &app.meta, question, ui.ctx());
    let Some((asked, numbers)) = app.overview.counted.clone() else { return counting(app, ui) };
    app.overview.waiting = None;
    if numbers.in_scope == 0 {
        return nothing_recorded(app, ui, &asked);
    }

    let palette = colors(ui);
    let area = ui.max_rect();
    let (main, side) = if area.width() >= TWO_COLUMNS {
        let width = (area.width() * 0.36).clamp(*TASKS.start(), *TASKS.end());
        let (main, side) = area.split_left_right_at_x(area.right() - width);
        (main, Some(side))
    } else {
        (area, None)
    };
    let (top, body) = main.split_top_bottom_at_y(main.top() + HEAD);
    head(app, ui, top, &asked);
    widgets::inside(ui, body, "numbers", |ui| {
        ScrollArea::vertical().id_salt("overview").auto_shrink(false).show(ui, |ui| {
            padded(ui, PAD, WIDEST, |ui| {
                tiles(app, ui, &numbers, asked.period);
                ui.add_space(BETWEEN);
                match asked.period.days().filter(|_| numbers.recordings == 0) {
                    Some(days) => nothing_in_period(app, ui, days),
                    None => {
                        // How tense the calls were, once a model has looked at one of them. Its lines are named in
                        // the margin of the chart, where no dot can lie on a name: so that margin makes room.
                        let levels = (!numbers.rated.is_empty()).then(|| level_names(app, ui));
                        let least = levels.iter().flatten().map(|name| name.size().x).fold(0.0, f32::max);
                        let plot = chart(app, ui, &numbers, asked.period, least);
                        if let Some(levels) = levels {
                            ui.add_space(BETWEEN);
                            tension(app, ui, &numbers, plot, levels);
                        }
                        // A library without a folder has nothing to tell apart.
                        if numbers.places.iter().any(|place| place.folder.is_some()) {
                            ui.add_space(BETWEEN);
                            places(app, ui, &numbers);
                        }
                    }
                }
                if side.is_none() {
                    ui.add_space(BETWEEN);
                    let row = strip(ui, 40.0);
                    tasks_head(app, ui, row, &numbers);
                    tasks(app, ui, &numbers, false);
                }
            });
            ui.add_space(PAD);
        });
    });
    if let Some(side) = side {
        ui.painter().rect_filled(side, 0, palette.chrome);
        ui.painter().vline(side.left() + 0.5, side.y_range(), Stroke::new(1.0, palette.border));
        let (top, list) = side.split_top_bottom_at_y(side.top() + HEAD);
        tasks_head(app, ui, top.shrink2(vec2(16.0, 0.0)), &numbers);
        widgets::inside(ui, list, "tasks", |ui| tasks(app, ui, &numbers, true));
    }
}

/// The same words with the last two of them kept together. A sentence that breaks before its last word leaves that
/// word alone in a line, and a line of one short word is read as a mistake.
fn bound(words: &str) -> String {
    match words.rsplit_once(' ') {
        Some((before, last)) if before.contains(' ') => format!("{before}\u{a0}{last}"),
        _ => words.to_owned(),
    }
}

/// What a column holds, with air at both of its sides.
fn padded(ui: &mut Ui, pad: f32, widest: f32, content: impl FnOnce(&mut Ui)) {
    let width = (ui.available_width() - 2.0 * pad).min(widest);
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(width);
            content(ui);
        });
    });
}

// What is shown in the place of the numbers

/// The library is not open: it is still being read, or it cannot be read at all. The list next to the screen says
/// the same, but the list may be put away.
pub(crate) fn unopened(app: &EchoApp, ui: &Ui) {
    let t = app.t();
    match &app.access {
        Access::Closed(reason) => {
            drop_zone::message(ui, ui.max_rect(), &t.library_closed, reason);
        }
        Access::Opening(since) => wait(ui, since.unwrap_or(f64::INFINITY), &t.opening_library),
        Access::Open => {}
    }
}

/// The library is open, and its recordings are being counted for the first time.
fn counting(app: &mut EchoApp, ui: &Ui) {
    let now = ui.input(|input| input.time);
    let since = *app.overview.waiting.get_or_insert(now);
    wait(ui, since, &app.t().overview_counting);
}

/// Something takes a moment: a turning sign and a few quiet words, once the moment is long enough to be noticed.
fn wait(ui: &Ui, since: f64, words: &str) {
    let palette = colors(ui);
    let area = ui.max_rect();
    // Usually this takes a few milliseconds, and a sign that flashes by would only disturb.
    if ui.input(|input| input.time) - since < 0.3 {
        return ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    widgets::spinner(ui, area.center() - vec2(0.0, 34.0), 22.0, palette.secondary);
    let width = (area.width() - 48.0).min(340.0);
    let text = widgets::centered(ui, words, font(14.0, Weight::Regular), palette.secondary, width, 21.0);
    let place = paint(ui.painter(), text, Align2::CENTER_TOP, area.center());
    widgets::read_aloud(ui, place, "waiting", words);
}

/// Nothing has been recorded yet, in the whole library or in the chosen folder: what the mode is for, and the way
/// to the first recording. A call that is begun from here goes into the folder that is chosen.
fn nothing_recorded(app: &mut EchoApp, ui: &Ui, asked: &Question) {
    let t = app.t();
    let area = ui.max_rect();
    let folder = asked.scope.as_deref().and_then(|id| app.meta.folder(id));
    let title = match folder {
        Some(folder) => fill(&t.overview_empty_folder, &[("name", &folder.name)]),
        None => t.overview_empty_title.clone(),
    };
    let bottom = drop_zone::message(ui, area, &title, &bound(&t.overview_empty_hint));
    let button = Button::new(&t.overview_record_call, ButtonKind::Primary);
    let place = Rect::from_center_size(pos2(area.center().x, bottom + 38.0), vec2(button.width(ui).max(190.0), 36.0));
    if button.show_in(ui, place).clicked() {
        app.act(Action::Switch(Mode::Live));
    }
}

/// There are recordings, but none in the days of the period. The tiles above say so in numbers, and this says it
/// in words, where the chart would be.
fn nothing_in_period(app: &mut EchoApp, ui: &mut Ui, days: i32) {
    let t = app.t();
    let place = strip(ui, 210.0);
    let title = fill(&t.overview_none_in_period, &[("n", &days.to_string())]);
    let above = place.with_max_y(place.bottom() - 56.0);
    let bottom = drop_zone::message(ui, above, &title, &bound(&t.overview_none_hint));
    let button = Button::new(&t.overview_show_all_time, ButtonKind::Outline);
    let place = Rect::from_center_size(pos2(place.center().x, bottom + 36.0), vec2(button.width(ui), 32.0));
    if button.show_in(ui, place).clicked() {
        app.overview.period = Period::All;
    }
}

// The head

fn period_name(t: &Strings, period: Period) -> &str {
    match period {
        Period::Week => &t.period_week,
        Period::Month => &t.period_month,
        Period::All => &t.period_all,
    }
}

/// The name of the mode, which recordings the numbers are about, and how far back they look.
fn head(app: &mut EchoApp, ui: &Ui, row: Rect, asked: &Question) {
    let t = app.t();
    let palette = colors(ui);
    let y = row.center().y;
    // From the right edge inwards: the period, which always stands at the same place, above the right edge of the
    // numbers. In a very wide window those do not reach the edge of the screen.
    let periods = Period::ALL.map(|period| (period, period_name(t, period), 0));
    let right = (row.right() - PAD).min(row.left() + PAD + WIDEST);
    let left = right - widgets::tabs_width(ui, &periods);
    if let (Some(period), _) = widgets::tabs(ui, pos2(left, y), app.overview.period, &periods) {
        app.overview.period = period;
    }
    let room = left - 16.0 - row.left() - PAD;
    let title = line(ui, &t.mode_overview, font(20.0, Weight::Semibold), palette.foreground, room);
    let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(row.left() + PAD, y));
    // The project chooser says which folder is chosen, but the list with the chooser may be put away.
    let folder = asked.scope.as_deref().and_then(|id| app.meta.folder(id));
    let scope = folder.map_or(t.all_records.as_str(), |folder| folder.name.as_str());
    let words = line(ui, scope, font(13.0, Weight::Regular), palette.secondary, room - title.width() - 10.0);
    // A little lower than the middle, so that the small letters stand on the line of the large ones.
    let words = paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(title.right() + 10.0, y + 2.0));
    let said = fill(&t.named_value, &[("name", &t.mode_overview), ("value", scope)]);
    widgets::read_aloud(ui, title.union(words), "about", &said);
}

// The tiles

/// Four tiles stand in a row while each of them is at least this wide. In less room they stand two by two.
const TILE_NARROWEST: f32 = 168.0;
/// A tile with two lines of quiet words under its number. Words that take more lines make every tile higher.
const TILE_HEIGHT: f32 = 116.0;
/// Between the edge of a tile and what is written on it.
const TILE_PAD: f32 = 14.0;
/// How large the number of a tile is written.
const TILE_VALUE: f32 = 22.0;
/// Where the quiet words of a tile begin, from its upper edge, and how far apart their lines are.
const TILE_NOTES: f32 = 72.5;
const TILE_LINE: f32 = 17.0;

/// One number of the period, and what is said quietly under it.
struct Tile<'a> {
    title: &'a str,
    value: String,
    /// Who is heard how much, for a thin bar under the number.
    split: Option<Time>,
    notes: Vec<String>,
}

impl Tile<'_> {
    /// The whole tile in one sentence, for whoever listens to the screen: "Записи: 7, из них 1 созвон".
    fn said(&self, t: &Strings) -> String {
        let value = std::iter::once(&self.value).chain(&self.notes).map(String::as_str).collect::<Vec<_>>().join(", ");
        fill(&t.named_value, &[("name", self.title), ("value", &value)])
    }
}

/// A share in hundredths, and as people write it: "41%".
fn hundredths(share: f32) -> u32 {
    (share * 100.0).round() as u32
}

fn percent(share: f32) -> String {
    format!("{}%", hundredths(share))
}

/// A length of time as round as a sum should be said: without seconds once it has minutes, and without minutes
/// from a hundred hours on. The sum of a week is not a matter of seconds, nor that of some years one of minutes.
fn rounded(seconds: f64) -> f64 {
    const MINUTE: f64 = 60.0;
    const HOUR: f64 = 3600.0;
    match seconds {
        _ if seconds >= 100.0 * HOUR - MINUTE / 2.0 => (seconds / HOUR).round() * HOUR,
        _ if seconds >= MINUTE => (seconds / MINUTE).round() * MINUTE,
        _ => seconds,
    }
}

/// How the number of recordings has changed against the stretch of the same length before the period.
fn change(t: &Strings, period: Period, now: usize, before: Option<usize>) -> Option<String> {
    let before = before?;
    let (changed, same) = match period {
        Period::Week => (&t.overview_change_week, &t.overview_same_week),
        Period::Month => (&t.overview_change_month, &t.overview_same_month),
        Period::All => return None,
    };
    match now.cmp(&before) {
        // Nothing then and nothing now is no news.
        Ordering::Equal => (now > 0).then(|| same.clone()),
        Ordering::Greater => Some(fill(changed, &[("change", &format!("+{}", now - before))])),
        Ordering::Less => Some(fill(changed, &[("change", &format!("\u{2212}{}", before - now))])),
    }
}

/// The four tiles: recordings, time, my share of the talking, and the open tasks.
fn tiles_of(language: Language, numbers: &Numbers, period: Period) -> [Tile<'static>; 4] {
    let t = language.strings();
    let counted = |text: &str, n: usize| fill(text, &[("n", &n.to_string())]);

    let mut about = Vec::new();
    if numbers.recordings > 0 && numbers.calls != numbers.recordings {
        about.push(match numbers.calls {
            0 => t.overview_no_calls.clone(),
            calls => counted(&t.overview_calls_among, calls),
        });
    }
    about.extend(change(t, period, numbers.recordings, numbers.before));
    let recordings =
        Tile { title: &t.overview_recordings, value: numbers.recordings.to_string(), split: None, notes: about };

    let total = numbers.time.total();
    // The average of one recording is that recording again.
    let average = (numbers.recordings > 1 && total > 0.0).then(|| {
        let length = language.length(rounded(total / numbers.recordings as f64));
        fill(&t.overview_average, &[("length", &length)])
    });
    let value = if total > 0.0 { language.length(rounded(total)) } else { DASH.to_owned() };
    let time = Tile { title: &t.overview_time, value, split: None, notes: average.into_iter().collect() };

    let share = numbers.time.my_share();
    let speak = Tile {
        title: &t.overview_i_speak,
        value: share.map_or(DASH.to_owned(), percent),
        // The tile is about the calls with two sides, and so is its bar: what has no sides is left out of it.
        split: share.map(|_| Time { unsplit: 0.0, ..numbers.time }),
        notes: vec![match share {
            Some(_) => counted(&t.overview_share_calls, numbers.two_sided),
            None => t.overview_no_sides.clone(),
        }],
    };

    let open = numbers.open_tasks();
    let tasks = match numbers.summaries {
        // Without a summary nobody knows whether anything is to do. That is not the same as nothing to do.
        0 => Tile {
            title: &t.overview_open_tasks,
            value: DASH.to_owned(),
            split: None,
            notes: vec![t.overview_no_summaries.clone()],
        },
        _ => {
            let from = (open > 0).then(|| counted(&t.overview_tasks_from, numbers.recordings_with_open_tasks()));
            let notes = from.into_iter().chain([t.overview_all_time.clone()]).collect();
            Tile { title: &t.overview_open_tasks, value: open.to_string(), split: None, notes }
        }
    };
    [recordings, time, speak, tasks]
}

/// The tiles in a row, or two by two where a row would make them too narrow. Quiet words that do not fit into one
/// line of a narrow tile take another one, and then every tile is as high as the highest of them.
fn tiles(app: &EchoApp, ui: &mut Ui, numbers: &Numbers, period: Period) {
    let palette = colors(ui);
    let tiles = tiles_of(app.language, numbers, period);
    let in_a_row = if ui.available_width() >= 4.0 * TILE_NARROWEST + 3.0 * GAP { 4 } else { 2 };
    let width = (ui.available_width() - (in_a_row - 1) as f32 * GAP) / in_a_row as f32;
    let small = font(12.0, Weight::Regular);
    let written = |note: &String| {
        widgets::paragraph(ui, &bound(note), small.clone(), palette.secondary, width - 2.0 * TILE_PAD, TILE_LINE)
    };
    let notes: Vec<Vec<Arc<Galley>>> = tiles.iter().map(|tile| tile.notes.iter().map(written).collect()).collect();
    let needed = |(tile, notes): (&Tile, &Vec<Arc<Galley>>)| {
        let bar = if tile.split.is_some() { TILE_LINE } else { 0.0 };
        TILE_HEIGHT - 2.0 * TILE_LINE + bar + notes.iter().map(|note| note.size().y).sum::<f32>()
    };
    let height = tiles.iter().zip(&notes).map(needed).fold(TILE_HEIGHT, f32::max);
    let rows = tiles.len().div_ceil(in_a_row);
    let place = strip(ui, rows as f32 * height + (rows - 1) as f32 * GAP);
    for (index, (tile, notes)) in tiles.iter().zip(notes).enumerate() {
        let (row, column) = ((index / in_a_row) as f32, (index % in_a_row) as f32);
        let min = place.min + vec2(column * (width + GAP), row * (height + GAP));
        self::tile(ui, Rect::from_min_size(min, vec2(width, height)), index, tile, notes, app.t());
    }
}

fn tile(ui: &Ui, place: Rect, index: usize, tile: &Tile, notes: Vec<Arc<Galley>>, t: &Strings) {
    let palette = colors(ui);
    ui.painter().rect_filled(place, radius::LG, palette.card);
    let (left, width) = (place.left() + TILE_PAD, place.width() - 2.0 * TILE_PAD);
    let title = line(ui, tile.title, font(12.0, Weight::Medium), palette.secondary, width);
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(left, place.top() + 22.0));
    let value = line(ui, &tile.value, font(TILE_VALUE, Weight::Semibold), palette.foreground, width);
    paint(ui.painter(), value, Align2::LEFT_CENTER, pos2(left, place.top() + 51.0));
    let mut top = place.top() + TILE_NOTES;
    if let Some(time) = &tile.split {
        thin_bar(ui, Rect::from_min_size(pos2(left, top + TILE_LINE / 2.0 - 2.0), vec2(width, 4.0)), time);
        top += TILE_LINE;
    }
    for note in notes {
        top = paint(ui.painter(), note, Align2::LEFT_TOP, pos2(left, top)).bottom();
    }
    // A tile is painted. Whoever listens to the screen hears it as one sentence.
    widgets::read_aloud(ui, place, ("tile", index), &tile.said(t));
}

// Bars in parts

/// Where the parts of a bar begin and end along its length, the first one at 0. Between two parts lies a gap of the
/// ground that they are on: that, and not a line around them, is what keeps two tones apart. A part that is there at
/// all can be seen, a minute next to an hour as well. In a bar that is too short for all of this the parts just
/// share its length.
fn split(parts: [f64; 3], room: f32) -> [(f32, f32); 3] {
    const BETWEEN: f32 = 2.0;
    const LEAST: f32 = 2.0;
    let mut places = [(0.0, 0.0); 3];
    let total: f64 = parts.iter().sum();
    let there = parts.iter().filter(|part| **part > 0.0).count() as f32;
    if total <= 0.0 || room <= 0.0 {
        return places;
    }
    let is_roomy = room >= there * LEAST + (there - 1.0) * BETWEEN;
    let gap = if is_roomy { BETWEEN } else { 0.0 };
    let free = room - gap * (there - 1.0);
    let mut lengths = parts.map(|part| free * (part / total) as f32);
    if is_roomy {
        // What a small part is given, the largest one gives up.
        let mut given = 0.0;
        for (length, part) in lengths.iter_mut().zip(parts) {
            if part > 0.0 && *length < LEAST {
                given += LEAST - *length;
                *length = LEAST;
            }
        }
        if let Some(largest) = lengths.iter_mut().max_by(|one, other| one.total_cmp(other)) {
            *largest -= given;
        }
    }
    let mut from = 0.0;
    for (place, (length, part)) in places.iter_mut().zip(lengths.into_iter().zip(parts)) {
        if part > 0.0 {
            *place = (from, from + length);
            from += length + gap;
        }
    }
    places
}

/// A thin bar in parts, from the left: my part, the part of the others, and what has no sides.
fn thin_bar(ui: &Ui, place: Rect, time: &Time) {
    let palette = colors(ui);
    let tones = [palette.part_me, palette.part_others, palette.part_unsplit];
    let parts = split([time.mine, time.others, time.unsplit], place.width());
    for ((from, to), tone) in parts.into_iter().zip(tones).filter(|((from, to), _)| to > from) {
        let part = Rect::from_x_y_ranges(place.left() + from..=place.left() + to, place.y_range());
        ui.painter().rect_filled(part, place.height() / 2.0, tone);
    }
}

// The chart

/// How high the bars can get.
const PLOT: f32 = 148.0;
/// Under the bars, for the names of the days.
const AXIS: f32 = 24.0;

/// The name of a part of the screen, with a quiet word after it. Returns where the words end, and the row.
fn section(ui: &mut Ui, title: &str, note: Option<&str>) -> (f32, Rect) {
    let palette = colors(ui);
    let row = strip(ui, 28.0);
    let y = row.top() + 10.0;
    let name = line(ui, title, font(13.0, Weight::Semibold), palette.secondary, row.width());
    let mut place = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left(), y));
    widgets::read_aloud(ui, place, ("section", title), title);
    if let Some(note) = note {
        let words = line(ui, note, font(12.0, Weight::Regular), palette.secondary, row.right() - place.right() - 10.0);
        place = paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(place.right() + 10.0, y));
        widgets::read_aloud(ui, place, ("note", title), note);
    }
    (place.right(), row)
}

/// The three tones of a bar by name, in the order in which they lie in it. The legend stands at the right end of
/// the row of the title, or in a row of its own where that one is too narrow.
fn legend(ui: &mut Ui, t: &Strings, taken: f32, row: Rect) {
    const SWATCH: f32 = 8.0;
    let palette = colors(ui);
    let names = [
        (palette.part_me, &t.speaker_me, None),
        (palette.part_others, &t.speaker_others, None),
        (palette.part_unsplit, &t.overview_unsplit, Some(&t.overview_unsplit_hint)),
    ];
    let texts = names.map(|(_, name, _)| line(ui, name, font(12.0, Weight::Regular), palette.secondary, 240.0));
    let width = texts.iter().map(|text| SWATCH + 6.0 + text.size().x).sum::<f32>() + 16.0 * 2.0;
    let (mut left, y) = if taken + 24.0 + width <= row.right() {
        (row.right() - width, row.top() + 10.0)
    } else {
        let own = strip(ui, 24.0);
        (own.left(), own.top() + 8.0)
    };
    for ((tone, name, hint), text) in names.into_iter().zip(texts) {
        let swatch = Rect::from_center_size(pos2(left + SWATCH / 2.0, y), vec2(SWATCH, SWATCH));
        ui.painter().rect_filled(swatch, 2.0, tone);
        let place = paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(swatch.right() + 6.0, y));
        let said = widgets::read_aloud(ui, swatch.union(place).expand2(vec2(2.0, 4.0)), ("legend", name), name);
        if let Some(hint) = hint {
            // What the third tone is made of takes a sentence, and a sentence has no room in a legend.
            said.on_hover_text(hint);
        }
        left = place.right() + 16.0;
    }
}

/// The lines across the chart: a round length of time, and how many of them reach the longest bar.
#[derive(Debug, PartialEq)]
struct Scale {
    step: f64,
    steps: usize,
}

impl Scale {
    /// The top of the chart, in seconds.
    fn top(&self) -> f64 {
        self.step * self.steps as f64
    }

    /// The round step that needs at most four lines to reach the longest bar.
    fn of(longest: f64) -> Self {
        const MINUTE: f64 = 60.0;
        const HOUR: f64 = 3600.0;
        let steps = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0].map(|minutes| minutes * MINUTE);
        let hours = [1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 24.0].map(|hours| hours * HOUR);
        let is_enough = |step: &f64| longest <= step * 4.0;
        // Beyond four days in one bar the steps double until they are long enough.
        let days = std::iter::successors(Some(48.0 * HOUR), |step| Some(step * 2.0)).take(64);
        let step = steps.into_iter().chain(hours).chain(days).find(is_enough).unwrap_or(HOUR);
        Self { step, steps: ((longest / step).ceil() as usize).clamp(1, 4) }
    }
}

/// One of the names in a list of a language file, where a bar stands between two names.
fn listed_name(list: &str, index: i8) -> &str {
    list.split('|').nth(index.max(0) as usize).unwrap_or_default()
}

fn weekday(t: &Strings, day: Date) -> &str {
    listed_name(&t.weekdays_short, day.weekday().to_monday_zero_offset())
}

/// So many recordings, so long, and my share of the talking where it can be measured: "3 записи, 2 ч 10 мин, я
/// говорю 41%".
fn summed_up(language: Language, recordings: usize, time: &Time) -> String {
    let t = language.strings();
    let number = fill(&t.recordings_count, &[("n", &recordings.to_string())]);
    let length = (time.total() > 0.0).then(|| language.length(rounded(time.total())));
    let share = time.my_share().map(|mine| hundredths(mine).to_string());
    let share = share.map(|mine| fill(&t.overview_i_speak_share, &[("percent", &mine)]));
    [Some(number), length, share].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// What a bar says to a pointer that rests on it, and to whoever listens to the screen: "Вт, 22 декабря: 3 записи,
/// 2 ч 10 мин, я говорю 41%". The tones of a bar are never the only thing that tells.
fn bar_words(language: Language, bar: &Bar) -> String {
    let t = language.strings();
    let when = match bar.when {
        When::Day(day) => {
            let month = listed_name(&t.months_in_dates, day.month() - 1);
            fill(&t.overview_day, &[("weekday", weekday(t, day)), ("day", &day.day().to_string()), ("month", month)])
        }
        When::Month { year, month } => {
            fill(&t.overview_month, &[("month", listed_name(&t.months, month - 1)), ("year", &year.to_string())])
        }
    };
    let what = match bar.recordings {
        0 => t.overview_nothing.clone(),
        recordings => summed_up(language, recordings, &bar.time),
    };
    fill(&t.named_value, &[("name", &when), ("value", &what)])
}

/// What stands under the bars. Not every bar has room for a name: every `every`th one has, counted back from the
/// last, so that today or this month is always named. A name says its month, or its year, where that is another
/// one than in the name before it.
fn axis_names(t: &Strings, bars: &[Bar], every: usize) -> Vec<Option<String>> {
    let mut before = None;
    let name = |(index, bar): (usize, &Bar)| {
        if !(bars.len() - 1 - index).is_multiple_of(every.max(1)) {
            return None;
        }
        let name = match bar.when {
            // A week is read by its days.
            When::Day(day) if bars.len() <= 7 => format!("{} {}", weekday(t, day), day.day()),
            When::Day(day) => match before {
                Some(When::Day(last)) if last.month() == day.month() => day.day().to_string(),
                _ => format!("{} {}", day.day(), listed_name(&t.months_short, day.month() - 1)),
            },
            When::Month { year, month } => match before {
                Some(When::Month { year: last, .. }) if last == year => {
                    listed_name(&t.months_short, month - 1).to_owned()
                }
                _ => format!("{} {year}", listed_name(&t.months_short, month - 1)),
            },
        };
        before = Some(bar.when);
        Some(name)
    };
    bars.iter().enumerate().map(name).collect()
}

/// One bar for every day of the period, or for every month of all time. A bar is as high as the time that was
/// recorded then, and from the line upwards it says who was heard: me, the others, and what has no sides. Returns
/// where the bars stand, for whatever is drawn under them day by day. `least` is how wide the names in the margin
/// may be at least: what is drawn under the chart names its own lines there.
fn chart(app: &EchoApp, ui: &mut Ui, numbers: &Numbers, period: Period, least: f32) -> Rect {
    let t = app.t();
    let palette = colors(ui);
    let title = if period == Period::All { &t.overview_by_months } else { &t.overview_by_days };
    let cut = numbers.is_cut.then(|| fill(&t.overview_months_cut, &[("n", &MONTHS.to_string())]));
    let (taken, row) = section(ui, title, cut.as_deref());
    legend(ui, t, taken, row);

    let small = font(11.0, Weight::Regular);
    let place = strip(ui, 8.0 + PLOT + AXIS);
    let scale = Scale::of(numbers.bars.iter().map(|bar| bar.time.total()).fold(0.0, f64::max));
    let marks: Vec<_> = (1..=scale.steps)
        .map(|step| {
            let seconds = scale.step * step as f64;
            (seconds, line(ui, &app.language.length(seconds), small.clone(), palette.secondary, 120.0))
        })
        .collect();
    // The lines are named at their left end, in a margin that is as wide as the longest of the names.
    let margin = marks.iter().map(|(_, name)| name.size().x).fold(least, f32::max) + 10.0;
    let plot = Rect::from_min_max(place.min + vec2(margin, 8.0), pos2(place.right(), place.top() + 8.0 + PLOT));
    for (seconds, name) in marks {
        let y = (plot.bottom() - plot.height() * (seconds / scale.top()) as f32).round();
        ui.painter().hline(plot.x_range(), y - 0.5, Stroke::new(1.0, palette.border));
        paint(ui.painter(), name, Align2::RIGHT_CENTER, pos2(plot.left() - 10.0, y));
    }
    ui.painter().hline(plot.x_range(), plot.bottom() - 0.5, Stroke::new(1.0, palette.border_strong));

    let slot = plot.width() / numbers.bars.len().max(1) as f32;
    // A bar never fills its place: what is left over is the air between two of them.
    let thick = (slot - (slot * 0.3).max(2.0)).clamp(2.0, 24.0);
    let tones = [palette.part_me, palette.part_others, palette.part_unsplit];
    for (index, bar) in numbers.bars.iter().enumerate() {
        let left = plot.left() + slot * index as f32;
        // The whole place of a bar answers to the pointer, down to its name: a thin bar is hard to hit.
        let reach = Rect::from_min_max(pos2(left, plot.top()), pos2(left + slot, place.bottom()));
        let said = bar_words(app.language, bar);
        let response = widgets::read_aloud(ui, reach, ("bar", index), &said);
        if response.hovered() {
            let lit = reach.with_max_y(plot.bottom());
            ui.painter().rect_filled(lit, radius::SM, palette.highlight.gamma_multiply(0.5));
        }
        response.on_hover_text(&said);
        let total = bar.time.total();
        if total <= 0.0 {
            continue;
        }
        let height = (plot.height() * (total / scale.top()) as f32).max(2.0);
        let parts = split([bar.time.mine, bar.time.others, bar.time.unsplit], height);
        let last = parts.iter().rposition(|(from, to)| to > from);
        let x = left + slot / 2.0;
        for (number, ((from, to), tone)) in parts.into_iter().zip(tones).enumerate() {
            if to <= from {
                continue;
            }
            let part =
                Rect::from_x_y_ranges(x - thick / 2.0..=x + thick / 2.0, plot.bottom() - to..=plot.bottom() - from);
            // Round where the bar ends, and square where it stands on the line.
            let round = if Some(number) == last { (thick / 2.0).min(to - from).min(4.0) as u8 } else { 0 };
            ui.painter().rect_filled(part, CornerRadius { nw: round, ne: round, sw: 0, se: 0 }, tone);
        }
    }

    let every = match period {
        Period::Week => 1,
        // A name a week, on the day of the week that today is.
        Period::Month => 7,
        // As many names as have room side by side.
        Period::All => {
            let widest = axis_names(t, &numbers.bars, 1).into_iter().flatten();
            let widest = widest.map(|name| line(ui, &name, small.clone(), palette.secondary, 120.0).size().x);
            ((widest.fold(0.0, f32::max) + 12.0) / slot).ceil() as usize
        }
    };
    for (index, name) in axis_names(t, &numbers.bars, every).into_iter().enumerate() {
        let Some(name) = name else { continue };
        let name = line(ui, &name, small.clone(), palette.secondary, 120.0);
        let half = name.size().x / 2.0;
        // The first and the last name stay inside the chart, also where their bars stand at its edges.
        let x = (plot.left() + slot * (index as f32 + 0.5)).clamp(place.left() + half, place.right() - half);
        paint(ui.painter(), name, Align2::CENTER_CENTER, pos2(x, plot.bottom() + 13.0));
    }
    plot
}

// How tense the calls were

/// How high the dots of the calls can stand.
const TENSION_PLOT: f32 = 84.0;
/// A call among the most tense ones.
const TENSE_ROW: f32 = 32.0;

/// A call in one sentence, for a pointer that rests on it and for whoever listens: "Созвон о сроках, 22.12.2026:
/// 71 из 100, напряжённо".
fn rated_words(language: Language, call: &Rated) -> String {
    let t = language.strings();
    let day = call.day.map(|day| language.date(day));
    let name = [Some(call.name.clone()), day].into_iter().flatten().collect::<Vec<_>>().join(", ");
    let score = fill(&t.analysis_out_of, &[("n", &call.score.to_string())]);
    let level = match Level::of(call.score) {
        Level::Calm => &t.analysis_calm,
        Level::Working => &t.analysis_working,
        Level::Tense => &t.analysis_tense,
    };
    fill(&t.named_value, &[("name", &name), ("value", &format!("{score}, {}", level.to_lowercase()))])
}

/// The words for a call that was calm, one with disagreements and a tense one, as they stand in the margin.
fn level_names(app: &EchoApp, ui: &Ui) -> [Arc<Galley>; 3] {
    let t = app.t();
    let secondary = colors(ui).secondary;
    [&t.analysis_calm, &t.analysis_working, &t.analysis_tense]
        .map(|word| line(ui, word, font(11.0, Weight::Regular), secondary, 160.0))
}

/// The calls of the period that a model has looked at: a dot for each of them over its day, as high as the call was
/// tense, their average, and the most tense of them by name. A dot and a name open the recording at its analysis.
/// `plot` is where the bars of the chart stand: the dots stand over the same days. `levels` are the names of the
/// three parts of the scale, see [`level_names`].
fn tension(app: &mut EchoApp, ui: &mut Ui, numbers: &Numbers, plot: Rect, levels: [Arc<Galley>; 3]) {
    let t = app.t();
    let palette = colors(ui);
    let counted = |text: &str, n: usize| fill(text, &[("n", &n.to_string())]);
    let average = numbers.average_tension().unwrap_or_default().max(0) as usize;
    let calls = counted(&t.overview_tension_calls, numbers.rated.len());
    let note = format!("{} · {calls}", counted(&t.overview_tension_average, average));
    section(ui, &t.analysis_score, Some(&note));

    let place = strip(ui, 8.0 + TENSION_PLOT + 8.0);
    let area =
        Rect::from_min_max(pos2(plot.left(), place.top() + 8.0), pos2(plot.right(), place.top() + 8.0 + TENSION_PLOT));
    let y = |score: i32| (area.bottom() - area.height() * score.clamp(0, 100) as f32 / 100.0).round();
    // Where a call stops being calm, and where it begins to be tense: a line for each, and in the margin the word
    // for what lies above it, next to the middle of that part.
    let bounds = [0, Level::CALM_UP_TO + 1, Level::WORKING_UP_TO + 1, 100];
    let words = [&t.analysis_calm, &t.analysis_working, &t.analysis_tense];
    for (index, (name, word)) in levels.into_iter().zip(words).enumerate() {
        let (from, to) = (bounds[index], bounds[index + 1]);
        let tone = if from == 0 { palette.border_strong } else { palette.border };
        ui.painter().hline(area.x_range(), y(from) - 0.5, Stroke::new(1.0, tone));
        let middle = pos2(area.left() - 10.0, (y(from) + y(to)) / 2.0);
        let place = paint(ui.painter(), name, Align2::RIGHT_CENTER, middle);
        widgets::read_aloud(ui, place, ("level", index), word);
    }
    let slot = area.width() / numbers.bars.len().max(1) as f32;
    // The calls of one day stand side by side, and keep to the place of their day.
    let on_day = |bar: usize| numbers.rated.iter().filter(move |call| call.bar == Some(bar));
    let mut opened = None;
    for call in &numbers.rated {
        let Some(bar) = call.bar else { continue };
        let (all, index) = (on_day(bar).count(), on_day(bar).position(|other| other.entry == call.entry).unwrap_or(0));
        let aside = (index as f32 - (all as f32 - 1.0) / 2.0) * (slot / all as f32).min(9.0);
        let center = pos2(area.left() + slot * (bar as f32 + 0.5) + aside, y(call.score));
        let said = rated_words(app.language, call);
        let response = clickable(ui, Rect::from_center_size(center, vec2(18.0, 18.0)), ("rated", &call.entry), &said);
        let grown = widgets::feedback(ui, &response).hover;
        let tone = if call.score > Level::WORKING_UP_TO { palette.destructive_text } else { palette.foreground };
        // A ring of the ground around every dot, so that two that touch are still two.
        ui.painter().circle_filled(center, 5.5 + grown, palette.canvas);
        ui.painter().circle_filled(center, 4.0 + grown, tone);
        if response.clicked() {
            opened = Some(call.entry.clone());
        }
        response.on_hover_text(format!("{said}\n{}", t.overview_open_analysis));
    }

    let most = numbers.most_tense(3);
    if !most.is_empty() {
        let row = strip(ui, 26.0);
        let title = line(ui, &t.overview_most_tense, font(12.0, Weight::Medium), palette.secondary, row.width());
        let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(row.left(), row.center().y + 2.0));
        widgets::read_aloud(ui, title, "most tense", &t.overview_most_tense);
    }
    for call in most {
        let row = strip(ui, TENSE_ROW);
        let said = rated_words(app.language, call);
        let response = clickable(ui, row, ("tense", &call.entry), &said);
        let hover = widgets::feedback(ui, &response).hover;
        ui.painter().rect_filled(row, radius::MD, palette.highlight.gamma_multiply(0.6 * hover));
        let y = row.center().y;
        let score = line(ui, &call.score.to_string(), mono(13.0, Weight::Semibold), palette.foreground, 60.0);
        let score = paint(ui.painter(), score, Align2::RIGHT_CENTER, pos2(row.right() - 8.0, y));
        let day = call.day.map(|day| app.language.date(day)).unwrap_or_default();
        let day = line(ui, &day, font(12.0, Weight::Regular), palette.secondary, 120.0);
        let day = paint(ui.painter(), day, Align2::RIGHT_CENTER, pos2(score.left() - 16.0, y));
        let name =
            line(ui, &call.name, font(13.5, Weight::Semibold), palette.foreground, day.left() - 16.0 - row.left());
        paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left() + 8.0, y));
        if response.clicked() {
            opened = Some(call.entry.clone());
        }
        response.on_hover_text(&t.overview_open_analysis);
    }
    if let Some(entry) = opened {
        app.tab = Tab::Analysis;
        app.act(Action::Show(View::Entry(entry)));
    }
}

// By projects

/// A row of the list of projects.
const PLACE: f32 = 48.0;

/// The recordings of the period by project: one row for each, the one that took the most time first.
fn places(app: &mut EchoApp, ui: &mut Ui, numbers: &Numbers) {
    section(ui, &app.t().overview_by_projects, None);
    let largest = numbers.places.iter().map(|place| place.time.total()).fold(0.0, f64::max);
    for place in &numbers.places {
        self::place(app, ui, place, largest);
    }
}

/// A project with what was recorded in it: its name and the number of its recordings, their time, that time as a
/// bar against the largest of the rows, and my share of the talking. A click chooses the project and shows its
/// recordings.
fn place(app: &mut EchoApp, ui: &mut Ui, place: &Place, largest: f64) {
    /// The columns at the right end: the time, the bar, and my share.
    const TIME: f32 = 92.0;
    const BAR: f32 = 96.0;
    const SHARE: f32 = 60.0;
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, PLACE);
    let y = row.center().y;
    let name = if place.folder.is_some() { place.name.as_str() } else { t.overview_no_folder.as_str() };
    let what = summed_up(app.language, place.recordings, &place.time);
    let said = fill(&t.named_value, &[("name", name), ("value", &what)]);
    match &place.folder {
        Some(folder) => {
            let response = clickable(ui, row, ("place", folder), &said);
            let hover = widgets::feedback(ui, &response).hover;
            ui.painter().rect_filled(row, radius::MD, palette.highlight.gamma_multiply(0.6 * hover));
            if response.clicked() {
                app.act(Action::Choose(Some(folder.clone())));
                app.act(Action::Switch(Mode::Records));
            }
            response.on_hover_text(fill(&t.overview_show_in_records, &[("mode", &t.mode_records)]));
        }
        // Recordings in no folder have no folder that could be chosen.
        None => {
            widgets::read_aloud(ui, row, "no folder", &said);
        }
    }
    let glyph = match (&place.folder, place.is_project) {
        (None, _) => icons::TRAY,
        (Some(_), true) => icons::BRIEFCASE,
        (Some(_), false) => icons::FOLDER,
    };
    icon(ui.painter(), pos2(row.left() + 8.0 + 9.0, y), glyph, 18.0, IconStyle::Bold, palette.foreground);

    // From the right edge inwards.
    let mut right = row.right() - 8.0;
    let share = place.time.my_share().map_or(DASH.to_owned(), |mine| format!("{} {}", t.speaker_me, percent(mine)));
    let share = line(ui, &share, font(12.0, Weight::Regular), palette.secondary, SHARE);
    paint(ui.painter(), share, Align2::RIGHT_CENTER, pos2(right, y));
    right -= SHARE + GAP;
    // Every bar begins at the same place, so that their lengths can be compared.
    let length = if largest > 0.0 { BAR * (place.time.total() / largest) as f32 } else { 0.0 };
    thin_bar(ui, Rect::from_min_size(pos2(right - BAR, y - 3.0), vec2(length, 6.0)), &place.time);
    right -= BAR + GAP;
    let total = place.time.total();
    let time = if total > 0.0 { app.language.length(rounded(total)) } else { DASH.to_owned() };
    let time = line(ui, &time, font(13.0, Weight::Medium), palette.foreground, TIME);
    paint(ui.painter(), time, Align2::RIGHT_CENTER, pos2(right, y));
    right -= TIME + GAP;

    let left = row.left() + 34.0;
    let name = line(ui, name, font(14.0, Weight::Semibold), palette.foreground, right - left);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, y - 9.0));
    let recordings = fill(&t.recordings_count, &[("n", &place.recordings.to_string())]);
    let recordings = line(ui, &recordings, font(12.0, Weight::Regular), palette.secondary, right - left);
    paint(ui.painter(), recordings, Align2::LEFT_CENTER, pos2(left, y + 10.0));
}

// The open tasks

/// A recording with those of its tasks that are listed, each with the state in which it is drawn.
struct Listed<'a> {
    of: &'a Tasks,
    tasks: Vec<(&'a Task, bool)>,
}

/// The tasks of a recording that the list shows, each with the state in which it is drawn: those that are still to
/// do, and those that were ticked here.
fn listed_tasks<'a>(of: &'a Tasks, touched: &HashMap<String, Vec<Touched>>) -> impl Iterator<Item = (&'a Task, bool)> {
    let here = touched.get(of.entry.as_str());
    let state = move |task: &Task| {
        let touched = here?.iter().find(|touched| touched.line == task.line && touched.text == task.text)?;
        Some(touched.is_done)
    };
    of.tasks.iter().filter_map(move |task| match state(task) {
        Some(is_done) => Some((task, is_done)),
        None => (!task.is_done).then_some((task, false)),
    })
}

/// The head of the tasks: their name, how many are open, and that they are of all time. The period above the
/// numbers does not reach them, and the head is where that is said.
fn tasks_head(app: &EchoApp, ui: &Ui, row: Rect, numbers: &Numbers) {
    let t = app.t();
    let palette = colors(ui);
    let y = row.center().y;
    let all_time = line(ui, &t.overview_all_time, font(12.0, Weight::Regular), palette.secondary, row.width() / 2.0);
    let all_time = paint(ui.painter(), all_time, Align2::RIGHT_CENTER, pos2(row.right(), y + 1.0));
    widgets::read_aloud(ui, all_time, "all time", &t.overview_all_time);
    let room = all_time.left() - GAP - row.left();
    let title = line(ui, &t.overview_open_tasks, font(15.0, Weight::Semibold), palette.foreground, room);
    let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(row.left(), y));
    // Without a summary there is no number to give.
    if numbers.summaries == 0 {
        widgets::read_aloud(ui, title, "tasks", &t.overview_open_tasks);
        return;
    }
    let open = numbers.open_tasks().to_string();
    let number = line(ui, &open, mono(12.0, Weight::Regular), palette.secondary, room - title.width() - 8.0);
    let number = paint(ui.painter(), number, Align2::LEFT_CENTER, pos2(title.right() + 8.0, y + 1.0));
    let said = fill(&t.named_value, &[("name", &t.overview_open_tasks), ("value", &open)]);
    widgets::read_aloud(ui, title.union(number), "tasks", &said);
}

/// The open tasks by recording, the newest first, or the reason why there are none. In a column of their own they
/// scroll by themselves. Under the numbers they are a part of what scrolls there.
fn tasks(app: &mut EchoApp, ui: &mut Ui, numbers: &Numbers, is_column: bool) {
    let mut groups = Vec::new();
    let mut more = 0;
    for of in &numbers.tasks {
        let mut tasks = listed_tasks(of, &app.overview.touched).peekable();
        if tasks.peek().is_none() {
            continue;
        }
        // Only so many are drawn. A library of some years has more recordings with tasks than anybody reads.
        if groups.len() < app.overview.listed {
            groups.push(Listed { of, tasks: tasks.collect() });
        } else {
            more += 1;
        }
    }
    if groups.is_empty() {
        let area = if is_column { ui.max_rect() } else { strip(ui, 190.0) };
        return no_tasks(app, ui, area, numbers);
    }
    let mut list = |ui: &mut Ui| {
        for group in &groups {
            self::group(app, ui, group);
        }
        if more > 0 {
            let next = more.min(LISTED);
            let label = fill(&app.t().overview_more_tasks, &[("n", &next.to_string())]);
            let button = Button::new(&label, ButtonKind::Outline).small();
            let row = strip(ui, 40.0);
            let place = Rect::from_center_size(row.center(), vec2(button.width(ui), 28.0));
            if button.show_in(ui, place).clicked() {
                app.overview.listed += LISTED;
            }
        }
    };
    if is_column {
        ScrollArea::vertical().id_salt("tasks").auto_shrink(false).show(ui, |ui| {
            padded(ui, 12.0, f32::INFINITY, list);
            ui.add_space(8.0);
        });
    } else {
        ui.add_space(4.0);
        list(ui);
    }
}

/// Why no task is listed, in the middle of `area`, and what can be done about it.
fn no_tasks(app: &mut EchoApp, ui: &Ui, area: Rect, numbers: &Numbers) {
    let t = app.t();
    let palette = colors(ui);
    let is_connected = ai::service(&app.settings).is_some();
    let (title, text, button) = match (numbers.summaries, numbers.tasks.is_empty()) {
        // Tasks come from summaries, and summaries from a model. Without one there is something to do first.
        (0, _) if is_connected => (&t.summary_title, fill(&t.overview_tasks_wait, &[("tab", &t.tab_summary)]), None),
        (0, _) => (&t.summary_title, t.overview_tasks_need_ai.clone(), Some(&t.connect_ai)),
        (_, true) => (&t.overview_no_open_tasks, t.overview_no_tasks_in_summaries.clone(), None),
        (_, false) => (&t.overview_no_open_tasks, t.overview_all_done.clone(), None),
    };
    let width = (area.width() - 32.0).min(320.0);
    let heading = widgets::centered(ui, title, font(15.0, Weight::Semibold), palette.foreground, width, 21.0);
    let words = widgets::centered(ui, &bound(&text), font(13.0, Weight::Regular), palette.secondary, width, 19.0);
    let below = if button.is_some() { 16.0 + 32.0 } else { 0.0 };
    let height = heading.size().y + 8.0 + words.size().y + below;
    let top = (area.center().y - height / 2.0).max(area.top() + 8.0);
    let place = paint(ui.painter(), heading, Align2::CENTER_TOP, pos2(area.center().x, top));
    widgets::read_aloud(ui, place, "no tasks", title);
    let place = paint(ui.painter(), words, Align2::CENTER_TOP, pos2(area.center().x, place.bottom() + 8.0));
    widgets::read_aloud(ui, place, "why", &text);
    if let Some(label) = button {
        let button = Button::new(label, ButtonKind::Raised);
        let place = Rect::from_center_size(pos2(area.center().x, place.bottom() + 32.0), vec2(button.width(ui), 32.0));
        if button.show_in(ui, place).clicked() {
            app.act(Action::OpenSettings(Some(Section::Ai)));
        }
    }
}

/// A recording with its tasks: its name and its day, which open it, and under them the tasks, drawn as its summary
/// draws them.
fn group(app: &mut EchoApp, ui: &mut Ui, listed: &Listed) {
    let palette = colors(ui);
    let frame = Frame::new().fill(palette.canvas).stroke(Stroke::new(1.0, palette.border_strong));
    let frame = frame.corner_radius(radius::LG).inner_margin(Margin::symmetric(14, 10));
    let frame = frame.outer_margin(Margin { bottom: 8, ..Margin::ZERO });
    let inside = |ui: &mut Ui| {
        ui.set_width(ui.available_width());
        group_head(app, ui, listed.of);
        ui.add_space(4.0);
        let line = |(task, is_done): &(&Task, bool)| format!("- [{}] {}", if *is_done { 'x' } else { ' ' }, task.text);
        let text = listed.tasks.iter().map(line).collect::<Vec<_>>().join("\n");
        markdown::tasks(ui, &text, 14.0)
    };
    let clicked = ui.push_id(("tasks of", &listed.of.entry), |ui| frame.show(ui, inside).inner).inner;
    match clicked {
        // The tasks are written one to a line, so the line that was clicked is the task.
        Some(Click::Task(number)) => {
            if let Some((task, _)) = listed.tasks.get(number) {
                tick(app, &listed.of.entry, task);
            }
        }
        Some(Click::Time(seconds)) => app.act(Action::OpenAt(listed.of.entry.clone(), seconds)),
        None => {}
    }
}

/// The name of a recording and the day on which it was made, above its tasks. A click opens the recording where
/// the tasks come from: at its summary.
fn group_head(app: &mut EchoApp, ui: &mut Ui, of: &Tasks) {
    let palette = colors(ui);
    let row = strip(ui, 26.0);
    let day = of.day.map(|day| app.language.date(day)).unwrap_or_default();
    let said = if day.is_empty() { of.name.clone() } else { format!("{}, {day}", of.name) };
    let response = clickable(ui, row.expand2(vec2(6.0, 0.0)), "open", &said);
    let hover = widgets::feedback(ui, &response).hover;
    ui.painter().rect_filled(response.rect, radius::MD, palette.highlight.gamma_multiply(0.6 * hover));
    let day = line(ui, &day, font(12.0, Weight::Regular), palette.secondary, 120.0);
    let day = paint(ui.painter(), day, Align2::RIGHT_CENTER, row.right_center());
    let name = line(ui, &of.name, font(13.5, Weight::Semibold), palette.foreground, day.left() - 10.0 - row.left());
    paint(ui.painter(), name, Align2::LEFT_CENTER, row.left_center());
    if response.clicked() {
        app.tab = Tab::Summary;
        app.act(Action::Show(View::Entry(of.entry.clone())));
    }
    response.on_hover_text(&app.t().overview_open_recording);
}

/// Ticks a task, or takes its tick back, in the summary of its recording: the change that a click on the same box
/// in the recording itself makes. Either way the task stays in the list, where the next click finds it.
fn tick(app: &mut EchoApp, entry: &str, task: &Task) {
    let Some(summary) = app.entry(entry).and_then(|entry| entry.summary.clone()) else { return };
    // The summary may have been written anew since its tasks were counted. Then this line is another line now.
    let Some(now) = task_at(&summary.text, task.line).filter(|now| now.text == task.text) else { return };
    let text = markdown::toggle_task(&summary.text, task.line);
    let here = app.overview.touched.entry(entry.to_owned()).or_default();
    here.retain(|touched| touched.line != task.line);
    here.push(Touched { line: task.line, text: task.text.clone(), is_done: !now.is_done });
    app.act(Action::SaveSummary(entry.to_owned(), Summary { text, ..summary }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUESDAY: Date = Date::constant(2026, 12, 22);

    #[test]
    fn the_parts_of_a_bar_keep_their_order_and_a_gap_between_them() {
        assert_eq!(split([1.0, 1.0, 0.0], 102.0), [(0.0, 50.0), (52.0, 102.0), (0.0, 0.0)]);
        assert_eq!(split([1.0, 2.0, 3.0], 64.0), [(0.0, 10.0), (12.0, 32.0), (34.0, 64.0)]);
        // A part that is not there takes no room and no gap, wherever it would be.
        assert_eq!(split([0.0, 1.0, 1.0], 102.0), [(0.0, 0.0), (0.0, 50.0), (52.0, 102.0)]);
        assert_eq!(split([3.0, 0.0, 1.0], 102.0), [(0.0, 75.0), (0.0, 0.0), (77.0, 102.0)]);
        assert_eq!(split([0.0, 0.0, 5.0], 40.0), [(0.0, 0.0), (0.0, 0.0), (0.0, 40.0)]);
        // A minute next to ten hours can still be seen: two points, which the largest part gives up.
        let [minute, hours, _] = split([60.0, 36_000.0, 0.0], 100.0);
        assert_eq!(minute, (0.0, 2.0));
        assert!((hours.0 - 4.0).abs() < 1e-3 && (hours.1 - 100.0).abs() < 1e-3, "{hours:?}");
        // A bar that is too short for gaps is simply shared, and never drawn beyond its end.
        assert_eq!(split([1.0, 1.0, 0.0], 3.0), [(0.0, 1.5), (1.5, 3.0), (0.0, 0.0)]);
        for room in [1.0, 5.0, 6.0, 7.0, 30.0] {
            let parts = split([1.0, 1000.0, 1.0], room);
            let end = parts.iter().map(|(_, to)| *to).fold(0.0, f32::max);
            assert!((end - room).abs() < 1e-3, "{room}: {parts:?}");
            assert!(parts.windows(2).all(|pair| pair[0].1 <= pair[1].0), "{room}: {parts:?}");
        }
        // Nothing to show, or nowhere to show it.
        assert_eq!(split([0.0; 3], 100.0), [(0.0, 0.0); 3]);
        assert_eq!(split([1.0; 3], 0.0), [(0.0, 0.0); 3]);
    }

    #[test]
    fn the_lines_of_the_chart_stand_at_round_lengths_of_time() {
        let lines = |minutes: f64| {
            let scale = Scale::of(minutes * 60.0);
            (scale.step / 60.0, scale.steps)
        };
        // A step in minutes, and how many of them: never more than four lines.
        assert_eq!(lines(0.0), (1.0, 1), "a chart without any time still has a line");
        assert_eq!((lines(3.0), lines(4.0), lines(4.5)), ((1.0, 3), (1.0, 4), (2.0, 3)));
        assert_eq!((lines(45.0), lines(77.0), lines(120.0)), ((15.0, 3), (30.0, 3), (30.0, 4)));
        assert_eq!((lines(121.0), lines(762.0)), ((60.0, 3), (240.0, 4)));
        // A month of a busy year: days upon days, in steps that double.
        let day = 24.0 * 60.0;
        assert_eq!((lines(4.0 * day), lines(4.0 * day + 1.0)), ((day, 4), (2.0 * day, 3)));
        assert_eq!(lines(40.0 * day), (16.0 * day, 3));
        for minutes in [0.5, 1.0, 59.0, 61.0, 600.0, 5000.0, 1e6] {
            let scale = Scale::of(minutes * 60.0);
            assert!(scale.top() >= minutes * 60.0 && (1..=4).contains(&scale.steps), "{minutes}: {scale:?}");
        }
    }

    fn days(last: Date, count: i32) -> Vec<Bar> {
        use jiff::ToSpan as _;
        let day =
            |ago: i32| Bar { when: When::Day(last.saturating_sub(ago.days())), recordings: 0, time: Time::default() };
        (0..count).rev().map(day).collect()
    }

    fn months(from: (i16, i8), count: i32) -> Vec<Bar> {
        let month = |index: i32| {
            let months = i32::from(from.0) * 12 + i32::from(from.1) - 1 + index;
            let when = When::Month { year: (months / 12) as i16, month: (months % 12 + 1) as i8 };
            Bar { when, recordings: 0, time: Time::default() }
        };
        (0..count).map(month).collect()
    }

    /// The names under the bars, with a dot for a bar that has none.
    fn named(bars: &[Bar], every: usize) -> Vec<String> {
        let names = axis_names(Language::Russian.strings(), bars, every);
        names.into_iter().map(|name| name.unwrap_or_else(|| ".".into())).collect()
    }

    #[test]
    fn the_last_bar_is_always_named_and_a_name_says_its_month_or_year_where_that_changes() {
        // A week is read by its days.
        assert_eq!(named(&days(TUESDAY, 7), 1), ["Ср 16", "Чт 17", "Пт 18", "Сб 19", "Вс 20", "Пн 21", "Вт 22"]);
        // Thirty days have a name a week, counted back from today.
        let month = named(&days(TUESDAY, 30), 7);
        let with_names: Vec<(usize, &str)> = month
            .iter()
            .enumerate()
            .filter(|(_, name)| *name != ".")
            .map(|(index, name)| (index, name.as_str()))
            .collect();
        assert_eq!(with_names, [(1, "24 ноя"), (8, "1 дек"), (15, "8"), (22, "15"), (29, "22")]);
        // Months, every third: the first name says the year, and so does the first one of the next year.
        let year = named(&months((2025, 11), 14), 3);
        let with_names: Vec<(usize, &str)> = year
            .iter()
            .enumerate()
            .filter(|(_, name)| *name != ".")
            .map(|(index, name)| (index, name.as_str()))
            .collect();
        assert_eq!(with_names, [(1, "дек 2025"), (4, "мар 2026"), (7, "июн"), (10, "сен"), (13, "дек")]);
        assert_eq!(named(&months((2026, 10), 3), 1), ["окт 2026", "ноя", "дек"]);
        // One bar, and no bar at all.
        assert_eq!(named(&months((2026, 12), 1), 5), ["дек 2026"]);
        assert!(named(&[], 1).is_empty());
    }

    #[test]
    fn a_bar_says_its_day_and_its_numbers_in_the_words_of_the_language() {
        // Two hours and ten minutes, of which 41 hundredths of the talking were mine.
        let time = Time { mine: 3198.0, others: 4602.0, unsplit: 0.0 };
        let busy = Bar { when: When::Day(TUESDAY), recordings: 3, time };
        for (language, words) in [
            (Language::Russian, "Вт, 22 декабря: 3 записи, 2 ч 10 мин, я говорю 41%"),
            (Language::English, "Tue, 22 December: 3 recordings, 2 h 10 min, I speak 41%"),
            (Language::German, "Di, 22. Dezember: 3 Aufnahmen, 2 h 10 min, ich spreche 41%"),
            (Language::French, "Mar. 22 décembre : 3 enregistrements, 2 h 10 min, je parle 41%"),
        ] {
            assert_eq!(bar_words(language, &busy), words);
        }
        let said = |bar: &Bar| bar_words(Language::Russian, bar);
        let empty = Bar { recordings: 0, time: Time::default(), ..busy.clone() };
        assert_eq!(said(&empty), "Вт, 22 декабря: записей нет");
        // A file has no sides, so nothing is said about who talks. A length that nobody knows is not said either.
        let file = Bar { recordings: 1, time: Time { unsplit: 2700.0, ..Time::default() }, ..busy.clone() };
        assert_eq!(said(&file), "Вт, 22 декабря: 1 запись, 45 мин");
        let unknown = Bar { recordings: 1, time: Time::default(), ..busy.clone() };
        assert_eq!(said(&unknown), "Вт, 22 декабря: 1 запись");
        // The first of a month, in a month that Russian writes in another form after a day.
        let march = Bar { when: When::Day(Date::constant(2026, 3, 1)), ..empty.clone() };
        assert_eq!(said(&march), "Вс, 1 марта: записей нет");
        let month = Bar { when: When::Month { year: 2026, month: 3 }, recordings: 12, time };
        assert_eq!(said(&month), "Март 2026: 12 записей, 2 ч 10 мин, я говорю 41%");
        assert_eq!(bar_words(Language::French, &month), "Mars 2026 : 12 enregistrements, 2 h 10 min, je parle 41%");
    }

    #[test]
    fn every_language_names_seven_days_and_twelve_months() {
        for (language, code, _) in Language::ALL {
            let t = language.strings();
            for (list, count) in
                [(&t.weekdays_short, 7), (&t.months, 12), (&t.months_in_dates, 12), (&t.months_short, 12)]
            {
                let names: Vec<&str> = list.split('|').collect();
                assert_eq!(names.len(), count, "{code}: {list}");
                assert!(names.iter().all(|name| !name.is_empty() && name.trim() == *name), "{code}: {list}");
            }
        }
        // From Monday, and from January.
        let t = Language::Russian.strings();
        assert_eq!((weekday(t, TUESDAY), weekday(t, Date::constant(2026, 12, 27))), ("Вт", "Вс"));
        assert_eq!((listed_name(&t.months, 0), listed_name(&t.months_in_dates, 11)), ("Январь", "декабря"));
        assert_eq!((listed_name(&t.months, 12), listed_name(&t.months, -1)), ("", "Январь"), "no month, no name");
    }

    #[test]
    fn the_change_against_the_days_before_is_said_with_its_sign() {
        let t = Language::Russian.strings();
        let said = |period, now, before| change(t, period, now, before);
        assert_eq!(said(Period::Week, 5, Some(2)).as_deref(), Some("+3 к предыдущим 7 дням"));
        assert_eq!(said(Period::Week, 2, Some(5)).as_deref(), Some("\u{2212}3 к предыдущим 7 дням"));
        assert_eq!(said(Period::Month, 7, Some(0)).as_deref(), Some("+7 к предыдущим 30 дням"));
        assert_eq!(said(Period::Month, 4, Some(4)).as_deref(), Some("как в предыдущие 30 дней"));
        assert_eq!(said(Period::Month, 0, Some(0)), None, "nothing then and nothing now is no news");
        assert_eq!(
            (said(Period::All, 9, None), said(Period::All, 9, Some(3)), said(Period::Week, 9, None)),
            (None, None, None)
        );
        let english = Language::English.strings();
        assert_eq!(change(english, Period::Month, 1, Some(4)).as_deref(), Some("\u{2212}3 vs the 30 days before"));
    }

    #[test]
    fn the_last_two_words_of_a_sentence_stay_in_one_line() {
        assert_eq!(bound("+18 к предыдущим 30 дням"), "+18 к предыдущим 30\u{a0}дням");
        assert_eq!(bound("из них 12 созвонов"), "из них 12\u{a0}созвонов");
        // Two words that are kept together could not break at all, and one word has nothing to be kept with.
        assert_eq!(
            (bound("за всё"), bound("итогов"), bound("")),
            ("за всё".to_owned(), "итогов".to_owned(), String::new())
        );
    }

    #[test]
    fn a_sum_of_time_is_said_as_round_as_it_is_large() {
        let said = |seconds: f64| Language::Russian.length(rounded(seconds));
        assert_eq!([said(42.0), said(74.0), said(89.0), said(90.0)], ["42 с", "1 мин", "1 мин", "2 мин"]);
        assert_eq!([said(4602.0), said(15_796.0)], ["1 ч 17 мин", "4 ч 23 мин"]);
        // From a hundred hours on, the minutes are left out: 99 h 59 min, and then 100 h.
        let hours = 3600.0;
        assert_eq!([said(99.0 * hours + 59.0 * 60.0), said(99.0 * hours + 59.6 * 60.0)], ["99 ч 59 мин", "100 ч"]);
        assert_eq!([said(128.4 * hours), said(128.6 * hours), said(2000.0 * hours)], ["128 ч", "129 ч", "2000 ч"]);
        assert_eq!(said(0.0), "0 с");
    }

    /// In a row of four at its narrowest, a tile is 168 points wide. Its name and its number are one line each, and
    /// a line that does not fit would be cut: so the longest of them are measured here, in the fonts of Echo. The
    /// quiet words under the number take as many lines as they need.
    #[test]
    fn the_name_and_the_number_of_a_tile_fit_into_the_narrowest_tile_in_every_language() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let width = |text: &str, font: egui::FontId| {
            let text = text.to_owned();
            ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, egui::Color32::WHITE).size().x)
        };
        let room = TILE_NARROWEST - 2.0 * TILE_PAD;
        for (language, code, _) in Language::ALL {
            let t = language.strings();
            for title in [&t.overview_recordings, &t.overview_time, &t.overview_i_speak, &t.overview_open_tasks] {
                let wide = width(title, font(12.0, Weight::Medium));
                assert!(wide <= room, "{code}: {title:?} is {wide} wide and has {room}");
            }
            // The widest that a sum of time gets: eights are the widest digits, and a hundred hours have no minutes.
            let hours = 3600.0;
            for seconds in [88.0 * hours + 58.0 * 60.0, 99.0 * hours + 59.0 * 60.0, 8888.0 * hours] {
                let value = language.length(rounded(seconds));
                let wide = width(&value, font(TILE_VALUE, Weight::Semibold));
                assert!(wide <= room, "{code}: {value:?} is {wide} wide and has {room}");
            }
            for value in ["88888", "100%", DASH] {
                assert!(width(value, font(TILE_VALUE, Weight::Semibold)) <= room, "{code}: {value}");
            }
        }
    }

    /// What the four tiles say, each as the one sentence that a screen reader hears.
    fn said(numbers: &Numbers, period: Period) -> [String; 4] {
        let t = Language::Russian.strings();
        tiles_of(Language::Russian, numbers, period).map(|tile| tile.said(t))
    }

    #[test]
    fn the_tiles_say_the_numbers_of_the_period_and_a_dash_where_nothing_is_known() {
        // The made-up library of the tests in its last thirty days: one call among seven recordings.
        let month = Numbers {
            in_scope: 7,
            recordings: 7,
            calls: 1,
            two_sided: 1,
            before: Some(0),
            time: Time { mine: 883.0, others: 1009.0, unsplit: 13_904.0 },
            ..Numbers::default()
        };
        assert_eq!(
            said(&month, Period::Month),
            [
                "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням",
                "Время: 4 ч 23 мин, в среднем 38 мин",
                "Я говорю: 47%, в 1 созвоне",
                "Открытые задачи: —, итогов пока нет",
            ]
        );
        // Only calls, or no call at all: the first tile says the one in no words, and the other in a few.
        let calls = Numbers { recordings: 3, calls: 3, two_sided: 3, before: Some(5), ..month.clone() };
        assert_eq!(said(&calls, Period::Week)[0], "Записи: 3, \u{2212}2 к предыдущим 7 дням");
        assert_eq!(said(&calls, Period::Week)[2], "Я говорю: 47%, в 3 созвонах");
        let files =
            Numbers { calls: 0, two_sided: 0, time: Time { unsplit: 600.0, ..Time::default() }, ..month.clone() };
        assert_eq!(said(&files, Period::All)[0], "Записи: 7, созвонов среди них нет");
        assert_eq!(said(&files, Period::All)[2], "Я говорю: —, нет записи обеих сторон");
        // One recording is its own average, and recordings without a length have no time to add up.
        let one = Numbers { recordings: 1, calls: 1, before: None, ..month.clone() };
        assert_eq!(said(&one, Period::All)[..2], ["Записи: 1".to_owned(), "Время: 4 ч 23 мин".to_owned()]);
        let timeless = Numbers { time: Time::default(), ..month.clone() };
        assert_eq!(said(&timeless, Period::Month)[1], "Время: —");
        // Nothing in the period: zero is a number, and it is fewer than before.
        let nothing = Numbers { in_scope: 7, before: Some(2), ..Numbers::default() };
        assert_eq!(
            said(&nothing, Period::Week)[..2],
            ["Записи: 0, \u{2212}2 к предыдущим 7 дням".to_owned(), "Время: —".to_owned()]
        );

        // The tasks are of all time, and the tile says so. Without a summary nobody knows of any.
        let task = |is_done| Task { line: 0, text: "Отправить смету".into(), is_done };
        let of = |tasks: Vec<Task>| Tasks { entry: String::new(), name: String::new(), day: None, tasks };
        let open = Numbers {
            summaries: 4,
            tasks: vec![of(vec![task(false), task(true), task(false)]), of(vec![task(true)]), of(vec![task(false)])],
            ..month.clone()
        };
        assert_eq!(said(&open, Period::Week)[3], "Открытые задачи: 3, из 2 записей, за всё время");
        let done = Numbers { summaries: 4, tasks: vec![of(vec![task(true)])], ..month.clone() };
        assert_eq!(said(&done, Period::Week)[3], "Открытые задачи: 0, за всё время");
    }
}
