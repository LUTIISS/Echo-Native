//! The JSON that Echo keeps in `.echo/`. Field names match the Electron app, so both read the same library.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::analysis::Analysis;

/// Who is talking in a recorded call. Files dropped into Echo have no speakers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    /// The microphone track.
    Me,
    /// The sound of the call.
    Others,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: String,
    /// Seconds from the start of the media.
    pub start_time: f64,
    pub end_time: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<Speaker>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub file_name: String,
    #[serde(default)]
    pub file_extension: Option<String>,
    #[serde(default)]
    pub source_file_path: Option<String>,
    /// ISO 8601, as JavaScript writes it.
    pub created_at: String,
    #[serde(default)]
    pub detected_language: Option<String>,
    #[serde(default)]
    pub audio_duration: Option<f64>,
    #[serde(default)]
    pub transcription_duration: Option<f64>,
    #[serde(default)]
    pub word_count: Option<u64>,
    #[serde(default)]
    pub character_count: Option<u64>,
    #[serde(default)]
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub tag_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<EntryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    /// Questions and answers, in the order in which they were asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// The moments that say how it went. Only there once a model has looked for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<Analysis>,
    /// Whether the models may be told about this recording in later calls of the project it lies in, or of its
    /// folder where there is no project. Only a "no" is written down. So a recording that nobody has taken out of
    /// the memory is stored the way it was before anybody could, and the Electron app and older versions of this one
    /// keep a "no" like any field they do not know.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub in_project_memory: bool,
    /// Who wrote which note, once more. A version of Echo from before a note could say who wrote it drops that
    /// from every note of a recording that it saves, and keeps this like any field it does not know. So the
    /// library puts the authors here before it writes a recording, and gives them back to the notes after it has
    /// read one. A note is known here by what it asks and answers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub note_authors: BTreeMap<String, String>,
    /// Fields written by another version of Echo. Kept as they are, so saving an entry never loses them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn yes() -> bool {
    true
}

/// serde hands every field over by reference.
fn is_yes(answer: &bool) -> bool {
    *answer
}

/// What a recording comes down to, written by a language model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Markdown.
    pub text: String,
    /// Who wrote it.
    pub model: String,
    /// ISO 8601.
    pub created_at: String,
}

/// Something a language model was asked about a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub question: String,
    /// Markdown.
    pub answer: String,
    /// Seconds into the call, for a hint that was given while it went on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    /// Who wrote the answer, for people: "Claude Opus". A note of an older version does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Note {
    /// What a note is known by where its author is written down a second time, see [`Entry::note_authors`]. The
    /// same on every computer and in every version, so it is counted by hand: FNV-1a over the question and the
    /// answer.
    fn key(&self) -> String {
        let bytes = self.question.bytes().chain([0x1f]).chain(self.answer.bytes());
        let hash =
            bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
        format!("{hash:016x}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// Recorded by Echo itself, so Echo also owns the audio files.
    Meeting,
}

const VIDEO_EXTENSIONS: [&str; 5] = ["mp4", "mov", "webm", "mkv", "m4v"];
pub const SUPPORTED_EXTENSIONS: [&str; 11] =
    ["mp4", "mp3", "webm", "m4a", "wav", "mov", "ogg", "mkv", "m4v", "opus", "flac"];

impl Entry {
    pub fn is_video(&self) -> bool {
        self.file_extension.as_deref().is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
    }

    pub fn is_meeting(&self) -> bool {
        self.kind == Some(EntryKind::Meeting)
    }

    /// The file name without its extension, as used for the exported text file.
    pub fn base_name(&self) -> &str {
        base_name(&self.file_name)
    }

    /// The authors of the notes as they are written down beside the notes, see [`Entry::note_authors`].
    pub(crate) fn authors(&self) -> BTreeMap<String, String> {
        self.notes.iter().filter_map(|note| Some((note.key(), note.model.clone()?))).collect()
    }

    /// Gives every note the author that was written down beside the notes, where the note itself has lost it.
    pub(crate) fn recall_authors(&mut self) {
        for note in &mut self.notes {
            if note.model.is_none() {
                note.model = self.note_authors.get(&note.key()).cloned();
            }
        }
    }

    /// By what it says, because its place in the list may have changed since it was shown.
    pub fn delete_note(&mut self, note: &Note) {
        if let Some(index) = self.notes.iter().position(|known| known == note) {
            self.notes.remove(index);
        }
    }

    /// How many seconds of media one second of processing covered.
    pub fn speed_ratio(&self) -> f64 {
        match (self.audio_duration, self.transcription_duration) {
            (Some(audio), Some(took)) if took > 0.0 => audio / took,
            _ => 0.0,
        }
    }
}

/// Drops the last extension: `talk.final.mp4` becomes `talk.final`. What follows the last dot is an extension only
/// if it looks like one. A call is named after its time, and renamed without `.m4a` it ends in `12.30`: those
/// minutes belong to the name.
pub fn base_name(file_name: &str) -> &str {
    let looks_like_one = |ending: &str| {
        (1..=5).contains(&ending.len())
            && ending.bytes().all(|sign| sign.is_ascii_alphanumeric())
            && ending.bytes().any(|sign| sign.is_ascii_alphabetic())
    };
    match file_name.rsplit_once('.') {
        Some((base, ending)) if !base.is_empty() && looks_like_one(ending) => base,
        _ => file_name,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub order: i64,
    /// What the folder is about, in the user's words. Together with the documents it makes the folder a project: the
    /// models know it when they help in a call or sum it up.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Files and folders that belong to the project. They stay where they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<PathBuf>,
    /// Fields written by another version of Echo.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Folder {
    pub fn is_project(&self) -> bool {
        !self.about.is_empty() || !self.documents.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    /// `#rrggbb`.
    pub color: String,
}

/// Folders and tags, stored together in `.echo/_metadata.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    /// Fields written by another version of Echo.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Metadata {
    pub fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// Direct children in display order. `None` lists the top level.
    pub fn children(&self, parent: Option<&str>) -> Vec<&Folder> {
        let mut children: Vec<_> = self.folders.iter().filter(|f| f.parent_id.as_deref() == parent).collect();
        children.sort_by_key(|f| f.order);
        children
    }

    /// The project a folder belongs to: the folder itself, or the nearest one around it.
    pub fn project_of(&self, folder: Option<&str>) -> Option<&Folder> {
        let mut folder = self.folder(folder?)?;
        // A damaged file could make a folder its own ancestor.
        for _ in 0..self.folders.len() {
            if folder.is_project() {
                return Some(folder);
            }
            folder = self.folder(folder.parent_id.as_deref()?)?;
        }
        None
    }

    /// Who keeps the memory of the recordings in a folder: the project that the folder belongs to, with everything
    /// in it, or, outside every project, the folder alone. A recording that lies in no folder has no memory.
    pub fn memory_of(&self, folder: Option<&str>) -> Option<&Folder> {
        self.project_of(folder).or_else(|| self.folder(folder?))
    }

    /// The project or the folder that remembers a recording: the keeper of its memory, unless the user has taken the
    /// recording out, or there is no summary yet that could be told. Only these recordings reach a model in later
    /// calls of that project or folder.
    pub fn remembers(&self, entry: &Entry) -> Option<&Folder> {
        let has_something_to_tell = entry.in_project_memory && entry.summary.is_some();
        self.memory_of(entry.folder_id.as_deref()).filter(|_| has_something_to_tell)
    }

    /// The memory that a project or a folder keeps: the recordings that it remembers, in the order in which they
    /// come.
    pub fn memory<'a>(
        &'a self,
        keeper: &str,
        entries: impl IntoIterator<Item = &'a Entry>,
    ) -> impl Iterator<Item = &'a Entry> {
        entries.into_iter().filter(move |entry| self.remembers(entry).is_some_and(|found| found.id == keeper))
    }

    /// The folder itself and everything nested in it.
    pub fn subtree(&self, id: &str) -> Vec<String> {
        let mut ids = vec![id.to_owned()];
        let mut next = 0;
        while next < ids.len() {
            let parent = ids[next].clone();
            for child in self.children(Some(&parent)) {
                // A damaged file could make a folder its own ancestor.
                if !ids.contains(&child.id) {
                    ids.push(child.id.clone());
                }
            }
            next += 1;
        }
        ids
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The current moment the way JavaScript's `toISOString` writes it.
pub fn now_iso() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file_name: &str, extension: Option<&str>) -> Entry {
        Entry {
            id: "a".into(),
            file_name: file_name.into(),
            file_extension: extension.map(str::to_owned),
            source_file_path: None,
            created_at: "2026-12-22T09:30:00.000Z".into(),
            detected_language: None,
            audio_duration: None,
            transcription_duration: None,
            word_count: None,
            character_count: None,
            segments: Vec::new(),
            folder_id: None,
            tag_ids: Vec::new(),
            kind: None,
            summary: None,
            notes: Vec::new(),
            analysis: None,
            in_project_memory: true,
            note_authors: BTreeMap::new(),
            extra: Map::new(),
        }
    }

    #[test]
    fn a_name_loses_only_its_last_ending() {
        for (file, base) in [
            ("talk.final.mp4", "talk.final"),
            ("Созвон с Мариной.m4a", "Созвон с Мариной"),
            ("README", "README"),
            (".hidden", ".hidden"),
            ("name.", "name."),
            ("", ""),
            (".", "."),
            ("🎧.wav", "🎧"),
            ("Лекция. Сетки и ритм.mov", "Лекция. Сетки и ритм"),
            ("old.3gp", "old"),
            ("Interview.MP3", "Interview"),
        ] {
            assert_eq!(base_name(file), base, "{file:?}");
            assert_eq!(entry(file, None).base_name(), base);
        }
    }

    /// Renamed by hand, a recording may have no ending at all. Its name is not cut at the first dot that comes along.
    #[test]
    fn a_time_a_date_or_a_sentence_at_the_end_of_a_name_is_no_ending() {
        for whole in [
            "Созвон 22.12.2026 12.30",
            "Планёрка 9.05",
            "Версия 2.0",
            "Что решили. Итог",
            "Итоги встречи.",
            "Запись №3. часть вторая",
        ] {
            assert_eq!(base_name(whole), whole);
        }
        assert_eq!(base_name("Созвон 22.12.2026 12.30.m4a"), "Созвон 22.12.2026 12.30");
    }

    #[test]
    fn what_an_entry_is_follows_from_its_fields() {
        for video in ["mp4", "MOV", "WebM", "mkv", "m4v"] {
            assert!(entry("x", Some(video)).is_video(), "{video}");
        }
        for sound in ["m4a", "mp3", "wav", "", "mp4 "] {
            assert!(!entry("x", Some(sound)).is_video(), "{sound:?}");
        }
        assert!(!entry("x.mp4", None).is_video(), "the name alone does not say it");
        for known in VIDEO_EXTENSIONS {
            assert!(SUPPORTED_EXTENSIONS.contains(&known), "{known} can be shown but not opened");
        }
        assert!(!entry("x", None).is_meeting());
        assert!(Entry { kind: Some(EntryKind::Meeting), ..entry("x", None) }.is_meeting());

        let speed = |audio, took| {
            Entry { audio_duration: audio, transcription_duration: took, ..entry("x", None) }.speed_ratio()
        };
        assert_eq!(speed(Some(600.0), Some(60.0)), 10.0);
        assert_eq!(speed(Some(600.0), Some(0.0)), 0.0, "nothing is divided by zero");
        assert_eq!((speed(None, Some(60.0)), speed(Some(600.0), None), speed(None, None)), (0.0, 0.0, 0.0));
    }

    #[test]
    fn a_note_is_deleted_by_what_it_says() {
        let note = |question: &str| Note { question: question.into(), answer: "Да".into(), at: None, model: None };
        let mut asked = Entry { notes: vec![note("раз"), note("два"), note("раз")], ..entry("x", None) };
        asked.delete_note(&note("раз"));
        assert_eq!(asked.notes, [note("два"), note("раз")], "of two that say the same, one goes");
        asked.delete_note(&Note { at: Some(1.0), ..note("два") });
        assert_eq!(asked.notes.len(), 2, "a hint given at another moment is another note");
        asked.delete_note(&note("нет такой"));
        assert_eq!(asked.notes.len(), 2);
    }

    fn folder(id: &str, parent: Option<&str>, order: i64) -> Folder {
        Folder {
            id: id.into(),
            name: id.to_uppercase(),
            parent_id: parent.map(str::to_owned),
            color: None,
            created_at: String::new(),
            order,
            about: String::new(),
            documents: Vec::new(),
            extra: Map::new(),
        }
    }

    #[test]
    fn folders_know_their_children_also_in_a_damaged_file() {
        let meta = Metadata {
            folders: vec![
                folder("work", None, 1),
                folder("home", None, 0),
                folder("calls", Some("work"), 0),
                folder("old", Some("calls"), 0),
                folder("lost", Some("no such folder"), 0),
            ],
            ..Metadata::default()
        };
        let ids = |folders: Vec<&Folder>| folders.iter().map(|folder| folder.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(meta.children(None)), ["home", "work"], "in the order the user gave them");
        assert_eq!(ids(meta.children(Some("work"))), ["calls"]);
        assert_eq!(meta.subtree("work"), ["work", "calls", "old"]);
        assert_eq!(meta.subtree("old"), ["old"]);
        assert_eq!(meta.subtree("no such folder"), ["no such folder", "lost"]);
        assert!(meta.folder("calls").is_some() && meta.folder("CALLS").is_none());

        // Each the parent of the other: the walk through them still ends.
        let circle =
            Metadata { folders: vec![folder("a", Some("b"), 0), folder("b", Some("a"), 0)], ..Metadata::default() };
        assert_eq!(circle.subtree("a"), ["a", "b"]);
        let itself = Metadata { folders: vec![folder("a", Some("a"), 0)], ..Metadata::default() };
        assert_eq!(itself.subtree("a"), ["a"]);
    }

    #[test]
    fn a_folder_is_a_project_once_it_says_what_it_is_about() {
        assert!(!folder("a", None, 0).is_project());
        assert!(Folder { about: "Приложение для пекарни".into(), ..folder("a", None, 0) }.is_project());
        assert!(Folder { documents: vec!["offer.pdf".into()], ..folder("a", None, 0) }.is_project());
    }

    /// A library with two projects, one of them inside the other, and folders that are none.
    fn projects() -> Metadata {
        let project = |id: &str, parent: Option<&str>| Folder { about: id.into(), ..folder(id, parent, 0) };
        Metadata {
            folders: vec![
                project("shop", None),
                folder("calls", Some("shop"), 0),
                folder("march", Some("calls"), 0),
                project("blog", Some("shop")),
                folder("drafts", Some("blog"), 0),
                folder("private", None, 0),
                folder("diary", Some("private"), 0),
            ],
            ..Metadata::default()
        }
    }

    #[test]
    fn a_folder_belongs_to_the_nearest_project_around_it() {
        let meta = projects();
        let project = |folder: &str| meta.project_of(Some(folder)).map(|project| project.id.as_str());
        assert_eq!(project("shop"), Some("shop"), "a project is its own");
        assert_eq!((project("calls"), project("march")), (Some("shop"), Some("shop")), "however deep the folder is");
        assert_eq!(
            (project("blog"), project("drafts")),
            (Some("blog"), Some("blog")),
            "the nearest one, not the outer"
        );
        assert_eq!((project("private"), project("no such folder")), (None, None));
        assert!(meta.project_of(None).is_none(), "a recording in no folder is in no project");

        // Each the parent of the other, and neither a project: the search still ends.
        let circle =
            Metadata { folders: vec![folder("a", Some("b"), 0), folder("b", Some("a"), 0)], ..Metadata::default() };
        assert!(circle.project_of(Some("a")).is_none());
    }

    fn summed_up(id: &str, folder: Option<&str>) -> Entry {
        let summary =
            Summary { text: "Договорились".into(), model: String::new(), created_at: String::new() };
        Entry { id: id.into(), folder_id: folder.map(str::to_owned), summary: Some(summary), ..entry(id, None) }
    }

    /// A project keeps the memory of everything in it. Outside every project each folder keeps its own.
    #[test]
    fn the_memory_of_a_recording_is_kept_by_its_project_or_else_by_its_folder() {
        let meta = projects();
        let keeper = |folder: &str| meta.memory_of(Some(folder)).map(|keeper| keeper.id.as_str());
        assert_eq!((keeper("shop"), keeper("calls"), keeper("march")), (Some("shop"), Some("shop"), Some("shop")));
        assert_eq!((keeper("blog"), keeper("drafts")), (Some("blog"), Some("blog")), "the nearest project");
        assert_eq!(keeper("private"), Some("private"), "a folder outside every project keeps its own memory");
        assert_eq!(keeper("diary"), Some("diary"), "and so does a folder inside such a folder");
        assert_eq!(keeper("no such folder"), None);
        assert!(meta.memory_of(None).is_none(), "a recording in no folder has no memory");
    }

    #[test]
    fn only_recordings_that_have_a_summary_and_were_not_taken_out_are_remembered() {
        let meta = projects();
        let remembered = |entry: &Entry| meta.remembers(entry).map(|keeper| keeper.id.clone());
        assert_eq!(remembered(&summed_up("a", Some("shop"))).as_deref(), Some("shop"));
        assert_eq!(remembered(&summed_up("a", Some("march"))).as_deref(), Some("shop"), "also from a folder inside it");
        assert_eq!(remembered(&summed_up("a", Some("drafts"))).as_deref(), Some("blog"));
        assert_eq!(remembered(&summed_up("a", Some("private"))).as_deref(), Some("private"), "by its folder");
        assert_eq!(remembered(&summed_up("a", None)), None, "nobody keeps what lies in no folder");
        for folder in ["shop", "private"] {
            let taken_out = Entry { in_project_memory: false, ..summed_up("a", Some(folder)) };
            let not_summed_up = Entry { summary: None, ..summed_up("a", Some(folder)) };
            assert_eq!((remembered(&taken_out), remembered(&not_summed_up)), (None, None), "{folder}");
        }

        // A memory is what its keeper remembers, and nothing of the project or the folder inside it or around it.
        let entries = [
            summed_up("in the project", Some("shop")),
            summed_up("in a folder of it", Some("march")),
            Entry { in_project_memory: false, ..summed_up("taken out", Some("shop")) },
            Entry { summary: None, ..summed_up("not summed up", Some("calls")) },
            summed_up("in the inner project", Some("drafts")),
            summed_up("in a folder of no project", Some("private")),
            Entry { in_project_memory: false, ..summed_up("taken out of that folder", Some("private")) },
            summed_up("in a folder inside it", Some("diary")),
            summed_up("in no folder", None),
        ];
        let memory = |keeper| meta.memory(keeper, &entries).map(|entry| entry.id.as_str()).collect::<Vec<_>>();
        assert_eq!(memory("shop"), ["in the project", "in a folder of it"], "in the order in which they came");
        assert_eq!(memory("blog"), ["in the inner project"]);
        assert_eq!(memory("private"), ["in a folder of no project"], "the recordings of the same folder, no others");
        assert_eq!(memory("diary"), ["in a folder inside it"]);
        assert!(memory("calls").is_empty(), "what lies in a folder of a project is kept by the project");
    }

    /// The file of a recording says "no" and nothing else: a "yes" is what every file said before the question.
    #[test]
    fn only_a_recording_taken_out_of_the_memory_says_so_in_its_file() {
        let written = |entry: &Entry| serde_json::to_value(entry).unwrap();
        let kept = entry("x", None);
        assert!(kept.in_project_memory && written(&kept).get("inProjectMemory").is_none());
        let taken_out = Entry { in_project_memory: false, ..entry("x", None) };
        assert_eq!(written(&taken_out)["inProjectMemory"], Value::Bool(false));

        let read = |json: &str| serde_json::from_str::<Entry>(json).unwrap();
        let old = r#"{"id":"a","fileName":"x","createdAt":"2026-12-22T09:30:00.000Z"}"#;
        assert!(read(old).in_project_memory, "a file from before the question is in the memory");
        let answered = |answer: bool| old.replace('}', &format!(r#","inProjectMemory":{answer}}}"#));
        assert!(!read(&answered(false)).in_project_memory && read(&answered(true)).in_project_memory);
        // The field has a name of its own, so it is not kept a second time among the unknown ones.
        assert!(read(&answered(false)).extra.is_empty());
    }

    #[test]
    fn new_things_get_their_own_number_and_the_time_of_the_old_app() {
        assert_ne!(new_id(), new_id());
        assert_eq!(new_id().len(), 36);
        let now = now_iso();
        // 2026-12-22T09:30:00.000Z: what JavaScript writes, and what sorts by time when sorted by letters.
        assert_eq!(now.len(), 24, "{now}");
        assert!(now.ends_with('Z') && &now[10..11] == "T" && &now[19..20] == ".", "{now}");
        assert!(now.as_str() > "2026-12-22T09:30:00.000Z" && now.as_str() < "2100", "{now}");
    }
}
