//! Finds passages by their words, with the classic BM25 formula. Words are compared by their stems, so "сроки" finds
//! "сроков". It needs no model, no network and less than a millisecond.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use rust_stemmers::{Algorithm, Stemmer};

use super::Document;

pub(super) struct Passage {
    /// Which document, and where in its text.
    pub document: usize,
    pub place: Range<usize>,
    length: f32,
}

pub(super) struct Index {
    passages: Vec<Passage>,
    /// For every stem: the passages that have it, and how often.
    words: HashMap<String, Vec<(usize, f32)>>,
    average: f32,
}

impl Index {
    pub fn new(documents: &[Document]) -> Self {
        let mut index = Self { passages: Vec::new(), words: HashMap::new(), average: 1.0 };
        for (number, document) in documents.iter().enumerate() {
            // The name of a file often says best what it is about.
            let name = stems(&document.name());
            for place in passages(&document.text) {
                let mut counts: HashMap<String, f32> = HashMap::new();
                for stem in stems(&document.text[place.clone()]).into_iter().chain(name.iter().cloned()) {
                    *counts.entry(stem).or_default() += 1.0;
                }
                let length = counts.values().sum();
                for (stem, count) in counts {
                    index.words.entry(stem).or_default().push((index.passages.len(), count));
                }
                index.passages.push(Passage { document: number, place, length });
            }
        }
        index.average =
            index.passages.iter().map(|passage| passage.length).sum::<f32>() / index.passages.len().max(1) as f32;
        index
    }

    /// The best passages for a text, at most `most` of them.
    pub fn find(&self, text: &str, most: usize) -> Vec<&Passage> {
        const SATURATION: f32 = 1.2;
        const LENGTH: f32 = 0.75;
        let total = self.passages.len() as f32;
        let mut scores: HashMap<usize, f32> = HashMap::new();
        for stem in stems(text).into_iter().collect::<HashSet<_>>() {
            let Some(found) = self.words.get(&stem) else { continue };
            let rarity = (1.0 + (total - found.len() as f32 + 0.5) / (found.len() as f32 + 0.5)).ln();
            for (passage, count) in found {
                let length = 1.0 - LENGTH + LENGTH * self.passages[*passage].length / self.average;
                *scores.entry(*passage).or_default() +=
                    rarity * count * (SATURATION + 1.0) / (count + SATURATION * length);
            }
        }
        let mut best: Vec<(usize, f32)> = scores.into_iter().collect();
        best.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        best.into_iter().take(most).map(|(passage, _)| &self.passages[passage]).collect()
    }
}

/// Cuts a text into passages of about a thousand letters, between paragraphs where that is possible.
pub(super) fn passages(text: &str) -> Vec<Range<usize>> {
    const SIZE: usize = 1600;
    let mut places = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let limit = text.floor_char_boundary(start + SIZE);
        let end = if limit == text.len() {
            limit
        } else {
            let part = &text[start..limit];
            let cut = part
                .rfind("\n\n")
                .filter(|cut| *cut > SIZE / 3)
                .or_else(|| part.rfind('\n'))
                .or_else(|| part.rfind(' '));
            cut.filter(|cut| *cut > 0).map_or(limit, |cut| start + cut)
        };
        places.push(start..end);
        start = text.ceil_char_boundary(end.max(start + 1));
    }
    places.retain(|place| !text[place.clone()].trim().is_empty());
    places
}

fn stems(text: &str) -> Vec<String> {
    stemmed(text).into_iter().map(|(_, stem)| stem).collect()
}

/// The words of a text that say what it is about, in small letters, each with its stem. Also for whoever looks
/// for those words elsewhere, as the chat about a project does in the text of its recordings.
pub(crate) fn stemmed(text: &str) -> Vec<(String, String)> {
    words(text)
        .map(|word| word.to_lowercase().replace('ё', "е"))
        .filter(|word| !COMMON.contains(&word.as_str()))
        .map(|word| {
            let stem = stem(&word);
            (word, stem)
        })
        .collect()
}

/// The stem of one word that is written in small letters, with "е" for "ё".
pub(crate) fn stem(word: &str) -> String {
    let language = if word.is_ascii() { Algorithm::English } else { Algorithm::Russian };
    Stemmer::create(language).stem(word).into_owned()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter: char| !letter.is_alphanumeric()).filter(|word| word.chars().nth(1).is_some())
}

/// Words that say nothing about what a passage is about.
#[rustfmt::skip]
const COMMON: [&str; 67] = [
    "что", "это", "как", "так", "вот", "или", "для", "при", "под", "над", "без", "его", "она", "они", "оно", "мне",
    "нас", "вас", "вам", "нам", "ну", "да", "нет", "не", "ни", "но", "на", "по", "за", "из", "от", "до", "же", "бы",
    "ли", "то", "мы", "вы", "ты", "он", "был", "была", "было", "были", "есть", "если", "чтобы", "когда", "где", "там",
    "the", "and", "for", "that", "this", "with", "you", "are", "was", "is", "it", "to", "of", "in", "on", "we", "be",
];

/// Names and terms: words that begin with a capital letter in the middle of a sentence, and foreign words.
pub(super) fn names(project: &str, about: &str, documents: &[Document]) -> String {
    /// Whisper reads about two hundred tokens.
    const ROOM: usize = 500;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut seen_small: HashSet<String> = HashSet::new();
    for text in std::iter::once(about).chain(documents.iter().map(|document| document.text.as_str())) {
        let is_russian = text.chars().take(4000).filter(|letter| ('а'..='я').contains(letter)).count() > 200;
        let mut before = '.';
        for word in words(text) {
            let first = word.chars().next().unwrap_or(' ');
            let is_name = first.is_uppercase() && !matches!(before, '.' | '!' | '?' | '\n' | ':' | '•' | '-' | '|');
            if word.chars().count() > 2 && !first.is_numeric() && (is_name || (is_russian && word.is_ascii())) {
                *counts.entry(word).or_default() += 1;
            } else if !first.is_uppercase() {
                seen_small.insert(word.to_owned());
            }
            // The last sign before the next word.
            let end = word.as_ptr() as usize - text.as_ptr() as usize + word.len();
            before = text[end..]
                .chars()
                .take_while(|letter| !letter.is_alphanumeric())
                .fold(' ', |sign, letter| if letter == ' ' { sign } else { letter });
        }
    }
    // A word that is also written with a small letter is no name.
    let mut names: Vec<(&str, usize)> =
        counts.into_iter().filter(|(word, count)| *count > 1 && !seen_small.contains(&word.to_lowercase())).collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut list = project.to_owned();
    for (name, _) in names {
        if list.len() + name.len() + 2 > ROOM {
            break;
        }
        list += ", ";
        list += name;
    }
    list + "."
}
