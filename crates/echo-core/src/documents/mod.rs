//! The documents of a project. Echo reads their text once, and finds the passages that matter at a given moment.
//!
//! The files stay where they are. Their text is kept in `.echo/projects/`, and only files that have changed are read
//! again.

mod apart;
mod read;
mod search;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::library::{Library, write_atomic};
use crate::model::Folder;
pub use apart::{ARGUMENT, READER, answer};
pub use read::{EXTENSIONS, read};
use search::Index;
pub(crate) use search::{stem, stemmed};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub path: PathBuf,
    size: u64,
    /// Seconds since 1970.
    modified: u64,
    pub text: String,
    /// Why there is no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl Document {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
}

/// A folder with everything the models should know about it.
pub struct Project {
    pub name: String,
    pub about: String,
    pub documents: Vec<Document>,
    index: Index,
}

impl Project {
    /// Reads what is new or has changed. The first time this can take a while, so it does not belong on an interface
    /// thread. `on_document` hears how many are done, and of how many.
    pub fn open(library: &Library, folder: &Folder, mut on_document: impl FnMut(usize, usize)) -> Result<Self> {
        let cache = library.project_path(&folder.id);
        let known: Vec<Document> =
            std::fs::read(&cache).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let files = collect(&folder.documents);
        let mut documents = Vec::with_capacity(files.len());
        for (index, path) in files.iter().enumerate() {
            on_document(index, files.len());
            let (size, modified) = stamp(path);
            let unchanged = known.iter().find(|old| (&old.path, old.size, old.modified) == (path, size, modified));
            documents.push(unchanged.cloned().unwrap_or_else(|| {
                let (text, problem) = match apart::read_apart(path) {
                    Ok(text) => (text, None),
                    Err(error) => {
                        log::warn!("cannot read {}: {error:#}", path.display());
                        (String::new(), Some(format!("{error:#}")))
                    }
                };
                Document { path: path.clone(), size, modified, text, problem }
            }));
        }
        on_document(files.len(), files.len());
        if documents != known {
            if let Some(dir) = cache.parent() {
                std::fs::create_dir_all(dir)?;
            }
            write_atomic(&cache, &serde_json::to_vec(&documents)?)?;
        }
        let index = Index::new(&documents);
        Ok(Self { name: folder.name.clone(), about: folder.about.clone(), documents, index })
    }

    /// What a model should know from the beginning, in at most `room` bytes: everything, if it fits. Otherwise the
    /// beginning of every document, and [`Project::passages`] adds the rest when it is needed.
    pub fn background(&self, room: usize) -> String {
        let mut background = self.introduction();
        let readable: Vec<&Document> = self.readable().collect();
        if readable.is_empty() {
            return background;
        }
        let whole = self.fits(room);
        let mut chapters = DOCUMENTS.to_owned();
        if !whole {
            chapters += "\nOnly the beginning of each. Passages that matter will come with the questions.\n";
        }
        let nothing = chapters.len();
        let share = (room / readable.len()).min(1200);
        for document in readable {
            let text = if whole { document.text.as_str() } else { beginning(&document.text, share) };
            let chapter = chapter(&document.name(), text);
            // Hundreds of documents for a model with a short memory. The rest is still found by its passages.
            if !whole && background.len() + chapters.len() + chapter.len() > room {
                break;
            }
            chapters += &chapter;
        }
        // Documents are not announced when there is no room for a single one.
        if chapters.len() > nothing {
            background += &chapters;
        }
        background
    }

    /// Whether [`Project::background`] holds all documents completely.
    pub fn fits(&self, room: usize) -> bool {
        let chapters: usize =
            self.readable().map(|document| chapter(&document.name(), "").len() + document.text.trim().len()).sum();
        self.introduction().len() + DOCUMENTS.len() + chapters <= room
    }

    fn introduction(&self) -> String {
        let mut introduction = format!("# Project: {}\n", self.name);
        if !self.about.is_empty() {
            introduction += &format!("\n{}\n", self.about);
        }
        introduction
    }

    /// The documents that have text. Only these can be told to a model: whole, or by their beginnings and passages.
    pub fn readable(&self) -> impl Iterator<Item = &Document> {
        self.documents.iter().filter(|document| !document.text.is_empty())
    }

    /// What helps to understand something that was said, in a few thousand bytes: what the project is about, its names
    /// and terms as they are spelled, and the passages that have most to do with `text`. A summary is about the call.
    /// With all documents before it a model reads eight times as much, and writes the same.
    pub fn digest(&self, text: &str, room: usize) -> String {
        let mut digest = self.introduction();
        let names = self.names();
        if !names.is_empty() {
            digest += &format!("\n# Names and terms, as they are spelled\n{names}\n");
        }
        let passages = self.passages(text, room);
        if !passages.is_empty() {
            digest += &format!("\n# From the documents of the project\n{}\n", passages.join("\n"));
        }
        digest
    }

    /// The passages that have most to do with `text`, the best first, in at most `room` bytes.
    pub fn passages(&self, text: &str, room: usize) -> Vec<String> {
        let mut left = room;
        let mut passages = Vec::new();
        for passage in self.index.find(text, 8) {
            let document = &self.documents[passage.document];
            let passage = format!("[{}]\n{}\n", document.name(), document.text[passage.place.clone()].trim());
            let Some(rest) = left.checked_sub(passage.len()) else { break };
            left = rest;
            passages.push(passage);
        }
        passages
    }

    /// Names and terms that are likely to be said. Whisper spells them right far more often when it expects them.
    pub fn names(&self) -> String {
        search::names(&self.name, &self.about, &self.documents)
    }
}

const DOCUMENTS: &str = "\n# Documents of the project\n";

/// A document as it stands in the background.
fn chapter(name: &str, text: &str) -> String {
    format!("\n## {name}\n{}\n", text.trim())
}

/// All readable files behind the paths the user has chosen, folders included.
fn collect(sources: &[PathBuf]) -> Vec<PathBuf> {
    /// Somebody may choose their home folder.
    const MOST: usize = 500;
    let mut files = Vec::new();
    // By their real place on disk: a link may lead back into the folder it is in, and then there would be no end.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut waiting: Vec<PathBuf> = sources.iter().rev().cloned().collect();
    while let Some(path) = waiting.pop() {
        if files.len() >= MOST {
            log::warn!("only the first {MOST} documents are read");
            break;
        }
        let is_dir = path.is_dir();
        let is_wanted = is_dir || (path.is_file() && read::is_readable(&path));
        if !is_wanted || !seen.insert(std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone())) {
            continue;
        }
        if is_dir {
            let mut inside: Vec<PathBuf> =
                std::fs::read_dir(&path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
            inside.retain(|path| !is_hidden(path));
            inside.sort_by(|a, b| b.cmp(a));
            waiting.extend(inside);
        } else {
            files.push(path);
        }
    }
    files
}

/// Hidden files, the lock files of Office, and folders full of other people's code.
fn is_hidden(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with(['.', '~']) || matches!(&*name, "node_modules" | "target" | "__pycache__")
}

fn stamp(path: &Path) -> (u64, u64) {
    std::fs::metadata(path).map_or((0, 0), |file| {
        let modified = file.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        (file.len(), modified.map_or(0, |time| time.as_secs()))
    })
}

fn beginning(text: &str, limit: usize) -> &str {
    let text = text.trim();
    &text[..text.floor_char_boundary(limit)]
}

#[cfg(test)]
mod tests;
