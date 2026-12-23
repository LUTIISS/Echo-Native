//! A recording as a document for other people: Markdown, Word and PDF.
//!
//! Each of them comes back as text or bytes, and whoever asked decides where it goes. The words around the recording
//! come from outside, because the core does not know the language of the interface.

mod docx;
mod markdown;
mod pdf;
mod prose;

pub use docx::docx;
pub use markdown::markdown;
pub use pdf::pdf;

use crate::model::{Entry, Summary};
use crate::text::{self, SpeakerNames};

/// What a document says besides the recording itself, in the language of its reader.
#[derive(Clone, Copy)]
pub struct Words<'a> {
    /// `None` leaves the names of the speakers out.
    pub names: Option<SpeakerNames<'a>>,
    /// The day of the recording, the way the reader writes dates. Left out when empty.
    pub date: &'a str,
    /// How long the recording is, in the words of the reader: "31 мин 32 с". Left out when empty.
    pub length: &'a str,
    /// The heading above the lines of the conversation, on a page where the summary stands before them.
    pub text: &'a str,
    /// The heading above the summary.
    pub summary: &'a str,
    /// The heading above the questions and hints.
    pub questions: &'a str,
    /// Says when a hint was given, with `{time}` where the time belongs.
    pub hint_at: &'a str,
    /// The heading of a hint that answers no question.
    pub what_to_say: &'a str,
}

/// One line of a conversation, as every document shows it.
struct Line {
    time: String,
    name: Option<String>,
    text: String,
}

fn lines<'a>(entry: &'a Entry, words: &'a Words<'a>) -> impl Iterator<Item = Line> + 'a {
    entry.segments.iter().map(|segment| {
        let name = segment.speaker.zip(words.names).map(|(speaker, names)| one_line(names.of(speaker)));
        Line {
            time: text::timestamp(segment.start_time),
            name: name.filter(|name| !name.is_empty()),
            text: one_line(&segment.text),
        }
    })
}

/// The name of the recording without the ending of its file.
fn heading(entry: &Entry) -> String {
    one_line(entry.base_name())
}

/// The day, the length and the language, as far as they are known.
fn meta(entry: &Entry, words: &Words) -> String {
    let language = entry.detected_language.as_deref().map(one_line).unwrap_or_default();
    let known = [one_line(words.date), one_line(words.length), language];
    known.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// What a model has written about the recording, if it says anything.
fn summary(entry: &Entry) -> Option<&Summary> {
    entry.summary.as_ref().filter(|summary| !summary.text.trim().is_empty())
}

/// The summary, paragraph by paragraph, for a page. Empty where there is none.
fn written(entry: &Entry) -> Vec<prose::Block> {
    summary(entry).map(|summary| prose::blocks(&summary.text)).unwrap_or_default()
}

/// The same text on one line. Ends of lines and tabs turn into spaces, and signs that only steer a teletype are left
/// out: no document has a place for them, and Word refuses a whole file because of one.
fn one_line(text: &str) -> String {
    let kept: String = text.chars().filter(|sign| !sign.is_control() || sign.is_ascii_whitespace()).collect();
    kept.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_put_on_one_line_without_losing_a_letter() {
        assert_eq!(one_line("  Срок —\t12\u{a0}дней,\r\n«под ключ»  "), "Срок — 12\u{a0}дней, «под ключ»");
        // What a broken recognizer or an old file may leave behind.
        assert_eq!(one_line("a\u{0}b\u{1b}[0mc\u{7f}\u{85}d"), "ab[0mcd");
        assert_eq!(one_line(" \n\t "), "");
    }
}
