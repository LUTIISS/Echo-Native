//! How a call went: what can be counted from its two tracks, the moments that a model has pointed at, and what both
//! come down to.
//!
//! No number without its evidence. Counting needs no model. A model only names moments with a quote, and a quote that
//! is not in the transcript takes its moment along. The score is a sum of what was found and counted, so a screen can
//! show what it is made of. All of it is an estimate by words and behaviour. Nothing is guessed from a voice.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::model::{Entry, Segment, Speaker};
use crate::overview::my_share;

/// What a model has found in a call. The numbers and the score are not kept: they are counted when they are shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    /// In the order of the call.
    #[serde(default, deserialize_with = "readable")]
    pub moments: Vec<Moment>,
    /// Who found them.
    #[serde(default)]
    pub model: String,
    /// ISO 8601.
    #[serde(default)]
    pub created_at: String,
    /// How many moments the model has named whose words were not in the transcript. They are not among the moments,
    /// and a screen can say that they were thrown away.
    #[serde(default, skip_serializing_if = "is_none")]
    pub unfound: usize,
}

fn is_none(count: &usize) -> bool {
    *count == 0
}

/// The moments of an analysis that the transcript still has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked {
    /// In the order of the call, each at the line where its quote stands now.
    pub moments: Vec<Moment>,
    /// How many are gone, because the text was made again since they were found.
    pub lost: usize,
}

impl Analysis {
    /// Looks for every quote in the transcript as it is now. The text of a recording can be made again, and a moment
    /// whose words are not there any more proves nothing.
    pub fn checked(&self, segments: &[Segment]) -> Checked {
        let found: Vec<Moment> = self.moments.iter().filter_map(|moment| find(moment.clone(), segments)).collect();
        let mut checked = Checked { lost: self.moments.len() - found.len(), moments: found };
        checked.moments.sort_by(|a, b| a.at.total_cmp(&b.at));
        checked
    }
}

/// How long a recording is, in seconds: as long as its sound, or as far as its last line reaches where nobody knows.
pub fn length_of(entry: &Entry) -> f64 {
    let said = entry.segments.iter().map(|line| line.end_time).fold(0.0, f64::max);
    entry.audio_duration.filter(|seconds| seconds.is_finite() && *seconds > 0.0).unwrap_or(said)
}

/// How tense a recording was, by what its analysis has found and its text still has. `None` before a model has looked.
/// Whoever shows this number anywhere gets it from here, so that it is the same everywhere.
pub fn score_of(entry: &Entry) -> Option<Score> {
    let checked = entry.analysis.as_ref()?.checked(&entry.segments);
    Some(Score::of(&checked.moments, count(&entry.segments).as_ref(), length_of(entry)))
}

/// A later version may know more kinds of moments. What cannot be read is left out: it must not cost the recording.
fn readable<'de, D: Deserializer<'de>>(moments: D) -> Result<Vec<Moment>, D::Error> {
    let moments = Vec::<Value>::deserialize(moments)?;
    Ok(moments.into_iter().filter_map(|moment| serde_json::from_value(moment).ok()).collect())
}

/// A few words of a call that say how it went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    /// Seconds into the recording: where the line of the quote begins.
    pub at: f64,
    /// `None` in a file, which has no speakers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<Speaker>,
    pub kind: Kind,
    /// 1 slight, 2 clear, 3 strong.
    pub weight: u8,
    /// Words of the transcript.
    pub quote: String,
    /// What makes it so, half a sentence of the model.
    pub why: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Irritation, a reproach, pressure, an ultimatum.
    Tension,
    /// A doubt or a no, said without heat.
    Objection,
    /// What takes the heat out: an apology, a concession, a joke that both take well.
    Relief,
    /// Both sides settle something.
    Agreement,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Tension, Self::Objection, Self::Relief, Self::Agreement];
}

// What a model has said

/// How many moments a call has at most. More would not be read.
pub const MOST_MOMENTS: usize = 12;

/// What a line of the model's answer has turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// No moment at all: a dash, a word around the list, half a line.
    Nothing,
    /// A moment whose words nobody has said around that time. It is passed over, and it can be counted.
    Unfound,
    /// A moment that was there already, or one more than a call has room for that is no stronger than the others.
    Known,
    /// A new moment, or a stronger reading of a known one.
    Taken,
}

/// Takes one line of the model's answer: a moment as JSON, whose quote is looked for in the transcript. Whatever is no
/// moment, and every moment that cannot be found, is passed over. Says what the line was.
///
/// A call has room for [`MOST_MOMENTS`]. A recording that is read in parts may bring more: then a stronger moment takes
/// the place of the weakest one, the earliest of them, so that what stays is what people will remember.
pub fn take(moments: &mut Vec<Moment>, line: &str, segments: &[Segment]) -> Line {
    let Some(named) = parse(line) else { return Line::Nothing };
    let Some(found) = find(named, segments) else { return Line::Unfound };
    // The same words once more, or some of them: the stronger reading stays.
    let is_same = |known: &Moment| known.at == found.at && overlap(&words(&known.quote), &words(&found.quote));
    if let Some(known) = moments.iter_mut().find(|known| is_same(known)) {
        if found.weight <= known.weight {
            return Line::Known;
        }
        *known = found;
        return Line::Taken;
    }
    if moments.len() >= MOST_MOMENTS {
        let weakest = (0..moments.len()).min_by_key(|index| moments[*index].weight);
        match weakest.filter(|index| moments[*index].weight < found.weight) {
            Some(index) => drop(moments.remove(index)),
            None => return Line::Known,
        }
    }
    let place = moments.partition_point(|known| known.at <= found.at);
    moments.insert(place, found);
    Line::Taken
}

/// Whether an answer without a single moment says that there is none: a dash, as the model is told to answer, or an
/// empty list. Anything else was no answer to the question, and nobody may read it as "a calm call".
pub fn says_nothing_found(answer: &str) -> bool {
    let is_sign = |line: &&str| !matches!(line.trim_matches('`'), "" | "json" | "jsonl");
    let mut lines = answer.lines().map(str::trim).filter(is_sign);
    matches!((lines.next(), lines.next()), (Some("-" | "—" | "–" | "[]"), None))
}

/// `{"at": "12:34", "who": "others", "kind": "tension", "weight": 2, "quote": "…", "why": "…"}`. Models differ in small
/// things: a time in brackets, a number in quotes, a comma after the line.
fn parse(line: &str) -> Option<Moment> {
    let line = line.trim().trim_end_matches(',');
    let value: Value = serde_json::from_str(line.get(line.find('{')?..)?).ok()?;
    let text = |key: &str| value[key].as_str().map(str::trim).filter(|text| !text.is_empty());
    let number = |key: &str| value[key].as_f64().or_else(|| text(key)?.parse().ok());
    let kind = match text("kind")?.to_lowercase().as_str() {
        "tension" => Kind::Tension,
        "objection" => Kind::Objection,
        "relief" => Kind::Relief,
        "agreement" => Kind::Agreement,
        _ => return None,
    };
    let who = match text("who").map(str::to_lowercase).as_deref() {
        Some("me") => Some(Speaker::Me),
        Some("others") => Some(Speaker::Others),
        _ => None,
    };
    Some(Moment {
        at: value["at"].as_f64().or_else(|| seconds(text("at")?))?,
        who,
        kind,
        weight: number("weight").map_or(1, |weight| weight.clamp(1.0, 3.0) as u8),
        quote: text("quote")?.trim_matches(['"', '«', '»', '“', '”', '„']).to_owned(),
        why: text("why").unwrap_or_default().to_owned(),
    })
}

/// `12:34`, `1:02:34` or `[12:34]`.
fn seconds(time: &str) -> Option<f64> {
    let parts: Vec<&str> = time.trim_matches(['[', ']', ' ']).split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    parts.iter().try_fold(0.0, |sum, part| Some(sum * 60.0 + part.trim().parse::<f64>().ok()?))
}

/// The moment as the transcript has it: with the time and the speaker of the line in which its quote begins. `None` if
/// nobody has said that around that time.
fn find(moment: Moment, segments: &[Segment]) -> Option<Moment> {
    /// Models name a neighbouring line now and then, in seconds.
    const NEAR: f64 = 60.0;
    let quote = words(&moment.quote);
    // "Да" stands everywhere and proves nothing.
    if quote.len() < 2 {
        return None;
    }
    // Whisper cuts long sentences in two, so a quote may begin in one line and end in the next of the same speaker.
    let near = segments.iter().filter(|segment| (segment.start_time - moment.at).abs() <= NEAR);
    let said: Vec<(String, &Segment)> =
        near.flat_map(|segment| words(&segment.text).into_iter().map(move |word| (word, segment))).collect();
    let is_quote = |place: &&[(String, &Segment)]| {
        place.iter().map(|(word, _)| word).eq(&quote)
            && place.iter().all(|(_, line)| line.speaker == place[0].1.speaker)
    };
    let distance = |line: &Segment| (line.start_time - moment.at).abs();
    let line = said
        .windows(quote.len())
        .filter(is_quote)
        .map(|place| place[0].1)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    Some(Moment { at: line.start_time, who: line.speaker, ..moment })
}

/// The words of a text without their signs, the way they are compared: "Всё, хватит!" and "все хватит" are the same.
fn words(text: &str) -> Vec<String> {
    let words = text.split(|sign: char| !sign.is_alphanumeric()).filter(|word| !word.is_empty());
    words.map(|word| word.to_lowercase().replace('ё', "е")).collect()
}

/// Whether two quotes of one line share a stretch of words: one stands in the other, or begins the way that one ends.
fn overlap(one: &[String], other: &[String]) -> bool {
    let holds = |text: &[String], part: &[String]| text.windows(part.len().max(1)).any(|place| place == part);
    let meets = |first: &[String], next: &[String]| (2..=next.len()).any(|count| first.ends_with(&next[..count]));
    holds(one, other) || holds(other, one) || meets(one, other) || meets(other, one)
}

// What can be counted

/// How a conversation of two sides was held.
#[derive(Clone, Debug, PartialEq)]
pub struct Numbers {
    /// Seconds from the first word to the last one.
    pub length: f64,
    /// How much of the talking was mine, from 0 to 1.
    pub my_share: f32,
    pub me: Side,
    pub others: Side,
    /// How many seconds I usually wait before I answer: the middle one of all pauses. `None` with fewer than five.
    pub answer_after: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    /// Seconds of talking.
    pub talked: f64,
    pub words: usize,
    /// When this side cut the other one short, in seconds into the recording.
    pub interruptions: Vec<f64>,
    /// The longest time this side talked without the other one having more than a word or two in between.
    pub monologue: Option<Monologue>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monologue {
    pub at: f64,
    pub seconds: f64,
}

impl Side {
    /// Words per minute of its own talking. `None` before it has talked for a minute: the pace of "да, хорошо" says
    /// nothing.
    pub fn pace(&self) -> Option<f64> {
        (self.talked >= 60.0).then(|| self.words as f64 / (self.talked / 60.0))
    }
}

/// Fewer words than this do not take the floor: "ага", "да, да".
const TAKES_THE_FLOOR: usize = 3;

/// Counts what the times and the words of two sides say. `None` unless both have something to say.
pub fn count(segments: &[Segment]) -> Option<Numbers> {
    let my_share = my_share(segments)?;
    let mut lines: Vec<&Segment> = segments.iter().filter(|segment| segment.speaker.is_some()).collect();
    lines.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
    let side = |who: Speaker| {
        let own = || lines.iter().filter(move |line| line.speaker == Some(who));
        Side {
            talked: own().map(|line| (line.end_time - line.start_time).max(0.0)).sum(),
            words: own().map(|line| words(&line.text).len()).sum(),
            interruptions: interruptions(&lines, who),
            monologue: monologue(&lines, who),
        }
    };
    let begin = lines.first()?.start_time;
    let end = lines.iter().map(|line| line.end_time).fold(begin, f64::max);
    Some(Numbers {
        length: end - begin,
        my_share,
        me: side(Speaker::Me),
        others: side(Speaker::Others),
        answer_after: answer_after(&lines),
    })
}

fn takes_the_floor(line: &Segment) -> bool {
    words(&line.text).len() >= TAKES_THE_FLOOR
}

/// When `who` began to talk in the middle of a phrase of the other side, and the other side gave way. The times of a
/// transcript are good to about half a second, so what is close is not counted.
fn interruptions(lines: &[&Segment], who: Speaker) -> Vec<f64> {
    /// The other side had been talking for this long. Two who begin at once only collide.
    const UNDERWAY: f64 = 1.0;
    /// It still had this much to say when it was cut short.
    const LEFT: f64 = 0.7;
    /// And it fell silent this soon. Whoever talks on was not interrupted.
    const GAVE_WAY: f64 = 3.0;
    /// No phrase is longer, so nobody has to look further back.
    const LONGEST: f64 = 120.0;
    let mut times = Vec::new();
    let mut last: Option<f64> = None;
    for (index, line) in lines.iter().enumerate() {
        if line.speaker != Some(who) || !takes_the_floor(line) {
            continue;
        }
        let since = |known: &Segment| line.start_time - known.start_time;
        let before = lines[..index].iter().rev().take_while(|known| since(known) <= LONGEST);
        let is_cut_short = |known: &&&Segment| {
            known.speaker != Some(who)
                && since(known) >= UNDERWAY
                && (LEFT..=GAVE_WAY).contains(&(known.end_time - line.start_time))
        };
        let Some(cut) = before.into_iter().find(is_cut_short) else { continue };
        // Its next phrase would have come at once if it had not given way.
        let mut after = lines[index + 1..].iter().take_while(|next| next.start_time < line.end_time);
        let talks_on = after.any(|next| next.speaker != Some(who) && takes_the_floor(next));
        // A phrase is cut short once, however many lines the transcript has for whoever did it.
        if !talks_on && last != Some(cut.start_time) {
            last = Some(cut.start_time);
            times.push(line.start_time);
        }
    }
    times
}

fn monologue(lines: &[&Segment], who: Speaker) -> Option<Monologue> {
    /// A longer silence ends it.
    const BREATH: f64 = 3.0;
    let mut longest: Option<Monologue> = None;
    let mut run: Option<(f64, f64)> = None;
    for line in lines {
        if line.speaker != Some(who) {
            if takes_the_floor(line) {
                run = None;
            }
            continue;
        }
        let (begin, end) = match run {
            Some((begin, end)) if line.start_time - end < BREATH => (begin, end.max(line.end_time)),
            _ => (line.start_time, line.end_time),
        };
        run = Some((begin, end));
        if longest.is_none_or(|known| end - begin > known.seconds) {
            longest = Some(Monologue { at: begin, seconds: end - begin });
        }
    }
    longest
}

fn answer_after(lines: &[&Segment]) -> Option<f64> {
    /// Fewer say nothing about a habit.
    const ENOUGH: usize = 5;
    /// After a longer silence it is no answer any more, but a new beginning.
    const LONGEST: f64 = 10.0;
    let mut pauses: Vec<f64> = lines
        .windows(2)
        .filter(|pair| pair[0].speaker == Some(Speaker::Others) && pair[1].speaker == Some(Speaker::Me))
        .map(|pair| pair[1].start_time - pair[0].end_time)
        .filter(|pause| (0.0..=LONGEST).contains(pause))
        .collect();
    pauses.sort_by(f64::total_cmp);
    (pauses.len() >= ENOUGH).then(|| pauses[pauses.len() / 2])
}

// The score

/// How tense a call was, from 0 to 100, and what that is made of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Score {
    pub total: i32,
    /// They add up to the total. Without those that count for nothing.
    pub parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub of: Of,
    /// How many there were, also where only some of them count.
    pub count: usize,
    /// Below zero for what takes the heat out.
    pub points: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Of {
    Tension,
    Objections,
    Interruptions,
    Relief,
}

/// The score in a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Calm,
    /// People who want different things and work on it.
    Working,
    Tense,
}

impl Level {
    /// The highest score of the first two. A scale draws its parts with these.
    pub const CALM_UP_TO: i32 = 24;
    pub const WORKING_UP_TO: i32 = 49;

    /// The word for a score, wherever it is shown.
    pub fn of(total: i32) -> Self {
        if total <= Self::CALM_UP_TO {
            Self::Calm
        } else if total <= Self::WORKING_UP_TO {
            Self::Working
        } else {
            Self::Tense
        }
    }
}

impl Score {
    pub fn level(&self) -> Level {
        Level::of(self.total)
    }

    /// Adds up the moments of a call and, where it has two sides, how often they cut each other short. `length` is that
    /// of the recording, in seconds.
    pub fn of(moments: &[Moment], numbers: Option<&Numbers>, length: f64) -> Self {
        /// For every step of the weight. One strong moment of tension makes a call no longer calm, two make it tense.
        const TENSION: f64 = 9.0;
        const OBJECTION: f64 = 3.0;
        const RELIEF: f64 = 4.0;
        /// Interruptions belong to a lively talk. So many in ten minutes count for nothing.
        const USUAL: f64 = 2.0;
        const INTERRUPTION: f64 = 1.5;
        /// All of them together. Nobody calls a call tense for that alone.
        const INTERRUPTIONS: f64 = 20.0;
        /// In a longer call the same moments weigh less, by as much as it is longer.
        const HALF_AN_HOUR: f64 = 30.0 * 60.0;

        let of = |kind: Kind| moments.iter().filter(move |moment| moment.kind == kind);
        let weight = |kind: Kind| of(kind).map(|moment| f64::from(moment.weight)).sum::<f64>();
        let shrink = (HALF_AN_HOUR / length.max(1.0)).min(1.0);
        let cuts = numbers.map_or(0, |numbers| numbers.me.interruptions.len() + numbers.others.interruptions.len());
        let unusual = (cuts as f64 - USUAL * length / 600.0).max(0.0);
        let parts = [
            (Of::Tension, of(Kind::Tension).count(), TENSION * weight(Kind::Tension)),
            (Of::Objections, of(Kind::Objection).count(), OBJECTION * weight(Kind::Objection)),
            (Of::Interruptions, cuts, (INTERRUPTION * unusual).min(INTERRUPTIONS)),
            (Of::Relief, of(Kind::Relief).count(), -RELIEF * weight(Kind::Relief)),
        ];
        let whole = parts.map(|(of, count, points)| Part { of, count, points: (points * shrink).round() as i32 });
        let mut parts: Vec<Part> = whole.into_iter().filter(|part| part.points != 0).collect();
        // Their sum stands above them on the screen, and it has its limits. The largest part gives up what is beyond.
        let sum: i32 = parts.iter().map(|part| part.points).sum();
        let total = sum.clamp(0, 100);
        if let Some(largest) = parts.iter_mut().max_by_key(|part| part.points.abs()) {
            largest.points += total - sum;
        }
        Self { total, parts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(who: Speaker, start: f64, end: f64, text: &str) -> Segment {
        Segment { id: format!("{start}"), start_time: start, end_time: end, text: text.into(), speaker: Some(who) }
    }

    const ME: Speaker = Speaker::Me;
    const OTHERS: Speaker = Speaker::Others;

    /// What a model answers about one moment.
    fn said(at: &str, who: &str, kind: &str, weight: u8, quote: &str) -> String {
        serde_json::json!({"at": at, "who": who, "kind": kind, "weight": weight, "quote": quote, "why": "упрёк"})
            .to_string()
    }

    fn taken(answer: &[String], call: &[Segment]) -> Vec<Moment> {
        let mut moments = Vec::new();
        for line in answer {
            take(&mut moments, line, call);
        }
        moments
    }

    /// What each line of an answer was.
    fn read(answer: &[String], call: &[Segment]) -> Vec<Line> {
        let mut moments = Vec::new();
        answer.iter().map(|line| take(&mut moments, line, call)).collect()
    }

    /// A call about a delay, with nobody real in it.
    fn delay() -> Vec<Segment> {
        vec![
            line(OTHERS, 2.0, 6.0, "Добрый день. Времени у нас мало, давайте сразу к делу."),
            line(ME, 7.0, 9.0, "Добрый день, конечно."),
            line(OTHERS, 10.0, 16.0, "Мы ждали макеты в пятницу. Сегодня среда, и их всё ещё нет."),
            line(ME, 17.0, 24.0, "Да, это наша задержка, извините. Каталог готов, показываю сейчас."),
            line(OTHERS, 25.0, 32.0, "Понимаете, вы это уже второй раз говорите."),
            line(OTHERS, 76.0, 84.0, "Если в январе снова будет сдвиг, мы уйдём к другим, говорю сразу."),
            line(ME, 85.0, 90.0, "Услышал. Двенадцать рабочих дней я подтверждаю."),
        ]
    }

    #[test]
    fn a_moment_counts_only_if_its_words_are_in_the_transcript() {
        let call = delay();
        let found = |answer: &str| taken(&[answer.to_owned()], &call).pop();
        let moment = found(&said("00:10", "others", "tension", 2, "Сегодня среда, и их всё ещё нет.")).unwrap();
        assert_eq!((moment.at, moment.who, moment.kind, moment.weight), (10.0, Some(OTHERS), Kind::Tension, 2));
        assert_eq!((moment.quote.as_str(), moment.why.as_str()), ("Сегодня среда, и их всё ещё нет.", "упрёк"));
        // Other signs, other capitals, е for ё, and a time that is a line off: these are the same words.
        let moment = found(&said("[00:17]", "others", "tension", 1, "«сегодня среда — и их все еще нет»")).unwrap();
        assert_eq!((moment.at, moment.quote.as_str()), (10.0, "сегодня среда — и их все еще нет"));

        // Invented, retold, from another minute, or a word that proves nothing.
        for (at, quote) in [
            ("00:10", "Это просто безобразие"),
            ("00:10", "Макетов всё ещё нет в среду"),
            ("05:10", "Сегодня среда, и их всё ещё нет"),
            ("00:07", "конечно"),
            ("00:07", "  "),
        ] {
            assert_eq!(found(&said(at, "others", "tension", 3, quote)), None, "{at} {quote}");
        }
        // The transcript knows better who has said it.
        let moment = found(&said("00:17", "others", "relief", 1, "это наша задержка, извините")).unwrap();
        assert_eq!((moment.at, moment.who), (17.0, Some(ME)));
    }

    #[test]
    fn an_answer_in_another_shape_is_understood_and_what_is_no_moment_is_passed_over() {
        let call = delay();
        for nothing in
            ["", "-", "```json", "[", "Here are the moments:", "{\"at\": \"00:10\"", "{}", "null", "{\"at\": 10}"]
        {
            assert_eq!(taken(&[nothing.to_owned()], &call), [], "{nothing}");
        }
        assert_eq!(taken(&[said("00:10", "others", "boredom", 1, "Мы ждали макеты")], &call), [], "no such kind");
        assert_eq!(taken(&[said("soon", "others", "tension", 1, "Мы ждали макеты")], &call), [], "no such time");
        // A comma after the line, a list around it, numbers in quotes or as seconds, a weight nobody has asked for.
        let odd =
            r#"[{"at": "0:00:10", "who": "Others", "kind": "Tension", "weight": "9", "quote": "Мы ждали макеты"},"#;
        let moment = taken(&[odd.trim_start_matches('[').to_owned()], &call).pop().unwrap();
        assert_eq!((moment.at, moment.weight, moment.why.as_str()), (10.0, 3, ""));
        let odd = r#"- {"at": 10.4, "kind": "objection", "quote": "Мы ждали макеты", "why": " срок "},"#;
        let moment = taken(&[odd.to_owned()], &call).pop().unwrap();
        assert_eq!((moment.at, moment.who, moment.weight, moment.why.as_str()), (10.0, Some(OTHERS), 1, "срок"));
    }

    #[test]
    fn moments_stand_in_the_order_of_the_call_once_each_and_not_too_many() {
        let call = delay();
        let answer = [
            said("01:16", "others", "tension", 3, "мы уйдём к другим"),
            said("00:10", "others", "tension", 1, "Мы ждали макеты в пятницу"),
            said("00:17", "me", "relief", 1, "извините. Каталог готов"),
            // The same words again, and a part of them: the stronger reading stays.
            said("00:10", "others", "objection", 2, "ждали макеты в пятницу"),
            said("00:10", "others", "tension", 1, "Мы ждали макеты"),
            // Other words of the same line are another moment.
            said("00:10", "others", "tension", 1, "их всё ещё нет"),
        ];
        let moments = taken(&answer, &call);
        let seen: Vec<(f64, Kind, u8)> = moments.iter().map(|moment| (moment.at, moment.kind, moment.weight)).collect();
        assert_eq!(
            seen,
            [(10.0, Kind::Objection, 2), (10.0, Kind::Tension, 1), (17.0, Kind::Relief, 1), (76.0, Kind::Tension, 3)]
        );
        assert_eq!(take(&mut moments.clone(), &answer[0], &call), Line::Known, "nothing new");
        // What each line was: three new ones, a stronger reading, a part of known words, and other words.
        let was = read(&answer, &call);
        assert_eq!(was, [Line::Taken, Line::Taken, Line::Taken, Line::Taken, Line::Known, Line::Taken]);

        let long: Vec<Segment> = (0..30)
            .map(|n| line(OTHERS, f64::from(n) * 10.0, f64::from(n) * 10.0 + 5.0, &format!("Фраза {n}")))
            .collect();
        let answer: Vec<String> = (0..30)
            .map(|n| {
                said(&format!("{:02}:{:02}", n * 10 / 60, n * 10 % 60), "others", "tension", 1, &format!("фраза {n}"))
            })
            .collect();
        assert_eq!(taken(&answer, &long).len(), MOST_MOMENTS);
        assert_eq!(read(&answer, &long)[MOST_MOMENTS..], [Line::Known; 18], "no stronger than what is there");
        // A recording that is read in parts brings more than a call has room for. Then the strongest stay, in the
        // order of the call: a clear moment late in it takes the place of the first slight one.
        let mut answer = answer;
        answer.push(said("04:50", "others", "tension", 2, "фраза 29"));
        answer.push(said("04:40", "others", "tension", 3, "фраза 28"));
        let moments = taken(&answer, &long);
        let seen: Vec<(f64, u8)> = moments.iter().map(|moment| (moment.at, moment.weight)).collect();
        assert_eq!(seen.len(), MOST_MOMENTS);
        assert_eq!(seen[..2], [(20.0, 1), (30.0, 1)], "the first two slight ones have given way");
        assert_eq!(seen[10..], [(280.0, 3), (290.0, 2)]);
    }

    #[test]
    fn a_line_says_whether_it_named_a_moment_that_is_not_in_the_text_and_a_dash_says_that_there_is_none() {
        let call = delay();
        let answer = [
            "```json".to_owned(),
            said("00:10", "others", "tension", 2, "Сегодня среда, и их всё ещё нет"),
            said("00:10", "others", "tension", 2, "Это просто безобразие"),
            said("09:10", "others", "tension", 2, "Сегодня среда, и их всё ещё нет"),
            "```".to_owned(),
        ];
        assert_eq!(read(&answer, &call), [Line::Nothing, Line::Taken, Line::Unfound, Line::Unfound, Line::Nothing]);
        // "There is nothing" is said with a dash, as the model is told, with a list that is empty, and inside a fence.
        for nothing in ["-", " — \n", "–", "[]", "```\n-\n```", "```json\n[]\n```\n"] {
            assert!(says_nothing_found(nothing), "{nothing:?}");
        }
        // No answer at all, an answer about something else, and one that goes on after the dash are not that.
        for other in ["", "  \n", "```\n```", "Не могу помочь с этим.", "- \nно вообще-то", "{}", "null", "- -"]
        {
            assert!(!says_nothing_found(other), "{other:?}");
        }
    }

    #[test]
    fn moments_whose_words_are_gone_from_a_text_that_was_made_again_are_gone_too() {
        let call = delay();
        let answer = [
            said("01:16", "others", "tension", 3, "мы уйдём к другим"),
            said("00:10", "others", "tension", 1, "Мы ждали макеты в пятницу"),
            said("00:17", "me", "relief", 1, "извините. Каталог готов"),
        ];
        let moments = taken(&answer, &call);
        let analysis = Analysis { moments, model: "Claude Opus".into(), created_at: "2026-12-22".into(), unfound: 0 };
        // The text as it was: every moment is where it was.
        assert_eq!(analysis.checked(&call), Checked { moments: analysis.moments.clone(), lost: 0 });
        // The text was written down once more. One phrase is heard differently, one begins two seconds later, and
        // one is said by the other side by now.
        let mut again = call.clone();
        again[2].text = "Мы ждали макеты ещё в пятницу. Сегодня среда.".into();
        (again[3].start_time, again[3].speaker) = (19.0, Some(OTHERS));
        again[5].start_time = 78.0;
        let checked = analysis.checked(&again);
        let seen: Vec<(f64, Option<Speaker>, Kind)> =
            checked.moments.iter().map(|moment| (moment.at, moment.who, moment.kind)).collect();
        assert_eq!(seen, [(19.0, Some(OTHERS), Kind::Relief), (78.0, Some(OTHERS), Kind::Tension)]);
        assert_eq!(checked.lost, 1, "the words about Friday are not there any more");
        assert_eq!(analysis.checked(&[]), Checked { moments: Vec::new(), lost: 3 });

        // Whoever shows a score gets it from what the text still has: the page of the call and the overview alike.
        let recording = |lines: &[Segment], analysis: Option<&Analysis>| {
            let about = serde_json::json!({"id": "1", "fileName": "Созвон.m4a", "createdAt": "2026-12-22T10:00:00Z"});
            let entry: Entry = serde_json::from_value(about).unwrap();
            Entry { segments: lines.to_vec(), analysis: analysis.cloned(), ..entry }
        };
        let before = score_of(&recording(&call, Some(&analysis)));
        let after = score_of(&recording(&again, Some(&analysis)));
        assert_eq!(before, Some(Score::of(&analysis.moments, count(&call).as_ref(), 90.0)));
        assert_eq!(after, Some(Score::of(&checked.moments, count(&again).as_ref(), 90.0)));
        assert!(after.unwrap().total < before.unwrap().total, "the reproach about Friday counts for nothing now");
        assert_eq!(score_of(&recording(&call, None)), None, "before a model has looked there is no score");
    }

    /// A working day of talk: three hours, a phrase every four seconds. Counting it must not be felt.
    #[test]
    fn a_call_of_three_hours_is_counted_in_a_blink() {
        let phrase = |index: usize| {
            let start = index as f64 * 4.0;
            // Every tenth phrase begins before the one before it has ended.
            let early = if index % 10 == 9 { 1.5 } else { 0.0 };
            let who = if index.is_multiple_of(2) { OTHERS } else { ME };
            line(who, start - early, start + 3.6, "И какой у вас срок по этой части работы")
        };
        let call: Vec<Segment> = (0..2700).map(phrase).collect();
        let answer: Vec<String> = (0..12)
            .map(|n| said(&format!("{}:{:02}:00", n / 4, n % 4 * 15), "others", "tension", 2, "И какой у вас срок"))
            .collect();
        let started = std::time::Instant::now();
        let numbers = count(&call).unwrap();
        let moments = taken(&answer, &call);
        let analysis = Analysis { moments, model: String::new(), created_at: String::new(), unfound: 0 };
        let checked = analysis.checked(&call);
        let score = Score::of(&checked.moments, Some(&numbers), numbers.length);
        let took = started.elapsed();
        assert!((numbers.length - 10_800.0).abs() < 5.0, "{}", numbers.length);
        assert_eq!((numbers.me.words, numbers.others.words), (1350 * 9, 1350 * 9));
        assert_eq!(numbers.me.interruptions.len() + numbers.others.interruptions.len(), 270);
        assert_eq!((checked.moments.len(), checked.lost), (12, 0));
        assert!(score.total > 0 && score.total < 100, "{score:?}");
        // A hundredth of a second on a usual computer. A test that runs next to a hundred others gets a second.
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn a_quote_may_run_over_two_lines_of_one_speaker_and_the_nearest_of_two_places_is_meant() {
        let call = [
            line(OTHERS, 10.0, 14.0, "Мы посмотрели смету и, честно"),
            line(OTHERS, 14.0, 18.0, "говоря, это дорого."),
            line(ME, 18.5, 20.0, "Это дорого"),
            line(OTHERS, 60.0, 62.0, "Повторю, это дорого."),
        ];
        let at =
            |time: &str, quote: &str| taken(&[said(time, "others", "objection", 1, quote)], &call).pop().map(|m| m.at);
        assert_eq!(at("00:10", "честно говоря, это дорого"), Some(10.0), "where it begins");
        assert_eq!(at("00:14", "это дорого. Это дорого"), None, "two people have said these");
        assert_eq!(at("00:58", "это дорого"), Some(60.0));
        assert_eq!(at("00:13", "это дорого"), Some(14.0));
    }

    /// Worked out by hand, with the times next to each line.
    #[test]
    fn who_talked_how_long_and_who_cut_whom_short() {
        let call = [
            line(OTHERS, 0.0, 10.0, "Мы ждали макеты в пятницу, а сегодня среда"),
            // Begins 1.5 seconds before they have finished, and they stop.
            line(ME, 8.5, 12.0, "Да, это наша задержка"),
            line(OTHERS, 12.5, 20.0, "В прошлый раз было то же самое"),
            // No interruption, and no end of what they are saying.
            line(ME, 15.0, 15.6, "Ага"),
            line(ME, 18.0, 18.8, "Да, да"),
            line(OTHERS, 20.5, 30.0, "И мы не понимаем, чего ждать дальше"),
            line(ME, 31.0, 41.0, "Давайте так: каталог сегодня, корзина в понедельник"),
            line(OTHERS, 38.0, 44.0, "Хорошо, пусть будет понедельник"),
        ];
        let numbers = count(&call).unwrap();
        assert_eq!(numbers.length, 44.0);
        assert_eq!(numbers.me.interruptions, [8.5]);
        assert_eq!(numbers.others.interruptions, [38.0], "three seconds before the end of my phrase");
        assert_eq!(numbers.others.monologue, Some(Monologue { at: 12.5, seconds: 17.5 }), "\"ага\" does not end it");
        assert_eq!(numbers.me.monologue, Some(Monologue { at: 31.0, seconds: 10.0 }));
        assert!((numbers.me.talked - 14.9).abs() < 1e-9 && (numbers.others.talked - 33.0).abs() < 1e-9);
        assert_eq!((numbers.me.words, numbers.others.words), (4 + 1 + 2 + 7, 8 + 7 + 7 + 4));
        assert!((f64::from(numbers.my_share) - 14.9 / 47.9).abs() < 1e-6);
        assert_eq!((numbers.me.pace(), numbers.others.pace()), (None, None), "nobody has talked for a minute");
        assert_eq!(numbers.answer_after, None, "one answer is no habit");
        // A silence ends what somebody was saying, also when nobody else says anything.
        let quiet = [line(ME, 0.0, 9.0, "Я подумаю"), line(OTHERS, 10.0, 16.0, "Так"), line(OTHERS, 24.0, 28.0, "Вот")];
        assert_eq!(count(&quiet).unwrap().others.monologue, Some(Monologue { at: 10.0, seconds: 6.0 }));
        // The order of the lines in the file does not matter.
        let mut shuffled = call.to_vec();
        shuffled.reverse();
        assert_eq!(count(&shuffled), Some(numbers));
    }

    #[test]
    fn talking_at_the_same_time_is_not_always_an_interruption() {
        let theirs = line(OTHERS, 0.0, 10.0, "Мы посмотрели смету и хотим обсудить сроки");
        let mine = |start: f64, end: f64| line(ME, start, end, "А можно я сразу отвечу");
        let cut = |lines: &[Segment]| count(lines).unwrap().me.interruptions.len();
        assert_eq!(cut(&[theirs.clone(), mine(8.0, 12.0)]), 1);
        assert_eq!(cut(&[theirs.clone(), mine(9.5, 12.0)]), 0, "as close as this the times are not good enough");
        assert_eq!(cut(&[theirs.clone(), mine(4.0, 6.0)]), 0, "they talk on for six seconds: nobody was stopped");
        let short = line(OTHERS, 0.0, 2.5, "Мы посмотрели смету");
        assert_eq!(cut(&[short.clone(), mine(0.6, 4.0)]), 0, "both have begun at once");
        assert_eq!(cut(&[short, mine(1.2, 4.0)]), 1);
        assert_eq!(cut(&[theirs.clone(), mine(10.5, 12.0)]), 0, "an answer");
        // They go on in the middle of what I say, so I have not stopped them.
        let on = line(OTHERS, 10.3, 14.0, "и ещё у нас вопрос");
        assert_eq!(cut(&[theirs.clone(), mine(8.0, 12.0), on]), 0);
        // One interruption in two lines of the transcript.
        assert_eq!(cut(&[theirs, mine(8.0, 9.0), line(ME, 9.0, 12.0, "и покажу вам расчёт")]), 1);
    }

    #[test]
    fn the_pace_and_the_pause_before_an_answer_are_said_once_there_is_enough_to_go_by() {
        // Five answers, after 0.5, 3, 1, 8 and 2 seconds. Two more come before they have finished, and one after a
        // silence that is no pause before an answer any more.
        let mut call = Vec::new();
        let mut time = 0.0;
        for pause in [0.5, 3.0, 1.0, 8.0, 2.0, -0.4, -0.6, 12.0] {
            call.push(line(OTHERS, time, time + 5.0, "И какой у вас срок"));
            call.push(line(ME, time + 5.0 + pause, time + 17.0 + pause, &"слово ".repeat(30)));
            time += 40.0;
        }
        let numbers = count(&call).unwrap();
        assert_eq!(numbers.answer_after, Some(2.0), "the middle one");
        // 8 answers of 12 seconds with 30 words.
        assert_eq!(numbers.me.pace().map(f64::round), Some(150.0));
        assert_eq!(numbers.others.pace(), None, "40 seconds of talking");
        assert_eq!(count(&call[..8]).unwrap().answer_after, None, "four are too few");
    }

    #[test]
    fn one_side_alone_has_no_conversation() {
        assert_eq!(count(&[]), None);
        assert_eq!(count(&[line(ME, 0.0, 5.0, "Заметка на память")]), None);
        assert_eq!(count(&[line(OTHERS, 0.0, 5.0, "Добрый день"), line(OTHERS, 6.0, 9.0, "Начнём")]), None);
        let file = Segment { speaker: None, ..line(ME, 0.0, 5.0, "Лекция о сетках") };
        assert_eq!(count(std::slice::from_ref(&file)), None);
        // The words of a file can still be found, and nobody is named as their speaker.
        let moment = taken(&[said("00:00", "others", "objection", 1, "лекция о сетках")], &[file]).pop().unwrap();
        assert_eq!(moment.who, None);
    }

    fn moment(kind: Kind, weight: u8) -> Moment {
        Moment {
            at: 0.0, who: Some(OTHERS), kind, weight, quote: "мы уйдём к другим".into(), why: "ультиматум".into()
        }
    }

    fn cut_short(times: usize) -> Numbers {
        let side = Side { interruptions: vec![0.0; times], ..Side::default() };
        Numbers { length: 0.0, my_share: 0.5, me: side, others: Side::default(), answer_after: None }
    }

    fn parts(score: &Score) -> Vec<(Of, usize, i32)> {
        score.parts.iter().map(|part| (part.of, part.count, part.points)).collect()
    }

    #[test]
    fn the_score_is_the_sum_of_parts_that_can_be_shown() {
        use Kind::{Agreement, Objection, Relief, Tension};
        const SHORT: f64 = 20.0 * 60.0;
        let calm = Score::of(&[moment(Agreement, 3), moment(Objection, 1)], None, SHORT);
        assert_eq!((calm.total, calm.level(), parts(&calm)), (3, Level::Calm, vec![(Of::Objections, 1, 3)]));
        let empty = Score::of(&[], None, SHORT);
        assert_eq!((empty.total, empty.parts.len()), (0, 0));

        // One strong moment: no longer calm. Two: tense.
        assert_eq!(Score::of(&[moment(Tension, 3)], None, SHORT).level(), Level::Working);
        assert_eq!(Score::of(&[moment(Tension, 3), moment(Tension, 3)], None, SHORT).level(), Level::Tense);

        let moments = [moment(Tension, 2), moment(Tension, 1), moment(Objection, 1), moment(Relief, 2)];
        let numbers = cut_short(8);
        let score = Score::of(&moments, Some(&numbers), SHORT);
        // 27 for the tension, 3 for the objection, 6 for the four interruptions beyond the usual four, 8 taken off.
        let all = [(Of::Tension, 2, 27), (Of::Objections, 1, 3), (Of::Interruptions, 8, 6), (Of::Relief, 1, -8)];
        assert_eq!((score.total, parts(&score)), (28, all.to_vec()));

        // Twice as long as half an hour: everything weighs half.
        let long = Score::of(&moments, None, 60.0 * 60.0);
        let half = [(Of::Tension, 2, 14), (Of::Objections, 1, 2), (Of::Relief, 1, -4)];
        assert_eq!((long.total, parts(&long)), (12, half.to_vec()));

        // Interruptions alone never make a call tense, and the usual ones count for nothing.
        assert_eq!(Score::of(&[], Some(&cut_short(400)), SHORT).total, 20);
        assert_eq!(Score::of(&[], Some(&cut_short(4)), SHORT).total, 0);
        // Five strong moments and an objection are 138 points. A hundred is the most there is.
        let mut worst = vec![moment(Tension, 3); 5];
        worst.push(moment(Objection, 1));
        let worst = Score::of(&worst, None, SHORT);
        assert_eq!((worst.total, parts(&worst)), (100, vec![(Of::Tension, 5, 97), (Of::Objections, 1, 3)]));
        // What takes the heat out takes no more out than there is.
        let relieved = Score::of(&[moment(Objection, 1), moment(Relief, 3)], None, SHORT);
        assert_eq!((relieved.total, relieved.level()), (0, Level::Calm));
        assert_eq!(parts(&relieved), [(Of::Objections, 1, 3), (Of::Relief, 1, -3)]);
    }

    /// Whatever comes together, the parts on the screen add up to the number above them, and that has its limits.
    #[test]
    fn the_parts_always_add_up_and_the_score_stays_between_nothing_and_a_hundred() {
        for tension in 0..6 {
            for objection in 0..5 {
                for relief in 0..5 {
                    for cuts in [0, 7, 30] {
                        for minutes in [1.0, 17.0, 30.0, 47.0, 180.0] {
                            let mut moments = vec![moment(Kind::Tension, 3); tension];
                            moments.extend(vec![moment(Kind::Objection, 2); objection]);
                            moments.extend(vec![moment(Kind::Relief, 3); relief]);
                            let score = Score::of(&moments, Some(&cut_short(cuts)), minutes * 60.0);
                            let sum: i32 = score.parts.iter().map(|part| part.points).sum();
                            assert_eq!(score.total, sum, "{score:?}");
                            assert!((0..=100).contains(&score.total), "{score:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_analysis_is_kept_under_names_that_stay_and_a_moment_of_a_later_version_does_not_cost_the_others() {
        let analysis = Analysis {
            moments: vec![moment(Kind::Tension, 2)],
            model: "Claude Opus".into(),
            created_at: "2026-12-22".into(),
            unfound: 0,
        };
        let written = serde_json::to_value(&analysis).unwrap();
        let moment = serde_json::json!({
            "at": 0.0, "who": "others", "kind": "tension", "weight": 2, "quote": "мы уйдём к другим", "why": "ультиматум"
        });
        let expected = serde_json::json!({"moments": [moment], "model": "Claude Opus", "createdAt": "2026-12-22"});
        assert_eq!(written, expected);
        assert_eq!(serde_json::from_value::<Analysis>(written.clone()).unwrap(), analysis);

        let mut later = written;
        let unknown = serde_json::json!({"at": 1.0, "kind": "surprise", "weight": 1, "quote": "ого", "why": ""});
        later["moments"].as_array_mut().unwrap().push(unknown);
        assert_eq!(serde_json::from_value::<Analysis>(later).unwrap(), analysis);
        // What was thrown away is written down only where something was.
        let checked = Analysis { unfound: 2, ..analysis };
        let written = serde_json::to_value(&checked).unwrap();
        assert_eq!(written["unfound"], 2);
        assert_eq!(serde_json::from_value::<Analysis>(written).unwrap(), checked);
    }
}
