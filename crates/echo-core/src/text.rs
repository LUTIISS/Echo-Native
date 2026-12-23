//! Turning transcripts into text for people: clock times, durations and exports.

use crate::model::{Segment, Speaker};

/// The same text with every letter in one piece. A Mac hands out file names in which "й" is "и" and a sign that
/// follows it. Such a name looks the same, but it is not found by a search for "й", it sorts differently, and
/// Windows keeps a file with it next to its twin.
pub fn composed(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    text.nfc().collect()
}

/// `MM:SS`. Minutes keep growing past an hour, as in the current app.
pub fn timestamp(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// `31m 32s`, `45m` or `12s`.
pub fn duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    match (total / 60, total % 60) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m {s}s"),
    }
}

/// How speakers are called in an export. `None` leaves the names out.
#[derive(Clone, Copy)]
pub struct SpeakerNames<'a> {
    pub me: &'a str,
    pub others: &'a str,
}

impl SpeakerNames<'_> {
    pub fn of(&self, speaker: Speaker) -> &str {
        match speaker {
            Speaker::Me => self.me,
            Speaker::Others => self.others,
        }
    }
}

fn named(segment: &Segment, names: Option<SpeakerNames>) -> String {
    match (segment.speaker, names) {
        (Some(speaker), Some(names)) => format!("{}: {}", names.of(speaker), segment.text),
        _ => segment.text.clone(),
    }
}

/// Plain text, one segment per line. This is what "Copy" puts on the clipboard.
pub fn plain(segments: &[Segment], names: Option<SpeakerNames>) -> String {
    segments.iter().map(|s| named(s, names)).collect::<Vec<_>>().join("\n")
}

/// `[MM:SS] text` per line, the format of the `_transcript.txt` files next to the library.
pub fn timestamped(segments: &[Segment], names: Option<SpeakerNames>) -> String {
    segments.iter().map(|s| format!("[{}] {}", timestamp(s.start_time), named(s, names))).collect::<Vec<_>>().join("\n")
}

/// SubRip subtitles.
pub fn srt(segments: &[Segment], names: Option<SpeakerNames>) -> String {
    fn time(seconds: f64) -> String {
        let ms = (seconds.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    }
    segments
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}\n{} --> {}\n{}\n", i + 1, time(s.start_time), time(s.end_time), named(s, names)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn count_words(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

pub fn count_characters(text: &str) -> u64 {
    text.chars().filter(|c| !c.is_whitespace()).count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(start: f64, text: &str, speaker: Option<Speaker>) -> Segment {
        Segment { id: "s".into(), start_time: start, end_time: start + 1.5, text: text.into(), speaker }
    }

    #[test]
    fn durations_read_like_the_current_app() {
        assert_eq!(duration(12.4), "12s");
        assert_eq!(duration(1892.0), "31m 32s");
        assert_eq!(duration(2700.0), "45m");
        // Rounding must not produce "1m 60s".
        assert_eq!(duration(119.7), "2m");
        assert_eq!(timestamp(3725.9), "62:05");
    }

    #[test]
    fn exports_name_speakers_only_when_they_are_known() {
        let names = Some(SpeakerNames { me: "Я", others: "Собеседники" });
        let segments = [segment(0.0, "Привет", Some(Speaker::Me)), segment(62.25, "Да", None)];
        assert_eq!(timestamped(&segments, names), "[00:00] Я: Привет\n[01:02] Да");
        assert_eq!(plain(&segments, None), "Привет\nДа");
        assert!(srt(&segments, names).contains("2\n00:01:02,250 --> 00:01:03,750\nДа"));
    }

    #[test]
    fn subtitles_are_numbered_and_timed_as_players_expect() {
        let names = Some(SpeakerNames { me: "Я", others: "Собеседники" });
        let segments = [
            segment(0.0, "Привет", Some(Speaker::Others)),
            // The end of a minute and of an hour, rounded up to them.
            segment(3598.4996, "Час прошёл", Some(Speaker::Me)),
        ];
        let expected = "1\n00:00:00,000 --> 00:00:01,500\nСобеседники: Привет\n\n\
                        2\n00:59:58,500 --> 01:00:00,000\nЯ: Час прошёл\n";
        assert_eq!(srt(&segments, names), expected);
        assert_eq!(srt(&segments[..1], None), "1\n00:00:00,000 --> 00:00:01,500\nПривет\n");
        assert_eq!(
            (srt(&[], names), plain(&[], names), timestamped(&[], names)),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn times_that_cannot_be_are_shown_as_the_beginning() {
        for nowhere in [-5.0, -0.0, f64::NAN, f64::NEG_INFINITY] {
            assert_eq!((timestamp(nowhere), duration(nowhere)), ("00:00".to_owned(), "0s".to_owned()), "{nowhere}");
        }
        assert_eq!(
            (timestamp(59.999), timestamp(60.0), timestamp(36_000.0)),
            ("00:59".into(), "01:00".into(), "600:00".into())
        );
        assert_eq!((duration(59.4), duration(59.5), duration(3600.0)), ("59s".into(), "1m".into(), "60m".into()));
    }

    #[test]
    fn words_and_letters_are_counted_in_any_language() {
        let text = "  Привет,\u{a0}мир!\n\tHello  世界 🎧 ";
        assert_eq!((count_words(text), count_characters(text)), (5, 19));
        assert_eq!((count_words(""), count_characters(" \n ")), (0, 0));
    }
}
