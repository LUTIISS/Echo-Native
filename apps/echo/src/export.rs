//! A recording as a file for other programs and other people: what the menu of "Export" offers.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use echo_core::Entry;
use echo_core::export::{self, Words};
use echo_core::text::{self, SpeakerNames};

use crate::i18n::{Language, Strings};
use crate::sidebar;

/// What a recording can be saved as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Every line with its speaker, as "Copy" puts it on the clipboard.
    Text,
    /// The same with its time in front of every line.
    Timed,
    Subtitles,
    Markdown,
    Word,
    Pdf,
    /// Only what a model wrote about the recording, as it wrote it.
    Summary,
}

impl Format {
    /// The lines alone, for other programs.
    pub const TEXTS: [Self; 3] = [Self::Text, Self::Timed, Self::Subtitles];
    /// The whole recording as a document, for other people.
    pub const DOCUMENTS: [Self; 3] = [Self::Markdown, Self::Word, Self::Pdf];

    /// How the menu calls it. The names of formats are the same in every language.
    pub fn label(self, t: &Strings) -> &str {
        match self {
            Self::Text => &t.export_text,
            Self::Timed => &t.export_timed,
            Self::Subtitles => &t.export_subtitles,
            Self::Markdown => "Markdown",
            Self::Word => "Word",
            Self::Pdf => "PDF",
            Self::Summary => &t.export_summary,
        }
    }

    /// The ending of its files, without the dot.
    pub fn ending(self) -> &'static str {
        match self {
            Self::Text | Self::Timed => "txt",
            Self::Subtitles => "srt",
            Self::Markdown | Self::Summary => "md",
            Self::Word => "docx",
            Self::Pdf => "pdf",
        }
    }

    /// How the save dialog calls this kind of file.
    fn kind(self) -> &'static str {
        match self {
            Self::Text | Self::Timed => "TXT",
            Self::Subtitles => "SRT",
            Self::Markdown | Self::Summary => "Markdown",
            Self::Word => "Word",
            Self::Pdf => "PDF",
        }
    }

    /// The name that the save dialog begins with. The text and the summary are called like their copies next to
    /// the library. Everything else has the name of the recording: a player finds subtitles by that name, and a
    /// document needs no other.
    pub fn file_name(self, entry: &Entry) -> String {
        let name = entry.base_name();
        match self {
            Self::Text | Self::Timed => format!("{name}_transcript.txt"),
            Self::Summary => format!("{name}_summary.md"),
            _ => format!("{name}.{}", self.ending()),
        }
    }
}

/// One file that is to be made and written.
pub struct Job {
    pub entry: Arc<Entry>,
    pub format: Format,
    pub path: PathBuf,
    /// The language of the words around the recording: the names of the speakers, the headings, the date.
    pub language: Language,
}

/// Makes the file and writes it. Not on the thread of the window: a PDF of a long call takes a moment to make,
/// and a disk on a network takes its time with anything.
pub fn save(job: &Job) -> Result<()> {
    let (entry, t) = (&*job.entry, job.language.strings());
    let names = Some(SpeakerNames { me: &t.speaker_me, others: &t.speaker_others });
    // The day and the length as the line under the tabs of the recording says them.
    let date = sidebar::date(entry).map(|date| job.language.date(date)).unwrap_or_default();
    let length = entry.audio_duration.filter(|seconds| seconds.is_finite() && *seconds >= 0.5);
    let length = length.map(|seconds| job.language.length(seconds)).unwrap_or_default();
    let words = Words {
        names,
        date: &date,
        length: &length,
        text: &t.tab_text,
        summary: &t.tab_summary,
        questions: &t.tab_questions,
        hint_at: &t.hint_at,
        what_to_say: &t.what_to_say,
    };
    let file = match job.format {
        Format::Text => text::plain(&entry.segments, names).into_bytes(),
        Format::Timed => text::timestamped(&entry.segments, names).into_bytes(),
        Format::Subtitles => text::srt(&entry.segments, names).into_bytes(),
        Format::Markdown => export::markdown(entry, &words).into_bytes(),
        Format::Word => export::docx(entry, &words)?,
        Format::Pdf => export::pdf(entry, &words)?,
        Format::Summary => entry.summary.as_ref().map(|summary| summary.text.clone()).unwrap_or_default().into_bytes(),
    };
    // Next to the target and then over it: whatever ends Echo in the middle, no half of a file is left under its name.
    echo_core::library::write_atomic(&job.path, &file)
}

/// Asks the system where a file shall go. The dialog opens in the folder that was used last, as the system
/// remembers it.
pub fn ask_where(name: &str, format: Format) -> Option<PathBuf> {
    rfd::FileDialog::new().set_file_name(name).add_filter(format.kind(), &[format.ending()]).save_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording(name: &str) -> Entry {
        let mut entry: Entry = serde_json::from_str(r#"{"id":"a","fileName":"","createdAt":""}"#).unwrap();
        entry.file_name = name.into();
        entry
    }

    #[test]
    fn every_file_is_named_after_its_recording_and_ends_as_its_kind_does() {
        let call = recording("Созвон 22.12.2026 09.05.m4a");
        let names = [Format::TEXTS, Format::DOCUMENTS].concat().into_iter().chain([Format::Summary]);
        let names: Vec<String> = names.map(|format| format.file_name(&call)).collect();
        assert_eq!(
            names,
            [
                "Созвон 22.12.2026 09.05_transcript.txt",
                "Созвон 22.12.2026 09.05_transcript.txt",
                "Созвон 22.12.2026 09.05.srt",
                "Созвон 22.12.2026 09.05.md",
                "Созвон 22.12.2026 09.05.docx",
                "Созвон 22.12.2026 09.05.pdf",
                "Созвон 22.12.2026 09.05_summary.md",
            ]
        );
        for format in [Format::TEXTS, Format::DOCUMENTS].concat().into_iter().chain([Format::Summary]) {
            let name = format.file_name(&recording("Вебинар.mp4"));
            assert!(name.starts_with("Вебинар") && name.ends_with(&format!(".{}", format.ending())), "{name}");
            // A name without an ending, as after a rename by hand, loses nothing.
            assert!(format.file_name(&recording("Созвон 12.30")).starts_with("Созвон 12.30"), "{format:?}");
        }
    }
}
