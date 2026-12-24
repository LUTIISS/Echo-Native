//! What the recordings of a library add up to: how many there are and how long, who did how much of the talking,
//! and which tasks their summaries leave open.
//!
//! Counted from the library alone. Nothing here asks a model or a clock: whoever asks says which day it is and
//! where, and gets numbers back. A library has thousands of recordings with all their lines, so this is for a
//! thread that nobody waits for.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::ToSpan as _;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::analysis;
use crate::model::{Entry, Folder, Metadata, Segment, Speaker};

/// How far back the numbers look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    /// Today and the six days before it.
    Week,
    /// Today and the 29 days before it.
    #[default]
    Month,
    /// Everything that was ever recorded.
    All,
}

impl Period {
    pub const ALL: [Self; 3] = [Self::Week, Self::Month, Self::All];

    /// How many days it has, today among them. All time has no number of days.
    pub fn days(self) -> Option<i32> {
        match self {
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::All => None,
        }
    }
}

/// What is asked: about which recordings, how far back, and what "today" means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// A folder, with everything in the folders inside it. `None` asks about the whole library.
    pub scope: Option<String>,
    pub period: Period,
    /// The day on which the question is asked, where the user is.
    pub today: Date,
    /// Where the user is. A recording belongs to the day on which it was made there.
    pub zone: TimeZone,
}

/// Seconds of recordings, by who is heard in them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Time {
    /// My part of the recordings in which both sides are told apart.
    pub mine: f64,
    /// The part of the others in those recordings.
    pub others: f64,
    /// Recordings without two sides: files, and calls in which only one side has something to say.
    pub unsplit: f64,
}

impl Time {
    pub fn total(&self) -> f64 {
        self.mine + self.others + self.unsplit
    }

    /// How much of the talking was mine, from 0 to 1. `None` where no recording has two sides.
    pub fn my_share(&self) -> Option<f32> {
        let both = self.mine + self.others;
        (both > 0.0).then(|| (self.mine / both) as f32)
    }

    fn add(&mut self, more: Self) {
        self.mine += more.mine;
        self.others += more.others;
        self.unsplit += more.unsplit;
    }
}

/// What stands at one place of the chart.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub when: When,
    pub recordings: usize,
    pub time: Time,
}

/// A day of a short period, or a month of all time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Day(Date),
    Month { year: i16, month: i8 },
}

/// The recordings of one project, or of one folder at the top of the library that belongs to no project.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// `None` for the recordings that lie in no folder.
    pub folder: Option<String>,
    /// The name of that folder. Empty where there is none.
    pub name: String,
    pub is_project: bool,
    pub recordings: usize,
    pub time: Time,
}

/// The tasks in the summary of one recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Tasks {
    /// The recording, by its id.
    pub entry: String,
    /// Its name without the ending of the file.
    pub name: String,
    /// The day on which it was made, where the user is.
    pub day: Option<Date>,
    pub tasks: Vec<Task>,
}

/// A line of a summary that begins with a box.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// Which line of the summary it is, counted from 0.
    pub line: usize,
    /// What is to do, as the summary says it, with its moment.
    pub text: String,
    pub is_done: bool,
}

/// A call of the period that a model has looked at, and how tense it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Rated {
    /// The recording, by its id.
    pub entry: String,
    /// Its name without the ending of the file.
    pub name: String,
    /// The day on which it was made, where the user is.
    pub day: Option<Date>,
    /// Which bar of the chart is its day or its month, counted from the oldest. `None` where the chart has no place
    /// for it: a call without a date, or one from before the months that are shown.
    pub bar: Option<usize>,
    /// From 0 to 100, as [`analysis::score_of`] adds it up.
    pub score: i32,
}

/// The answer to a [`Question`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Numbers {
    /// The recordings that are asked about, of any day.
    pub in_scope: usize,
    /// Those of the period.
    pub recordings: usize,
    /// How many of them are calls, recorded by Echo itself. The rest are files.
    pub calls: usize,
    /// How many of them have two sides that can be told apart, and a length to share between the two.
    pub two_sided: usize,
    /// How many recordings the period of the same length before this one had. All time has nothing before it.
    pub before: Option<usize>,
    /// How long the recordings of the period are together.
    pub time: Time,
    /// One for every day of the period, or one for every month of all time, the oldest first.
    pub bars: Vec<Bar>,
    /// All time has more months than the chart shows: the oldest are left out of it.
    pub is_cut: bool,
    /// The recordings of the period by project, the one with the most time first. Only for the whole library.
    pub places: Vec<Place>,
    /// How many of the recordings that are asked about have a summary.
    pub summaries: usize,
    /// The tasks of those summaries by recording, the newest first, ticked ones among them. They are no matter of
    /// the period: what is still to do stays to do, however long ago it was said.
    pub tasks: Vec<Tasks>,
    /// The calls of the period that were analysed, the oldest first. A file has no call to be tense in.
    pub rated: Vec<Rated>,
}

impl Numbers {
    /// How many tasks are not ticked yet.
    pub fn open_tasks(&self) -> usize {
        self.tasks.iter().map(|of| of.tasks.iter().filter(|task| !task.is_done).count()).sum()
    }

    /// From how many recordings they come.
    pub fn recordings_with_open_tasks(&self) -> usize {
        self.tasks.iter().filter(|of| of.tasks.iter().any(|task| !task.is_done)).count()
    }

    /// How tense the analysed calls of the period were on average, as a whole number. `None` without any.
    pub fn average_tension(&self) -> Option<i32> {
        let sum: i32 = self.rated.iter().map(|call| call.score).sum();
        (!self.rated.is_empty()).then(|| (f64::from(sum) / self.rated.len() as f64).round() as i32)
    }

    /// The most tense of them, the most tense first, and of two that were as tense the newer one. Calls that were
    /// calm are not among them: nothing about them is tense.
    pub fn most_tense(&self, most: usize) -> Vec<&Rated> {
        let is_calm = |call: &&Rated| call.score <= analysis::Level::CALM_UP_TO;
        let mut calls: Vec<(usize, &Rated)> =
            self.rated.iter().enumerate().filter(|(_, call)| !is_calm(call)).collect();
        calls.sort_by(|(one, a), (other, b)| b.score.cmp(&a.score).then(other.cmp(one)));
        calls.into_iter().take(most).map(|(_, call)| call).collect()
    }
}

/// How many months the chart of all time shows at most. More bars would be too thin to tell apart.
pub const MONTHS: i32 = 24;

/// Counts what is asked. `entries` are all recordings of the library, in any order.
pub fn count<'a>(entries: impl IntoIterator<Item = &'a Entry>, meta: &Metadata, question: &Question) -> Numbers {
    let today = question.today;
    let days = question.period.days();
    let scope: Option<HashSet<String>> =
        question.scope.as_deref().map(|folder| meta.subtree(folder).into_iter().collect());
    let is_asked_about = |entry: &Entry| match &scope {
        Some(scope) => entry.folder_id.as_ref().is_some_and(|folder| scope.contains(folder)),
        None => true,
    };
    let mut numbers = Numbers { before: days.map(|_| 0), ..Numbers::default() };
    let empty = |when| Bar { when, recordings: 0, time: Time::default() };
    // The days of a short period are known before the first recording is looked at.
    let mut bars: Vec<Bar> =
        (0..days.unwrap_or(0)).rev().map(|ago| empty(When::Day(today.saturating_sub(ago.days())))).collect();
    let mut by_month: BTreeMap<i32, (usize, Time)> = BTreeMap::new();
    let mut places: HashMap<Option<&str>, Place> = HashMap::new();
    let mut tasks = Vec::new();
    // With the month of each call, for the chart of all time, whose first month is known at the end.
    let mut rated: Vec<(&str, Option<i32>, Rated)> = Vec::new();

    for entry in entries.into_iter().filter(|entry| is_asked_about(entry)) {
        numbers.in_scope += 1;
        // A clock that was wrong, or a recording from a place a few hours ahead: what claims to be from tomorrow
        // counts as today's, as it does in the list of recordings.
        let day = day(entry, &question.zone).map(|day| day.min(today));
        if let Some(summary) = &entry.summary {
            numbers.summaries += 1;
            let found = tasks_in(&summary.text);
            if !found.is_empty() {
                let of = Tasks { entry: entry.id.clone(), name: entry.base_name().to_owned(), day, tasks: found };
                tasks.push((entry.created_at.as_str(), of));
            }
        }
        let ago = day.map(|day| (today - day).get_days());
        match (days, ago) {
            (None, _) => {}
            (Some(days), Some(ago)) if ago < days => {}
            // Older than the period: it counts for the one before, or not at all.
            (Some(days), Some(ago)) => {
                numbers.before = numbers.before.map(|before| before + usize::from(ago < 2 * days));
                continue;
            }
            // Nobody knows when it was made. It belongs to all time, and to no shorter one.
            (Some(_), None) => continue,
        }
        let time = time(entry);
        numbers.recordings += 1;
        numbers.calls += usize::from(entry.is_meeting());
        numbers.two_sided += usize::from(time.my_share().is_some());
        numbers.time.add(time);
        match (days, ago, day) {
            (Some(days), Some(ago), _) => {
                if let Some(bar) = bars.get_mut((days - 1 - ago) as usize) {
                    bar.recordings += 1;
                    bar.time.add(time);
                }
            }
            (None, _, Some(day)) => {
                let (recordings, sum) = by_month.entry(month(day)).or_default();
                *recordings += 1;
                sum.add(time);
            }
            // All time counts a recording without a date, and the chart has no place for it.
            _ => {}
        }
        if let Some(score) = analysis::score_of(entry).filter(|_| entry.is_meeting()) {
            let bar = days.zip(ago).map(|(days, ago)| (days - 1 - ago) as usize);
            let call =
                Rated { entry: entry.id.clone(), name: entry.base_name().to_owned(), day, bar, score: score.total };
            rated.push((entry.created_at.as_str(), day.map(month), call));
        }
        if scope.is_none() {
            let folder = place(meta, entry.folder_id.as_deref());
            let found = places.entry(folder.map(|folder| folder.id.as_str())).or_insert_with(|| Place {
                folder: folder.map(|folder| folder.id.clone()),
                name: folder.map(|folder| folder.name.clone()).unwrap_or_default(),
                is_project: folder.is_some_and(Folder::is_project),
                recordings: 0,
                time: Time::default(),
            });
            found.recordings += 1;
            found.time.add(time);
        }
    }

    if days.is_none() {
        // From the month of the first recording to this one, with the empty months between them: time has no gaps.
        let last = month(today);
        let first = by_month.keys().next().copied().unwrap_or(last).min(last);
        let from = first.max(last - (MONTHS - 1));
        numbers.is_cut = first < from;
        for (_, month, call) in &mut rated {
            call.bar = month.and_then(|month| usize::try_from(month - from).ok());
        }
        bars = (from..=last)
            .map(|index| {
                let (recordings, time) = by_month.get(&index).copied().unwrap_or_default();
                let when = When::Month { year: index.div_euclid(12) as i16, month: (index.rem_euclid(12) + 1) as i8 };
                Bar { when, recordings, time }
            })
            .collect();
    }
    numbers.bars = bars;
    numbers.places = places.into_values().collect();
    // The most time first. Between two that took as long, the one with more recordings, and then the alphabet.
    numbers.places.sort_by(|one, other| {
        let by_time = other.time.total().total_cmp(&one.time.total());
        let by_number = other.recordings.cmp(&one.recordings);
        by_time.then(by_number).then_with(|| one.name.to_lowercase().cmp(&other.name.to_lowercase()))
    });
    // The newest first, as the library lists them: by the moment as it is written down.
    tasks.sort_by(|(one, a), (other, b)| other.cmp(one).then_with(|| a.entry.cmp(&b.entry)));
    numbers.tasks = tasks.into_iter().map(|(_, of)| of).collect();
    // The oldest first, as the chart reads from left to right.
    rated.sort_by(|(one, _, a), (other, _, b)| one.cmp(other).then_with(|| a.entry.cmp(&b.entry)));
    numbers.rated = rated.into_iter().map(|(.., call)| call).collect();
    numbers
}

/// The day on which a recording was made, where the user is.
fn day(entry: &Entry, zone: &TimeZone) -> Option<Date> {
    let made: jiff::Timestamp = entry.created_at.parse().ok()?;
    Some(made.to_zoned_datetime(zone.clone()).date())
}

/// Months counted from the year 0, so that the one after December is the next number.
fn month(day: Date) -> i32 {
    i32::from(day.year()) * 12 + i32::from(day.month()) - 1
}

/// The length of a recording, shared between its two sides by how much each of them said. A recording without two
/// sides is not shared at all, and one whose length nobody knows adds no time.
fn time(entry: &Entry) -> Time {
    let seconds = entry.audio_duration.filter(|seconds| seconds.is_finite() && *seconds > 0.0).unwrap_or(0.0);
    match my_share(&entry.segments).map(f64::from) {
        Some(mine) => Time { mine: seconds * mine, others: seconds * (1.0 - mine), unsplit: 0.0 },
        None => Time { unsplit: seconds, ..Time::default() },
    }
}

/// How much of the talking in a recording was mine, from 0 to 1. `None` unless both sides have something to say: a
/// file has one side, and so has a call in which the microphone was off.
pub fn my_share(segments: &[Segment]) -> Option<f32> {
    let of = |speaker: Speaker, measure: fn(&Segment) -> f64| {
        segments.iter().filter(|segment| segment.speaker == Some(speaker)).map(measure).sum::<f64>()
    };
    let speaks = |speaker: Speaker| segments.iter().any(|segment| segment.speaker == Some(speaker));
    if !speaks(Speaker::Me) || !speaks(Speaker::Others) {
        return None;
    }
    // By the time that the lines take. A text that another program has written may come without times, and then its
    // letters are counted.
    let time: fn(&Segment) -> f64 = |segment| (segment.end_time - segment.start_time).max(0.0);
    let letters: fn(&Segment) -> f64 = |segment| segment.text.chars().count() as f64;
    [time, letters].into_iter().find_map(|measure| {
        let (mine, theirs) = (of(Speaker::Me, measure), of(Speaker::Others, measure));
        (mine + theirs > 0.0).then(|| (mine / (mine + theirs)) as f32)
    })
}

/// Where a recording is counted in the list of projects: with the nearest project around its folder, or else with
/// the folder at the top of the library that its own folder lies in. `None` for a recording in no folder.
fn place<'a>(meta: &'a Metadata, folder: Option<&str>) -> Option<&'a Folder> {
    if let Some(project) = meta.project_of(folder) {
        return Some(project);
    }
    let mut top = meta.folder(folder?)?;
    // A damaged file could make a folder its own ancestor.
    for _ in 0..meta.folders.len() {
        match top.parent_id.as_deref().and_then(|id| meta.folder(id)) {
            Some(parent) => top = parent,
            None => break,
        }
    }
    Some(top)
}

/// The tasks of a summary: the points of a list that begin with a box, ticked or not, wherever in the text they
/// stand. A model writes the headings of a summary in the language of the call, so no heading can be looked for:
/// the box is what makes a point a task. A box with nothing after it asks for nothing, and is left out.
pub fn tasks_in(summary: &str) -> Vec<Task> {
    let tasks = summary.lines().enumerate().filter_map(|(line, written)| {
        let (is_done, text) = task(written)?;
        Some(Task { line, text: text.to_owned(), is_done })
    });
    tasks.filter(|task| !task.text.is_empty()).collect()
}

/// The task in one line of a summary, as it is now. A summary may have been written anew since its tasks were
/// counted.
pub fn task_at(summary: &str, line: usize) -> Option<Task> {
    let (is_done, text) = task(summary.lines().nth(line)?)?;
    (!text.is_empty()).then(|| Task { line, text: text.to_owned(), is_done })
}

/// Whether a line is a task: ticked or not, and what it says. The same rule as the one by which the window draws a
/// box in front of a line, see `markdown.rs` there.
fn task(line: &str) -> Option<(bool, &str)> {
    let content = line.trim_start();
    if content.starts_with('#') {
        return None;
    }
    let point = ["- ", "* ", "• "].iter().find_map(|sign| content.strip_prefix(sign))?.trim_start();
    let is_done = match point.get(..3)? {
        "[ ]" => false,
        "[x]" | "[X]" => true,
        _ => return None,
    };
    Some((is_done, point[3..].trim()))
}

#[cfg(test)]
mod tests {
    use jiff::tz::offset;

    use super::*;
    use crate::model::Summary;

    const TODAY: Date = Date::constant(2026, 12, 22);

    fn ask(scope: Option<&str>, period: Period) -> Question {
        Question { scope: scope.map(str::to_owned), period, today: TODAY, zone: TimeZone::UTC }
    }

    /// A file of so many seconds, made at noon so many days before today.
    fn file(id: &str, days_ago: i32, seconds: f64) -> Entry {
        let day = TODAY.saturating_sub(days_ago.days());
        made(id, &format!("{day}T12:00:00.000Z"), seconds)
    }

    fn made(id: &str, created: &str, seconds: f64) -> Entry {
        let json = format!(
            r#"{{"id": "{id}", "fileName": "{id}.m4a", "createdAt": "{created}", "audioDuration": {seconds}}}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    fn line(speaker: Option<Speaker>, seconds: f64, text: &str) -> Segment {
        Segment { id: text.into(), start_time: 10.0, end_time: 10.0 + seconds, text: text.into(), speaker }
    }

    /// A call that Echo has recorded, in which I talked for `mine` of every 100 seconds that were talked.
    fn call(id: &str, days_ago: i32, seconds: f64, mine: f64) -> Entry {
        let segments =
            vec![line(Some(Speaker::Me), mine, "Да"), line(Some(Speaker::Others), 100.0 - mine, "Давайте начнём")];
        Entry { kind: Some(crate::model::EntryKind::Meeting), segments, ..file(id, days_ago, seconds) }
    }

    fn in_folder(entry: Entry, folder: &str) -> Entry {
        Entry { folder_id: Some(folder.into()), ..entry }
    }

    fn summed_up(entry: Entry, text: &str) -> Entry {
        let summary = Summary { text: text.into(), model: String::new(), created_at: String::new() };
        Entry { summary: Some(summary), ..entry }
    }

    fn folder(id: &str, parent: Option<&str>, about: &str) -> Folder {
        let parent = parent.map_or("null".to_owned(), |parent| format!("\"{parent}\""));
        let json = format!(
            r#"{{"id": "{id}", "name": "{}", "createdAt": "", "parentId": {parent}, "about": "{about}"}}"#,
            id.to_uppercase()
        );
        serde_json::from_str(&json).unwrap()
    }

    fn counted(entries: &[Entry], question: &Question) -> Numbers {
        count(entries, &Metadata::default(), question)
    }

    /// The same recording after a model has looked at it and found so many strong moments of tension in what the
    /// others say.
    fn analysed(entry: Entry, tense: usize) -> Entry {
        use crate::analysis::{Analysis, Kind, Moment};
        let moment = Moment {
            at: 10.0,
            who: Some(Speaker::Others),
            kind: Kind::Tension,
            weight: 3,
            quote: "мы уйдём к другим".into(),
            why: "ультиматум".into(),
        };
        let said = (0..tense).map(|number| Segment {
            id: format!("tense {number}"),
            start_time: 200.0 + 100.0 * number as f64,
            end_time: 205.0 + 100.0 * number as f64,
            text: "Если так, мы уйдём к другим.".into(),
            speaker: Some(Speaker::Others),
        });
        let moments = (0..tense).map(|number| Moment { at: 200.0 + 100.0 * number as f64, ..moment.clone() }).collect();
        let analysis = Analysis { moments, model: "Claude".into(), created_at: String::new(), unfound: 0 };
        let segments = entry.segments.iter().cloned().chain(said).collect();
        Entry { segments, analysis: Some(analysis), ..entry }
    }

    #[test]
    fn the_analysed_calls_of_a_period_are_rated_by_their_day_and_the_most_tense_are_named() {
        const HALF_AN_HOUR: f64 = 1800.0;
        let entries = [
            analysed(call("calm", 0, HALF_AN_HOUR, 40.0), 0),
            analysed(call("tense", 2, HALF_AN_HOUR, 40.0), 2),
            analysed(call("working", 2, HALF_AN_HOUR, 40.0), 1),
            analysed(call("very tense", 5, HALF_AN_HOUR, 40.0), 3),
            analysed(call("as tense, and older", 6, HALF_AN_HOUR, 40.0), 2),
            // Nobody has looked at this call, this one is too old for a week, and a file is no call.
            call("not analysed", 1, HALF_AN_HOUR, 40.0),
            analysed(call("long ago", 40, HALF_AN_HOUR, 40.0), 3),
            analysed(file("a file", 1, HALF_AN_HOUR), 3),
        ];
        let week = counted(&entries, &ask(None, Period::Week));
        let seen: Vec<(&str, Option<usize>, i32)> =
            week.rated.iter().map(|call| (call.name.as_str(), call.bar, call.score)).collect();
        // The oldest first, each with the bar of its day: today is the seventh. Nine points for every step of weight.
        assert_eq!(
            seen,
            [
                ("as tense, and older", Some(0), 54),
                ("very tense", Some(1), 81),
                ("tense", Some(4), 54),
                ("working", Some(4), 27),
                ("calm", Some(6), 0)
            ]
        );
        assert_eq!(week.rated[2].day, Some(TODAY.saturating_sub(2.days())));
        assert_eq!(week.average_tension(), Some(43), "216 by 5");
        let named: Vec<&str> = week.most_tense(3).into_iter().map(|call| call.name.as_str()).collect();
        assert_eq!(named, ["very tense", "tense", "as tense, and older"], "the newer of two that are as tense");
        assert_eq!(week.most_tense(9).len(), 4, "a calm call is not among the tense ones");
        // The number is the one that the recording itself shows.
        assert_eq!(analysis::score_of(&entries[3]).map(|score| score.total), Some(81));

        // All time has a bar for every month, and the call of forty days ago stands in the one before this.
        let all = counted(&entries, &ask(None, Period::All));
        let bars: Vec<Option<usize>> = all.rated.iter().map(|call| call.bar).collect();
        assert_eq!(bars, [Some(0), Some(1), Some(1), Some(1), Some(1), Some(1)]);
        assert_eq!(all.average_tension(), Some(50), "297 by 6 are 49 and a half");
        // Nothing analysed, nothing to say.
        let none = counted(&entries[5..6], &ask(None, Period::Week));
        assert_eq!((none.rated.len(), none.average_tension(), none.most_tense(3).len()), (0, None, 0));
    }

    /// The recordings in each bar, from the oldest bar to the newest.
    fn heights(numbers: &Numbers) -> Vec<usize> {
        numbers.bars.iter().map(|bar| bar.recordings).collect()
    }

    #[test]
    fn a_period_counts_its_own_recordings_and_those_of_the_same_stretch_before_it() {
        let entries: Vec<Entry> = [0, 6, 7, 13, 14, 29, 30, 59, 60, 400]
            .iter()
            .map(|ago| file(&format!("made {ago} days ago"), *ago, 600.0))
            .collect();
        let week = counted(&entries, &ask(None, Period::Week));
        assert_eq!((week.recordings, week.before), (2, Some(2)), "today and six days back, then the seven before");
        assert_eq!(week.time.total(), 1200.0, "only the time of the period is added up");
        let month = counted(&entries, &ask(None, Period::Month));
        assert_eq!((month.recordings, month.before), (6, Some(2)));
        let all = counted(&entries, &ask(None, Period::All));
        assert_eq!((all.recordings, all.before), (10, None), "all time has nothing before it");
        assert_eq!(all.time.total(), 6000.0);
        // Every one of them is asked about, whatever the period.
        assert_eq!((week.in_scope, month.in_scope, all.in_scope), (10, 10, 10));

        // One bar for every day, the oldest first, also for the days on which nothing was recorded.
        assert_eq!(heights(&week), [1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(week.bars[0].when, When::Day(Date::constant(2026, 12, 16)));
        assert_eq!(week.bars[6].when, When::Day(TODAY));
        assert_eq!(month.bars.len(), 30);
        assert_eq!(month.bars[0].when, When::Day(Date::constant(2026, 11, 23)));
        assert_eq!(heights(&month).iter().sum::<usize>(), 6);
        assert_eq!((week.bars[6].time.total(), week.bars[5].time.total()), (600.0, 0.0));
    }

    #[test]
    fn nothing_recorded_gives_numbers_that_are_all_zero() {
        for period in Period::ALL {
            let numbers = counted(&[], &ask(None, period));
            assert_eq!((numbers.in_scope, numbers.recordings, numbers.calls, numbers.two_sided), (0, 0, 0, 0));
            assert_eq!((numbers.time, numbers.time.my_share()), (Time::default(), None));
            assert_eq!(numbers.before, period.days().map(|_| 0));
            assert_eq!(numbers.bars.len(), period.days().unwrap_or(1) as usize, "{period:?}");
            assert!(numbers.bars.iter().all(|bar| bar.recordings == 0 && bar.time == Time::default()));
            assert!(numbers.places.is_empty() && numbers.tasks.is_empty() && !numbers.is_cut);
            assert_eq!((numbers.open_tasks(), numbers.recordings_with_open_tasks(), numbers.summaries), (0, 0, 0));
        }
    }

    #[test]
    fn calls_are_told_from_files() {
        let entries = [
            call("call", 1, 1800.0, 50.0),
            // The microphone was off: still a call, though only one side is heard in it.
            Entry { segments: vec![line(Some(Speaker::Others), 60.0, "Алло")], ..call("silent", 2, 600.0, 50.0) },
            file("lecture", 3, 5400.0),
            // A file with text, and one that was never turned into text.
            Entry { segments: vec![line(None, 30.0, "Заметка")], ..file("note", 4, 60.0) },
        ];
        let numbers = counted(&entries, &ask(None, Period::Week));
        assert_eq!((numbers.recordings, numbers.calls), (4, 2));
        assert_eq!(numbers.two_sided, 1, "only one of the calls has two sides");
        assert_eq!(numbers.time.total(), 1800.0 + 600.0 + 5400.0 + 60.0);
    }

    #[test]
    fn my_share_is_measured_only_in_calls_in_which_both_sides_are_heard() {
        let entries = [
            // An hour in which a quarter of the talking was mine, and half an hour of which half was.
            call("long", 0, 3600.0, 25.0),
            call("short", 1, 1800.0, 50.0),
            // Neither a file nor a call with one side says anything about who talks how much.
            file("lecture", 1, 7200.0),
            Entry { segments: vec![line(Some(Speaker::Me), 60.0, "Диктую")], ..call("alone", 2, 3600.0, 50.0) },
        ];
        let numbers = counted(&entries, &ask(None, Period::Week));
        assert_eq!(numbers.time, Time { mine: 900.0 + 900.0, others: 2700.0 + 900.0, unsplit: 7200.0 + 3600.0 });
        // 30 of the 90 minutes with two sides, and not 30 of all 270.
        assert_eq!(numbers.time.my_share(), Some(1.0 / 3.0));
        assert_eq!(numbers.two_sided, 2);
        // A bar is split the same way: the length of a call by the shares of its two sides.
        let today = &numbers.bars[6];
        assert_eq!((today.recordings, today.time), (1, Time { mine: 900.0, others: 2700.0, unsplit: 0.0 }));
        assert_eq!(today.time.my_share(), Some(0.25));
        let yesterday = &numbers.bars[5];
        assert_eq!(yesterday.time, Time { mine: 900.0, others: 900.0, unsplit: 7200.0 });
        assert_eq!((numbers.bars[4].time.my_share(), numbers.bars[4].time.unsplit), (None, 3600.0));

        // Without any call there is nothing to measure, and that is not the same as a share of nothing.
        let files = counted(&entries[2..3], &ask(None, Period::Week));
        assert_eq!((files.time.my_share(), files.two_sided), (None, 0));
        // A call whose length nobody knows has no time to share out.
        let unknown = Entry { audio_duration: None, ..call("unknown", 0, 0.0, 40.0) };
        let numbers = counted(&[unknown], &ask(None, Period::Week));
        assert_eq!((numbers.recordings, numbers.calls, numbers.two_sided), (1, 1, 0));
        assert_eq!((numbers.time, numbers.time.my_share()), (Time::default(), None));
    }

    /// Moscow is three hours ahead of the time that is written into the library.
    #[test]
    fn a_recording_belongs_to_the_day_on_which_it_was_made_where_the_user_is() {
        let entries = [
            made("a minute before midnight", "2026-12-21T20:59:00.000Z", 60.0),
            made("a minute after midnight", "2026-12-21T21:01:00.000Z", 60.0),
        ];
        let at = |hours: i8| Question { zone: TimeZone::fixed(offset(hours)), ..ask(None, Period::Week) };
        let days = |hours: i8| heights(&counted(&entries, &at(hours)))[5..].to_vec();
        assert_eq!(days(3), [1, 1], "yesterday and today in Moscow");
        assert_eq!(days(0), [2, 0], "both yesterday in London");
        assert_eq!(days(9), [0, 2], "both today in Tokyo");
        assert_eq!(days(-8), [2, 0], "both yesterday in Los Angeles");

        // The edges of a period are midnights of the same place.
        let edges = [
            made("the first minute of the week", "2026-12-15T21:01:00.000Z", 60.0),
            made("the last minute before it", "2026-12-15T20:59:00.000Z", 60.0),
            made("the first minute of the week before", "2026-12-08T21:01:00.000Z", 60.0),
            made("the last minute before that", "2026-12-08T20:59:00.000Z", 60.0),
        ];
        let moscow = counted(&edges, &at(3));
        assert_eq!((moscow.recordings, moscow.before), (1, Some(2)), "the fourth is older than both weeks");
        assert_eq!(heights(&moscow), [1, 0, 0, 0, 0, 0, 0]);
        let london = counted(&edges, &at(0));
        assert_eq!((london.recordings, london.before), (0, Some(2)), "where the same moments are a day earlier");
    }

    #[test]
    fn a_recording_from_tomorrow_counts_as_todays_and_one_without_a_date_only_in_all_time() {
        let entries = [
            made("the clock was wrong", "2027-03-01T10:00:00.000Z", 60.0),
            made("nobody knows when", "not a date", 120.0),
        ];
        let week = counted(&entries, &ask(None, Period::Week));
        assert_eq!((week.recordings, week.before, week.in_scope), (1, Some(0), 2));
        assert_eq!(heights(&week), [0, 0, 0, 0, 0, 0, 1]);
        let all = counted(&entries, &ask(None, Period::All));
        assert_eq!((all.recordings, all.time.total()), (2, 180.0));
        // The chart has a place for the first one. The second has none, and is counted all the same.
        assert_eq!(heights(&all), [1]);
        assert_eq!(all.bars[0].when, When::Month { year: 2026, month: 12 });
    }

    #[test]
    fn all_time_has_a_bar_for_every_month_and_shows_the_last_24() {
        let entries = [
            made("this month", "2026-12-01T10:00:00.000Z", 60.0),
            made("also this month", "2026-12-20T10:00:00.000Z", 60.0),
            made("in autumn", "2026-10-31T10:00:00.000Z", 60.0),
            made("last year", "2025-11-15T10:00:00.000Z", 60.0),
        ];
        let numbers = counted(&entries, &ask(None, Period::All));
        // From November of last year to this December, with the empty months between them.
        assert_eq!(heights(&numbers), [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2]);
        assert_eq!(numbers.bars[0].when, When::Month { year: 2025, month: 11 });
        assert_eq!(numbers.bars[2].when, When::Month { year: 2026, month: 1 }, "January follows December");
        assert_eq!(numbers.bars[13].when, When::Month { year: 2026, month: 12 });
        assert_eq!(numbers.bars[13].time.total(), 120.0);
        assert!(!numbers.is_cut);

        // Exactly 24 months are all shown. One more, and the oldest is left out of the chart, though not of the sums.
        let two_years = [entries.to_vec(), vec![made("two years ago", "2025-01-31T10:00:00.000Z", 60.0)]].concat();
        let numbers = counted(&two_years, &ask(None, Period::All));
        assert_eq!((numbers.bars.len(), numbers.is_cut), (24, false));
        assert_eq!(numbers.bars[0].when, When::Month { year: 2025, month: 1 });
        let longer = [two_years, vec![made("before that", "2024-12-31T10:00:00.000Z", 600.0)]].concat();
        let numbers = counted(&longer, &ask(None, Period::All));
        assert_eq!((numbers.bars.len(), numbers.is_cut), (24, true));
        assert_eq!(numbers.bars[0].when, When::Month { year: 2025, month: 1 }, "the last 24, and not the first");
        assert_eq!(heights(&numbers).iter().sum::<usize>(), 5, "the chart has five of them");
        assert_eq!((numbers.recordings, numbers.time.total()), (6, 900.0), "and the numbers have all six");

        // The days of the month are those of the user: the first minutes of a new year in Moscow.
        let new_year = [made("fireworks", "2025-12-31T21:30:00.000Z", 60.0)];
        let moscow = Question { zone: TimeZone::fixed(offset(3)), ..ask(None, Period::All) };
        assert_eq!(counted(&new_year, &moscow).bars[0].when, When::Month { year: 2026, month: 1 });
        assert_eq!(counted(&new_year, &ask(None, Period::All)).bars[0].when, When::Month { year: 2025, month: 12 });
    }

    /// The project "shop" with a folder and another project inside it, a folder with a folder inside it that belong
    /// to no project, and recordings in each of them and in none.
    fn library() -> (Metadata, Vec<Entry>) {
        let folders = vec![
            folder("shop", None, "Редизайн магазина"),
            folder("calls", Some("shop"), ""),
            folder("blog", Some("shop"), "Блог магазина"),
            folder("private", None, ""),
            folder("diary", Some("private"), ""),
            folder("empty", None, ""),
        ];
        let entries = vec![
            in_folder(call("in the project", 0, 600.0, 50.0), "shop"),
            in_folder(call("in a folder of it", 1, 1200.0, 25.0), "calls"),
            in_folder(file("long ago in that folder", 40, 9000.0), "calls"),
            in_folder(file("in the inner project", 2, 3000.0), "blog"),
            in_folder(file("in a plain folder", 3, 100.0), "private"),
            in_folder(file("in a folder inside it", 4, 200.0), "diary"),
            file("in no folder", 5, 2000.0),
            in_folder(file("in a folder that is gone", 6, 50.0), "deleted"),
        ];
        (Metadata { folders, ..Metadata::default() }, entries)
    }

    #[test]
    fn a_chosen_folder_limits_the_numbers_to_itself_and_to_the_folders_inside_it() {
        let (meta, entries) = library();
        let of = |scope: Option<&str>, period| count(&entries, &meta, &ask(scope, period));
        let week = |scope| of(scope, Period::Week);
        assert_eq!((week(None).recordings, week(None).in_scope), (7, 8));
        // The project with its folder and with the project inside it, as the list of recordings shows them.
        let shop = week(Some("shop"));
        assert_eq!((shop.recordings, shop.in_scope, shop.calls), (3, 4, 2));
        assert_eq!(shop.time.total(), 600.0 + 1200.0 + 3000.0);
        assert_eq!(of(Some("shop"), Period::All).recordings, 4);
        assert_eq!((week(Some("calls")).recordings, week(Some("calls")).in_scope), (1, 2));
        assert_eq!(week(Some("blog")).recordings, 1);
        assert_eq!((week(Some("private")).recordings, week(Some("diary")).recordings), (2, 1));
        // A folder with nothing in it, and one that does not exist, have nothing to count.
        assert_eq!((week(Some("empty")).in_scope, week(Some("no such folder")).in_scope), (0, 0));
        // The rows by project belong to the whole library. Inside one folder there is nothing to compare.
        assert!(shop.places.is_empty() && !week(None).places.is_empty());
    }

    #[test]
    fn recordings_are_listed_by_project_with_the_one_that_took_the_most_time_first() {
        let (meta, entries) = library();
        let numbers = count(&entries, &meta, &ask(None, Period::Week));
        let rows: Vec<(Option<&str>, &str, bool, usize, f64)> = numbers
            .places
            .iter()
            .map(|place| {
                (place.folder.as_deref(), place.name.as_str(), place.is_project, place.recordings, place.time.total())
            })
            .collect();
        assert_eq!(
            rows,
            [
                // A project inside another one is a row of its own, and its recordings are not counted twice.
                (Some("blog"), "BLOG", true, 1, 3000.0),
                // Recordings in no folder, and in a folder that is gone, stand together in one row without a name.
                (None, "", false, 2, 2050.0),
                // A folder of a project belongs to the project.
                (Some("shop"), "SHOP", true, 2, 1800.0),
                // Outside every project a folder is counted with the folder at the top that it lies in.
                (Some("private"), "PRIVATE", false, 2, 300.0),
            ]
        );
        let shop = &numbers.places[2];
        assert_eq!(shop.time, Time { mine: 300.0 + 300.0, others: 300.0 + 900.0, unsplit: 0.0 });
        assert_eq!(shop.time.my_share(), Some(1.0 / 3.0));
        assert_eq!(numbers.places[0].time.my_share(), None, "a project without calls has no share to show");
        // The rows are about the period, like the numbers above them.
        let all = count(&entries, &meta, &ask(None, Period::All));
        let shop = all.places.iter().find(|place| place.folder.as_deref() == Some("shop")).unwrap();
        assert_eq!((shop.recordings, shop.time.total()), (3, 10_800.0));
        assert_eq!(all.places[0].folder.as_deref(), Some("shop"), "with the old recording it took the most time");
        assert_eq!(numbers.places.iter().map(|place| place.recordings).sum::<usize>(), numbers.recordings);

        // Each the parent of the other: the way to the top still ends.
        let circle =
            Metadata { folders: vec![folder("a", Some("b"), ""), folder("b", Some("a"), "")], ..Metadata::default() };
        let lost = [in_folder(file("x", 0, 60.0), "a")];
        assert_eq!(count(&lost, &circle, &ask(None, Period::Week)).places.len(), 1);
    }

    const NOTES: &str = "## Кратко\nРешили быстро. [00:10]\n\n## Задачи\n- [ ] Отправить смету [12:34]\n- [x] Позвонить Марине\n  * [ ] Уточнить сроки [1:02:03]\n- просто пункт [ ]\n- [ ]\n# - [ ] не задача, а заголовок";

    #[test]
    fn the_tasks_of_a_summary_are_its_points_with_a_box() {
        let found = |text: &str| -> Vec<(usize, String, bool)> {
            tasks_in(text).into_iter().map(|task| (task.line, task.text, task.is_done)).collect()
        };
        // The line is the one that `str::lines` counts: that is how a tick finds its task again.
        let tasks = found(NOTES);
        assert_eq!(
            tasks,
            [
                (4, "Отправить смету [12:34]".to_owned(), false),
                (5, "Позвонить Марине".to_owned(), true),
                (6, "Уточнить сроки [1:02:03]".to_owned(), false),
            ]
        );
        for (line, text, is_done) in tasks {
            assert_eq!(task_at(NOTES, line), Some(Task { line, text, is_done }));
        }
        // A point without a box, a box without words, a heading, and a line that is not there.
        for no_task in [0, 1, 2, 3, 7, 8, 9, 99] {
            assert_eq!(task_at(NOTES, no_task), None, "line {no_task}");
        }
        // Lines from Windows, a big letter in the box, and the other signs of a list.
        let other = "* [X] Раз\r\n• [ ] Два\r\n-[ ] не пункт\r\n- [] не коробка\r\n- [ ]Три";
        assert_eq!(
            found(other),
            [(0, "Раз".to_owned(), true), (1, "Два".to_owned(), false), (4, "Три".to_owned(), false)]
        );
        for nothing in ["", "- [", "- [ ", "- [я] не коробка", "[ ] не пункт"] {
            assert!(tasks_in(nothing).is_empty(), "{nothing:?}");
        }
    }

    #[test]
    fn open_tasks_come_from_the_summaries_of_all_time_with_the_newest_recording_first() {
        let entries = [
            summed_up(file("a year ago", 365, 60.0), "- [ ] Продлить домен [00:05]"),
            summed_up(call("today", 0, 60.0, 50.0), NOTES),
            file("not summed up", 0, 60.0),
            summed_up(file("last week", 8, 60.0), "## Кратко\nБез задач."),
            summed_up(file("all done", 3, 60.0), "- [x] Готово"),
            in_folder(summed_up(file("in a folder", 2, 60.0), "- [ ] Раз\n- [ ] Два"), "work"),
        ];
        let meta = Metadata { folders: vec![folder("work", None, "")], ..Metadata::default() };
        let numbers = count(&entries, &meta, &ask(None, Period::Week));
        let groups: Vec<(&str, usize)> = numbers.tasks.iter().map(|of| (of.entry.as_str(), of.tasks.len())).collect();
        // A summary without a box is no group. One whose tasks are all ticked is, so that a tick can be taken back.
        assert_eq!(groups, [("today", 3), ("in a folder", 2), ("all done", 1), ("a year ago", 1)]);
        assert_eq!((numbers.open_tasks(), numbers.recordings_with_open_tasks(), numbers.summaries), (5, 3, 5));
        assert_eq!(numbers.recordings, 4, "the period is a week, and the tasks are of all time");
        assert_eq!((numbers.tasks[0].name.as_str(), numbers.tasks[0].day), ("today", Some(TODAY)));
        assert_eq!(numbers.tasks[3].day, Some(Date::constant(2025, 12, 22)));
        // The order does not depend on the order in which the library hands its recordings over.
        let mut turned = entries.to_vec();
        turned.reverse();
        assert_eq!(count(&turned, &meta, &ask(None, Period::Week)).tasks, numbers.tasks);
        // Made in the same moment, two recordings still have a place each.
        let twins = [summed_up(file("b", 0, 1.0), "- [ ] Б"), summed_up(file("a", 0, 1.0), "- [ ] А")];
        let order: Vec<String> =
            counted(&twins, &ask(None, Period::All)).tasks.into_iter().map(|of| of.entry).collect();
        assert_eq!(order, ["a", "b"]);

        // A chosen folder has the tasks of its own recordings.
        let work = count(&entries, &meta, &ask(Some("work"), Period::Week));
        assert_eq!((work.open_tasks(), work.recordings_with_open_tasks(), work.summaries), (2, 1, 1));
        assert_eq!(work.tasks.len(), 1);
    }

    #[test]
    fn the_share_of_talk_is_counted_by_the_time_of_the_lines_of_two_sides() {
        let (me, others) = (Some(Speaker::Me), Some(Speaker::Others));
        // A few words can take long, and many words can be said fast: time counts, not letters.
        let call =
            [line(me, 30.0, "Да"), line(others, 6.0, "Давайте пройдёмся по всем пунктам"), line(others, 4.0, "Так")];
        assert_eq!(my_share(&call), Some(0.75));
        // One side alone, and a file that has no sides at all, are not a conversation.
        assert_eq!(my_share(&call[..1]), None);
        assert_eq!(my_share(&call[1..]), None);
        assert_eq!(my_share(&[line(None, 5.0, "Привет"), line(None, 5.0, "Привет")]), None);
        assert_eq!(my_share(&[]), None);
    }

    /// Lines from another program may have no length, or end before they begin.
    #[test]
    fn without_times_the_share_of_talk_is_counted_by_letters() {
        let (me, others) = (Some(Speaker::Me), Some(Speaker::Others));
        let call = [line(me, 0.0, "Раз"), line(others, -3.0, "Раз, два и"), line(others, f64::NAN, "ещё")];
        let share = my_share(&call).unwrap();
        assert!((share - 3.0 / 16.0).abs() < 1e-6, "3 of 16 letters are mine, not {share}");
        // A line that ends before it begins counts as nothing next to lines that are in order.
        let call = [line(me, 10.0, "Раз"), line(others, -3.0, "Раз, два и"), line(others, 10.0, "ещё")];
        assert_eq!(my_share(&call), Some(0.5));
        assert_eq!(my_share(&[line(me, 0.0, ""), line(others, 0.0, "")]), None, "nothing was said at all");
    }
}
