//! A conversation with a language model about a project, a folder or all recordings, without a call: what is kept
//! of it on disk, and the places of the recordings that go to the model with a question.
//!
//! A summary does not hold what exactly somebody said. So with every question the text of the recordings is searched
//! for the places that fit it, and those go along. Nothing is prepared for that: a library of some years is read
//! through in a moment, and a search that needs no index is never out of date.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::documents::{stem, stemmed};
use crate::model::{Entry, Segment};
use crate::text::{self, SpeakerNames};

/// A recording from which a model was shown something with a question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The recording, by its id.
    pub entry: String,
    /// What it was called when the question was asked. It may be renamed, or gone, by the time somebody reads this.
    pub name: String,
    /// When it was made, ISO 8601.
    pub created_at: String,
    /// The moment of the place that fits the question best, in seconds.
    pub at: f64,
}

/// One question and its answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub question: String,
    /// Markdown.
    pub answer: String,
    /// Who wrote the answer, for people: "Claude Opus".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// ISO 8601.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asked_at: String,
    /// The recordings whose places the model was given with the question, the one that fits best first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// Fields written by another version of Echo. Kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The questions and answers of one conversation, the oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    #[serde(default)]
    pub turns: Vec<Turn>,
    /// Fields written by another version of Echo. Kept as they are.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Conversation {
    /// The conversation as a model is told it when it is taken up again, after a restart for one: the questions
    /// and answers that fit into `room` bytes. The newest matter most, so the oldest are the ones that are left out.
    pub fn told(&self, room: usize) -> String {
        const HEAD: &str = "\n# What was said in this conversation before\n";
        let said = |turn: &Turn| format!("\nI asked: {}\nYou answered: {}\n", turn.question.trim(), turn.answer.trim());
        let mut length = HEAD.len();
        let has_room = |turn: &&Turn| {
            length += said(turn).len();
            length <= room
        };
        let kept = self.turns.iter().rev().take_while(has_room).count();
        if kept == 0 {
            return String::new();
        }
        let turns = &self.turns[self.turns.len() - kept..];
        HEAD.to_owned() + &turns.iter().map(said).collect::<String>()
    }
}

/// A stretch of a recording that has to do with a question.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// Which of the recordings that were searched, by its number among them.
    pub recording: usize,
    /// The moment of the line in the stretch that has most of the words of the question, in seconds. Where only
    /// the name of the recording fits, it is the moment at which the stretch begins.
    pub at: f64,
    /// Its lines as a model reads them: "[12:34] Others: …".
    pub text: String,
}

/// What the models call the two sides of a call. They are told so in `echo_ai::prompts`.
const NAMES: Option<SpeakerNames> = Some(SpeakerNames { me: "Me", others: "Others" });
/// About how long a stretch is, in bytes of what was said: a few lines, enough to see what they are about.
const STRETCH: usize = 700;
/// No more stretches than this go with one question, however much room there is.
const MOST: usize = 8;
/// Nor stretches from more recordings than this. A screen names each of them under the answer.
pub const RECORDINGS: usize = 5;

/// A word of a question, as it is looked for in the text of the recordings.
struct Wanted {
    /// The letters that the word and its stem share. Every word with that stem begins with them.
    beginning: String,
    stem: String,
    /// The words that begin like that and were met already: whether they have the stem.
    met: HashMap<String, bool>,
}

impl Wanted {
    /// The words of a question that say what it is about, each once.
    fn of(question: &str) -> Vec<Self> {
        let mut wanted: Vec<Self> = Vec::new();
        for (word, stem) in stemmed(question) {
            // A stem of one letter is the stem of too many words: "ии" would find every "и". Such a word is
            // looked for as it is.
            let stem = if stem.chars().nth(1).is_none() { word.clone() } else { stem };
            let shared = word.chars().zip(stem.chars()).take_while(|(one, other)| one == other).count();
            let beginning: String = word.chars().take(shared).collect();
            if !beginning.is_empty() && wanted.iter().all(|known| known.stem != stem) {
                wanted.push(Self { beginning, stem, met: HashMap::new() });
            }
        }
        wanted
    }

    /// How often a text in small letters has a word with the stem of this one. A word that only begins the same
    /// way is another word: "сервис" is not found by "серых".
    fn count(&mut self, text: &str) -> f32 {
        let mut count = 0.0;
        for (at, _) in text.match_indices(self.beginning.as_str()) {
            if text[..at].chars().next_back().is_some_and(char::is_alphanumeric) {
                continue;
            }
            let end = text[at..].find(|letter: char| !letter.is_alphanumeric()).map_or(text.len(), |end| at + end);
            let word = &text[at..end];
            let has_stem = match self.met.get(word) {
                Some(known) => *known,
                None => {
                    let has_stem = word == self.stem || stem(word) == self.stem;
                    self.met.insert(word.to_owned(), has_stem);
                    has_stem
                }
            };
            count += f32::from(has_stem);
        }
        count
    }
}

/// How often a text in small letters has each of the words that are looked for.
fn counts(text: &str, wanted: &mut [Wanted]) -> Vec<f32> {
    wanted.iter_mut().map(|wanted| wanted.count(text)).collect()
}

/// The stretches of these recordings that have most to do with a question, the best first, in at most `room` bytes.
///
/// Words are compared by their stems, so "сроки" finds "сроков", and a word of the question counts for more the
/// fewer stretches have it: the classic BM25 formula, as for the documents of a project. The name of a recording
/// counts for its stretches that have one of the words themselves, and for its first one. What has too little in
/// common with the question is not returned at all: a word that is said in every recording finds nothing.
pub fn places(recordings: &[&Entry], question: &str, room: usize) -> Vec<Place> {
    const SATURATION: f32 = 1.2;
    const LENGTH: f32 = 0.75;
    /// A stretch is handed over if it fits at least this well, measured by the one that fits best, and by a
    /// stretch that has a single word of the question which no other stretch has.
    const LEAST: (f32, f32) = (0.15, 0.25);
    let mut wanted = Wanted::of(question);
    if wanted.is_empty() {
        return Vec::new();
    }
    // Every stretch that has one of the words: where it is, how long, and how often it has each word.
    let mut found: Vec<(usize, &[Segment], f32, Vec<f32>)> = Vec::new();
    let mut having = vec![0.0_f32; wanted.len()];
    let (mut all, mut letters) = (0.0_f32, 0.0_f32);
    for (number, recording) in recordings.iter().enumerate() {
        let in_name = counts(&small(recording.base_name()), &mut wanted);
        for (index, stretch) in stretches(&recording.segments).enumerate() {
            let said = small(&stretch.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join(" "));
            let mut times = counts(&said, &mut wanted);
            if index == 0 || times.iter().any(|times| *times > 0.0) {
                times.iter_mut().zip(&in_name).for_each(|(times, in_name)| *times += in_name);
            }
            all += 1.0;
            letters += said.len() as f32;
            if times.iter().any(|times| *times > 0.0) {
                having.iter_mut().zip(&times).for_each(|(having, times)| *having += f32::from(*times > 0.0));
                found.push((number, stretch, said.len() as f32, times));
            }
        }
    }
    let average = (letters / all.max(1.0)).max(1.0);
    let rarity = |having: f32| (1.0 + (all - having + 0.5) / (having + 0.5)).ln();
    let score = |length: f32, times: &[f32]| -> f32 {
        let length = 1.0 - LENGTH + LENGTH * length / average;
        let word = |(times, having): (&f32, &f32)| {
            rarity(*having) * times * (SATURATION + 1.0) / (times + SATURATION * length)
        };
        times.iter().zip(&having).map(word).sum()
    };
    let mut best: Vec<(f32, usize, &[Segment])> =
        found.iter().map(|(number, stretch, length, times)| (score(*length, times), *number, *stretch)).collect();
    // Between two that fit as well, the one from the recording that comes first, and in it the earlier one.
    // Stretches of one recording never share a line, so their first lines tell them apart.
    best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2[0].start_time.total_cmp(&b.2[0].start_time)));
    let least = best.first().map_or(0.0, |(score, ..)| (score * LEAST.0).max(rarity(1.0) * LEAST.1));

    let mut places: Vec<Place> = Vec::new();
    let mut left = room;
    let mut shown: Vec<usize> = Vec::new();
    for (score, number, stretch) in best {
        if places.len() == MOST || score < least {
            break;
        }
        if !shown.contains(&number) && shown.len() == RECORDINGS {
            continue;
        }
        let text = text::timestamped(stretch, NAMES);
        // A stretch that does not fit leaves its room to a shorter one.
        let Some(rest) = left.checked_sub(text.len()) else { continue };
        left = rest;
        if !shown.contains(&number) {
            shown.push(number);
        }
        // The line that somebody who opens the recording wants to see: the one with most of the words.
        let mut words = |line: &Segment| counts(&small(&line.text), &mut wanted).iter().sum::<f32>();
        let hits: Vec<f32> = stretch.iter().map(&mut words).collect();
        let most = hits.iter().copied().fold(0.0, f32::max);
        let best = hits.iter().position(|hits| most > 0.0 && *hits == most).unwrap_or(0);
        places.push(Place { recording: number, at: stretch[best].start_time, text });
    }
    places
}

/// The lines of a recording in stretches of about [`STRETCH`] bytes. No line is cut, and none is left out.
fn stretches(lines: &[Segment]) -> impl Iterator<Item = &[Segment]> {
    let mut rest = lines;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut length = 0;
        let has_room = |line: &&Segment| {
            let before = length;
            length += line.text.len();
            before < STRETCH
        };
        let (stretch, after) = rest.split_at(rest.iter().take_while(has_room).count());
        rest = after;
        Some(stretch)
    })
}

/// A text in small letters, with "ё" as "е": the way the stems of a question are written.
fn small(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|letter| if letter == 'ё' { 'е' } else { letter }).collect()
}

/// Places as a model reads them, under the name and the day of each recording. `recordings` are the ones that
/// were searched.
pub fn told(places: &[Place], recordings: &[&Entry]) -> String {
    if places.is_empty() {
        return String::new();
    }
    // The recordings in the order of their best place, and under each its places as they follow in time.
    let mut by_recording: Vec<(usize, Vec<&Place>)> = Vec::new();
    for place in places {
        match by_recording.iter_mut().find(|(recording, _)| *recording == place.recording) {
            Some((_, found)) => found.push(place),
            None => by_recording.push((place.recording, vec![place])),
        }
    }
    let mut told =
        "(Places from the recordings that may have to do with this. They are parts, not whole recordings:\n".to_owned();
    for (recording, mut found) in by_recording {
        found.sort_by(|one, other| one.at.total_cmp(&other.at));
        let entry = recordings.get(recording);
        let name = entry.map_or("", |entry| entry.base_name());
        let day = entry.and_then(|entry| entry.created_at.get(..10)).unwrap_or_default();
        told += &format!("\n## Recording: {name}, {day}\n");
        for place in found {
            told += &place.text;
            told += "\n…\n";
        }
    }
    told + ")\n"
}

/// The recordings from which a model was shown places, the one with the best place first, each with the moment of
/// its best place.
pub fn sources(places: &[Place], recordings: &[&Entry]) -> Vec<Source> {
    let mut first: BTreeMap<usize, usize> = BTreeMap::new();
    for (rank, place) in places.iter().enumerate() {
        first.entry(place.recording).or_insert(rank);
    }
    let mut ranked: Vec<(usize, usize)> = first.into_iter().map(|(recording, rank)| (rank, recording)).collect();
    ranked.sort();
    let source = |(rank, recording): (usize, usize)| {
        let entry = recordings.get(recording)?;
        let (id, name) = (entry.id.clone(), entry.base_name().to_owned());
        Some(Source { entry: id, name, created_at: entry.created_at.clone(), at: places[rank].at })
    };
    ranked.into_iter().filter_map(source).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Speaker;

    fn line(start: f64, speaker: Option<Speaker>, text: &str) -> Segment {
        Segment { id: format!("{start}"), start_time: start, end_time: start + 4.0, text: text.into(), speaker }
    }

    fn recording(id: &str, name: &str, lines: Vec<Segment>) -> Entry {
        let json = serde_json::json!({ "id": id, "fileName": name, "createdAt": "2026-12-21T09:00:00.000Z" });
        Entry { segments: lines, ..serde_json::from_value(json).unwrap() }
    }

    /// Three recordings: a call about the price and the dates of a prototype, a lecture, and a talk about a holiday.
    fn library() -> Vec<Entry> {
        let (me, others) = (Some(Speaker::Me), Some(Speaker::Others));
        let filler = |from: f64, count: usize| {
            (0..count).map(move |index| {
                let text = "Давайте посмотрим на следующий экран и пройдёмся по нему ещё раз подробно.";
                line(from + index as f64 * 5.0, others, text)
            })
        };
        let mut call = vec![
            line(0.0, others, "Добрый день, начнём с карточки товара."),
            line(5.0, me, "Да, я подготовил два варианта."),
        ];
        call.extend(filler(10.0, 30));
        call.push(line(754.0, others, "Теперь о сроках: прототип нужен к пятнице, а макеты в среду."));
        call.push(line(760.0, me, "Прототип к пятнице успеем, двенадцать рабочих дней у нас есть."));
        call.extend(filler(770.0, 30));
        call.push(line(1300.0, others, "И про оплату: счёт выставим после макетов."));
        let lecture = vec![
            line(0.0, None, "Сегодня говорим о сетках и о ритме в вёрстке."),
            line(6.0, None, "Сетка задаёт ритм, а ритм держит страницу."),
        ];
        let holiday = vec![line(0.0, others, "В отпуск поедем в горы, ближе к июлю.")];
        vec![
            recording("call", "Созвон с Мариной.m4a", call),
            recording("lecture", "Лекция о сетках.mp4", lecture),
            recording("holiday", "Планы на лето.m4a", holiday),
        ]
    }

    /// The recordings in which something was found, each as often as it has a place, the best first.
    fn found<'a>(recordings: &'a [Entry], question: &str, room: usize) -> Vec<&'a str> {
        let all: Vec<&Entry> = recordings.iter().collect();
        places(&all, question, room).iter().map(|place| recordings[place.recording].id.as_str()).collect()
    }

    /// The place that fits a question best: its recording, and what the model reads of it.
    fn best(recordings: &[Entry], question: &str) -> (String, Place) {
        let all: Vec<&Entry> = recordings.iter().collect();
        let place = places(&all, question, 10_000).swap_remove(0);
        (recordings[place.recording].id.clone(), place)
    }

    #[test]
    fn a_question_finds_the_stretch_of_the_recording_where_it_was_talked_about() {
        let recordings = library();
        // "сроки" is found by "сроках", and the stretch is the lines around it, each with its moment and its side.
        let (recording, place) = best(&recordings, "Какие сроки у прототипа?");
        assert_eq!(recording, "call");
        assert!(place.text.contains("[12:34] Others: Теперь о сроках: прототип нужен к пятнице"), "{}", place.text);
        assert_eq!(place.at, 754.0, "whoever opens the recording there sees the line with most of the words");
        // What I answered then is handed over as well, in the same stretch or in the next one.
        let all: Vec<&Entry> = recordings.iter().collect();
        let given = places(&all, "Какие сроки у прототипа?", 10_000);
        assert!(given.iter().any(|place| place.text.contains("[12:40] Me: Прототип к пятнице успеем")));
        // Another question, another recording, and a file without sides has lines without names.
        let (recording, place) = best(&recordings, "Что говорили про сетки?");
        assert_eq!(recording, "lecture");
        assert!(place.text.starts_with("[00:00] Сегодня говорим о сетках"), "{}", place.text);
        // "ё" and "е" are one letter, and so are big and small ones.
        assert_eq!(found(&recordings, "ВЕРСТКА", 10_000), ["lecture"]);
    }

    #[test]
    fn what_has_nothing_to_do_with_the_question_is_not_handed_over() {
        let recordings = library();
        assert!(found(&recordings, "Кто выиграл чемпионат по шахматам?", 10_000).is_empty());
        // Words that every sentence has say nothing about what is asked.
        assert!(found(&recordings, "А что это и как?", 10_000).is_empty());
        assert!(found(&recordings, "", 10_000).is_empty() && found(&recordings, "?!", 10_000).is_empty());
        assert!(found(&[], "сроки", 10_000).is_empty());
        // A recording without text has nothing to find, whatever it is called.
        let silent = [recording("silent", "Сроки.m4a", Vec::new())];
        assert!(found(&silent, "сроки", 10_000).is_empty());
    }

    #[test]
    fn a_rare_word_counts_for_more_than_one_that_is_said_everywhere() {
        let recordings = library();
        // "экран" is in sixty lines of the call, "оплату" in one.
        let (recording, place) = best(&recordings, "Что с оплатой на следующем экране?");
        assert_eq!(recording, "call");
        assert!(place.text.contains("[21:40] Others: И про оплату"), "{}", place.text);
    }

    #[test]
    fn the_name_of_a_recording_counts_for_its_stretches() {
        let recordings = library();
        assert_eq!(found(&recordings, "Что решили в планах на лето?", 10_000), ["holiday"]);
    }

    #[test]
    fn a_word_is_found_in_all_its_forms_and_in_no_word_that_only_begins_like_it() {
        let found = |question: &str, text: &str| counts(&small(text), &mut Wanted::of(question));
        // Its forms have its stem. A word that begins with the same letters and means something else has not.
        assert_eq!(found("сроки", "О сроках: срок вышел, сроков нет. Срочно! Бессрочно."), [3.0]);
        assert_eq!(found("серых", "Серые подписи, серыми буквами. Сервис серьёзный."), [2.0]);
        // Words that every sentence has are not looked for at all, and no word is looked for twice.
        assert_eq!(found("Что там про сроки и ещё раз о сроках?", "сроки").len(), 4, "про, сроки, ещё and раз");
        assert!(Wanted::of("А что это и как?").is_empty() && Wanted::of("").is_empty());
        // English changes the end of a word where Russian only cuts it off: "happy" and "happiness" share the
        // stem "happi", which neither of them begins with.
        assert_eq!(found("happy", "A happy day and much happiness. Happen it may."), [2.0]);
        assert_eq!(found("ёлка", "Елки, ёлку и ЁЛКОЙ"), [3.0], "big and small letters, and both ways to write ё");
        // "ии" is a word of its own, and not the beginning of every word that begins with it.
        assert_eq!(found("ии", "ИИ поможет в июле, а иии нет, и всё"), [1.0]);
    }

    #[test]
    fn a_word_that_is_said_everywhere_finds_nothing_by_itself() {
        // Forty recordings in which the same is said, and one in which something else is said as well.
        let said = |number: usize| {
            let lines = (0..30).map(|index| line(index as f64 * 6.0, None, "Говорим о планах на неделю и о делах."));
            let mut lines: Vec<Segment> = lines.collect();
            if number == 17 {
                lines[20].text = "Тут говорили про ежевику и только тут.".into();
            }
            recording(&number.to_string(), "Созвон.m4a", lines)
        };
        let many: Vec<Entry> = (0..40).map(said).collect();
        let all: Vec<&Entry> = many.iter().collect();
        // "говорили" is in every stretch of every recording. Only the stretch with the rare word is handed over.
        let found = places(&all, "Где говорили про ежевику?", 100_000);
        assert_eq!(found.len(), 1, "{:?}", found.iter().map(|place| place.recording).collect::<Vec<_>>());
        assert_eq!((found[0].recording, found[0].at), (17, 120.0));
        // A question with nothing but such words is answered without places.
        assert!(places(&all, "О чём говорили на неделе?", 100_000).is_empty());
    }

    #[test]
    fn places_take_no_more_room_than_they_are_given_and_come_from_few_recordings() {
        let recordings = library();
        let all: Vec<&Entry> = recordings.iter().collect();
        for room in [0, 200, 900, 2_000, 10_000] {
            let places = places(&all, "прототип сроки оплата экран сетки отпуск", room);
            let length: usize = places.iter().map(|place| place.text.len()).sum();
            assert!(length <= room, "{length} bytes in a room of {room}");
            assert!(places.len() <= MOST);
        }
        assert!(places(&all, "прототип", 0).is_empty());
        // Ten recordings of forty say the same. Places of five of them are enough for one answer.
        let said = |number: usize| match number {
            0..10 => vec![line(number as f64, None, "Обсуждаем прототип и его сроки.")],
            _ => vec![line(number as f64, None, "Говорим о планах на неделю и о делах.")],
        };
        let many: Vec<Entry> =
            (0..40).map(|number| recording(&number.to_string(), "Созвон.m4a", said(number))).collect();
        let all: Vec<&Entry> = many.iter().collect();
        let places = places(&all, "прототип", 100_000);
        let from: Vec<usize> = places.iter().map(|place| place.recording).collect();
        assert_eq!(from, [0, 1, 2, 3, 4], "the first five, in the order in which they came");
    }

    #[test]
    fn the_model_reads_places_under_the_name_and_the_day_of_their_recording() {
        let recordings = library();
        let all: Vec<&Entry> = recordings.iter().collect();
        let places = places(&all, "прототип оплата сетки", 10_000);
        let told = told(&places, &all);
        assert!(told.starts_with("(Places from the recordings") && told.ends_with(")\n"), "{told}");
        let call = told.find("## Recording: Созвон с Мариной, 2026-12-21").expect("the call is named");
        let lecture = told.find("## Recording: Лекция о сетках, 2026-12-21").expect("the lecture is named");
        // Each recording is named once, and under its name its places follow each other in time.
        let (dates, payment) = (told.find("[12:34] Others").unwrap(), told.find("[21:40] Others").unwrap());
        assert!(call < dates && dates < payment, "{told}");
        assert!(lecture < call || lecture > payment, "{told}");
        assert_eq!(told.matches("## Recording:").count(), 2);
        assert!(super::told(&[], &all).is_empty(), "nothing found, nothing said");

        // Where only the name of a recording fits, its place is where the stretch begins.
        let by_name = super::places(&all, "Что решили в планах на лето?", 10_000);
        assert_eq!((by_name.len(), by_name[0].at), (1, 0.0));

        // Under the answer stand the recordings, each with the moment of its best place.
        let sources = sources(&places, &all);
        let named: Vec<(&str, &str)> =
            sources.iter().map(|source| (source.entry.as_str(), source.name.as_str())).collect();
        assert_eq!(named.len(), 2);
        assert!(named.contains(&("call", "Созвон с Мариной")) && named.contains(&("lecture", "Лекция о сетках")));
        let call = sources.iter().find(|source| source.entry == "call").unwrap();
        let best = places.iter().find(|place| place.recording == 0).unwrap();
        assert_eq!((call.at, call.created_at.as_str()), (best.at, "2026-12-21T09:00:00.000Z"));
    }

    #[test]
    fn a_conversation_is_told_again_from_its_end_as_far_as_there_is_room() {
        let turn =
            |question: &str, answer: &str| Turn { question: question.into(), answer: answer.into(), ..Turn::default() };
        let conversation = Conversation {
            turns: vec![turn("Первый?", "Раз."), turn("Второй?", "Два."), turn("Третий?", "Три.")],
            ..Conversation::default()
        };
        let all = conversation.told(10_000);
        assert!(all.starts_with("\n# What was said in this conversation before\n"), "{all}");
        let order: Vec<usize> = ["Первый?", "Раз.", "Второй?", "Два.", "Третий?", "Три."]
            .iter()
            .map(|words| all.find(words).expect("everything is told"))
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "in the order in which it was said: {all}");
        assert!(all.contains("I asked: Второй?\nYou answered: Два.\n"));
        // With less room the oldest go first.
        let end = conversation.told(all.len() - 10);
        assert!(!end.contains("Первый?") && end.contains("Второй?") && end.contains("Третий?"), "{end}");
        assert!(conversation.told(40).is_empty(), "no room for a single one, so nothing is announced");
        assert!(Conversation::default().told(10_000).is_empty());
        // The room is counted from the end: a long answer there leaves none for the short ones before it.
        let long = "Очень длинный ответ. ".repeat(40);
        let uneven = Conversation {
            turns: vec![turn("Первый?", "Раз."), turn("Второй?", "Два."), turn("Третий?", &long)],
            ..Conversation::default()
        };
        // Room for the heading and for the last question with its answer, and not for another 46 bytes.
        let room = long.len() + 100;
        let end = uneven.told(room);
        assert!(end.contains("Третий?") && !end.contains("Второй?") && !end.contains("Первый?"), "{end}");
        assert!(end.len() <= room, "{} bytes in a room of {room}", end.len());
    }

    #[test]
    fn a_conversation_is_read_back_as_it_was_written_with_what_another_version_added() {
        let written = r#"{"turns":[{"question":"Что решили?","answer":"Берём первый вариант.","model":"Claude Opus",
            "askedAt":"2026-12-22T10:00:00.000Z","sources":[{"entry":"a","name":"Созвон","createdAt":"2026-12-21T09:00:00.000Z","at":754.0}],
            "rating":5},{"question":"А сроки?","answer":"К пятнице."}],"pinned":true}"#;
        let conversation: Conversation = serde_json::from_str(written).unwrap();
        assert_eq!(conversation.turns.len(), 2);
        assert_eq!(conversation.turns[0].model.as_deref(), Some("Claude Opus"));
        assert_eq!(conversation.turns[0].sources[0].at, 754.0);
        assert_eq!((conversation.turns[1].model.as_deref(), conversation.turns[1].asked_at.as_str()), (None, ""));
        let again = serde_json::to_value(&conversation).unwrap();
        assert_eq!(again, serde_json::from_str::<Value>(written).unwrap(), "nothing is lost, and nothing is added");
    }
}
