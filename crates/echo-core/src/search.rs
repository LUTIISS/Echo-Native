//! Looking for words in a text the way people expect it: big and small letters are the same, a letter that is stored
//! in two pieces is the same as a whole one, and "ё" is the same as "е".

use std::ops::Range;

use unicode_normalization::char::{canonical_combining_class, decompose_canonical};
use unicode_normalization::{IsNormalized, UnicodeNormalization as _, is_nfc_quick};

/// What somebody is looking for, made ready once for the thousands of lines of a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query(Vec<char>);

impl Query {
    /// `None` if there is nothing to look for. Spaces alone are no search.
    pub fn new(typed: &str) -> Option<Self> {
        let letters: Vec<char> = letters(typed.trim()).into_iter().map(|(letter, _)| letter).collect();
        (!letters.is_empty()).then_some(Self(letters))
    }

    /// Every place where `text` says it, as bytes of `text`, from left to right and without overlaps. A place never
    /// begins or ends inside a letter, so each of them can be cut out or painted.
    pub fn find(&self, text: &str) -> Vec<Range<usize>> {
        let letters = letters(text);
        let mut places = Vec::new();
        let mut at = 0;
        while at + self.0.len() <= letters.len() {
            let end = at + self.0.len();
            let is_same = letters[at..end].iter().map(|(letter, _)| letter).eq(&self.0);
            // A letter with a sign that no single code stands for comes as two. The first of them alone is another
            // letter, just as "и" is not "й".
            let between_letters = (at == 0 || letters[at - 1].1 != letters[at].1)
                && (end == letters.len() || letters[end].1 != letters[end - 1].1);
            if is_same && between_letters {
                places.push(letters[at].1.start..letters[end - 1].1.end);
                at = end;
            } else {
                at += 1;
            }
        }
        places
    }
}

/// The letters of a text the way they are compared, each with the bytes of `text` that it stands for.
fn letters(text: &str) -> Vec<(char, Range<usize>)> {
    let mut letters: Vec<(char, Range<usize>)> = Vec::with_capacity(text.len());
    let mut start = 0;
    while let Some(first) = text[start..].chars().next() {
        // A letter and the signs that belong to it.
        let after = start + first.len_utf8();
        let next = text[after..].char_indices().find(|(_, sign)| begins_letter(*sign));
        let end = next.map_or(text.len(), |(at, _)| after + at);
        let mut add = |sign: char| {
            if sign.is_whitespace() {
                // However wide a gap is, and whatever it is made of, it is one space.
                match letters.last_mut() {
                    Some((' ', gap)) => gap.end = end,
                    _ => letters.push((' ', start..end)),
                }
                return;
            }
            // The only letter that becomes two signs when it is made small. Whoever types "istanbul" means it.
            let small = if sign == 'İ' { 'i'.to_lowercase() } else { sign.to_lowercase() };
            letters.extend(small.map(|sign| (if sign == 'ё' { 'е' } else { sign }, start..end)));
        };
        if end == after && is_whole(first) {
            add(first);
        } else {
            text[start..end].nfc().for_each(add);
        }
        start = end;
    }
    letters
}

/// Whether a sign is a letter in one piece, the way it is compared.
fn is_whole(sign: char) -> bool {
    sign.is_ascii() || is_nfc_quick(std::iter::once(sign)) == IsNormalized::Yes
}

/// Whether a sign stands for itself: it neither joins the letter before it, nor changes its place when the pieces of
/// a letter are put together.
fn begins_letter(sign: char) -> bool {
    if sign.is_ascii() {
        return true;
    }
    // What a sign is made of decides. The one for ångström is the letter "Å" under another code, and some signs of
    // Tibetan are two that both belong to the letter before them.
    let mut first = None;
    decompose_canonical(sign, |piece| {
        first.get_or_insert(piece);
    });
    first.is_some_and(|piece| canonical_combining_class(piece) == 0 && is_whole(piece))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was found, in the words of the text itself.
    fn found<'a>(text: &'a str, typed: &str) -> Vec<&'a str> {
        let query = Query::new(typed).expect("something to look for");
        query.find(text).into_iter().map(|place| &text[place]).collect()
    }

    #[test]
    fn every_place_is_found_from_left_to_right_and_none_twice() {
        let text = "Цена и кнопка всегда на экране. Цена не меняется, оценка тоже.";
        let places = Query::new("цена").unwrap().find(text);
        assert_eq!(places, [0..8, 57..65], "in bytes of the text");
        assert_eq!(found(text, "на"), ["на", "на", "на"], "also inside a word");
        assert_eq!(found("ааааа", "аа"), ["аа", "аа"], "the fifth letter belongs to no pair");
        assert_eq!(found("Всё, решили.", "всё, решили."), ["Всё, решили."], "the whole line");
        assert!(found("", "а").is_empty() && found("аб", "абв").is_empty() && found("Цена", "цены").is_empty());
    }

    #[test]
    fn big_and_small_letters_are_the_same() {
        assert_eq!(found("Привет, ПРИВЕТ и привет", "ПрИвЕт"), ["Привет", "ПРИВЕТ", "привет"]);
        assert_eq!(found("Über uns, ÜBER ALLES, uber", "über"), ["Über", "ÜBER"], "but an umlaut is a letter");
        assert_eq!(found("Ça va, ça ira", "ÇA"), ["Ça", "ça"]);
        // Made small, this letter of Turkish is an "i" with a dot as a sign of its own.
        for typed in ["istanbul", "ISTANBUL", "İstanbul"] {
            assert_eq!(found("İstanbul, istanbul", typed), ["İstanbul", "istanbul"], "{typed}");
        }
    }

    #[test]
    fn yo_and_ye_are_one_letter() {
        let text = "Ещё раз: еще, ЕЩЁ и ещё";
        for typed in ["еще", "ещё", "ЕЩЕ", "ЕЩЁ"] {
            assert_eq!(found(text, typed), ["Ещё", "еще", "ЕЩЁ", "ещё"], "{typed}");
        }
        assert_eq!(found("Ёлка, елка", "елка"), ["Ёлка", "елка"]);
        assert_eq!(found("Ёлка, елка", "ёлка"), ["Ёлка", "елка"]);
    }

    /// A Mac hands out names in which "й" is "и" and a sign after it, and text is pasted from anywhere.
    #[test]
    fn a_letter_in_two_pieces_is_the_same_as_a_whole_one() {
        let apart = "Матвеи\u{306} пришёл";
        assert_eq!(found("Матвей пришёл", "матвеи\u{306}"), ["Матвей"], "typed in pieces");
        assert_eq!(found(apart, "матвей"), ["Матвеи\u{306}"], "stored in pieces, and found with both of them");
        assert_eq!(found(apart, "МАТВЕИ\u{306}"), ["Матвеи\u{306}"]);
        // "ё" in pieces is still "е".
        assert_eq!(found("Все\u{308} решили, все", "все"), ["Все\u{308}", "все"]);
        assert_eq!(found("Всё решили, все", "все\u{308}"), ["Всё", "все"]);
        // Korean is written in syllables that can be stored as their two or three sounds.
        let sounds = "\u{1112}\u{1161}\u{11ab}";
        assert_eq!(found("한국어", sounds), ["한"]);
        assert_eq!(found(&format!("{sounds}국어"), "한국"), [format!("{sounds}국")]);
    }

    #[test]
    fn half_a_letter_is_not_found() {
        let nothing: [&str; 0] = [];
        for text in ["край", "краи\u{306}"] {
            assert_eq!(found(text, "и"), nothing, "{text:?}");
            assert_eq!(found(text, "й"), [&text["кра".len()..]], "{text:?}");
        }
        // No single code stands for this letter with its stress, so it stays in two pieces.
        let stressed = "за\u{301}мок";
        assert_eq!(found(stressed, "а"), nothing);
        assert_eq!(found(stressed, "\u{301}"), nothing);
        assert_eq!(found(stressed, "а\u{301}"), ["а\u{301}"]);
        assert_eq!(found(stressed, "зам"), nothing);
    }

    #[test]
    fn spaces_alone_are_no_search_and_a_gap_is_a_gap() {
        for typed in ["", " ", "   ", "\t", "\u{a0}", " \u{a0}\t\n"] {
            assert_eq!(Query::new(typed), None, "{typed:?}");
        }
        assert_eq!(Query::new("  цена и "), Query::new("цена и"), "spaces around the words do not count");
        assert_eq!(found("Цена и кнопка", "  цена и "), ["Цена и"]);
        assert_eq!(found("Цена и кнопка", "цена  и"), ["Цена и"], "two spaces typed");
        assert_eq!(found("Цена\u{a0}и  кнопка", "цена и кнопка"), ["Цена\u{a0}и  кнопка"], "other gaps in the text");
        assert!(found("ценаи кнопка", "цена и").is_empty(), "but no gap is no gap");
        assert_eq!(found("  цена  ", "цена"), ["цена"]);
    }

    /// Whatever the text and the question are made of, a place can be cut out of the text.
    #[test]
    fn every_place_lies_between_letters() {
        let texts = [
            "🎧 Запись №1 — «Ёлка»",
            "e\u{301}\u{323}x\u{301}",
            "İi\u{307}Iı",
            "한국어 \u{1112}\u{1161}\u{11ab}",
            " \u{301}a\u{308}\u{301}",
            "\u{301}\u{306}",
            "ﬁn ǅ \u{212b} \u{c5}",
            "\u{f40}\u{f73}\u{f71}",
        ];
        let typed = ["а", "e", "i", "한", "ё", "\u{301}", "🎧", "x", "é", "a", "ǆ", "å", "№1 —", "ı"];
        for text in texts {
            for typed in typed {
                let places = Query::new(typed).unwrap().find(text);
                let mut last = 0;
                for place in places {
                    assert!(text.get(place.clone()).is_some_and(|cut| !cut.is_empty()), "{typed:?} in {text:?}");
                    assert!(last <= place.start, "{typed:?} in {text:?}: places overlap");
                    last = place.end;
                }
            }
        }
        // The sign for ångström has a code of its own, and is still the letter "å".
        assert_eq!(found("ﬁn ǅ \u{212b} \u{c5}", "å"), ["\u{212b}", "\u{c5}"]);
    }
}
