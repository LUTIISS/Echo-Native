//! What was dictated, kept on this computer.
//!
//! Every dictation ends up here, whether its text got into the program in front or not: what was said must not be
//! lost because no field was ready for it. The last hundred are kept, in one file in Echo's own folder. It is not in
//! the library: the library holds recordings and may lie in a folder that other people see.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::library::write_atomic;
use crate::model::{new_id, now_iso};
use crate::settings::data_dir;

/// How many dictations are kept. The oldest one goes when a new one comes.
pub const KEPT: usize = 100;

/// One dictation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dictated {
    pub id: String,
    /// When it was said, the way JavaScript's `toISOString` writes it.
    pub created_at: String,
    pub text: String,
    pub fate: Fate,
}

/// What became of a dictated text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fate {
    /// It was put where the cursor was.
    Inserted,
    /// It was left on the clipboard, for the user to paste.
    Copied,
    /// Neither: it is only here.
    Kept,
}

/// The dictations of this computer, newest first. Every change is written to the file before it is kept in memory,
/// so what the window shows is what the next start finds.
pub struct History {
    path: PathBuf,
    items: Vec<Dictated>,
}

impl History {
    /// Where the history lies when nobody says otherwise.
    pub fn file() -> PathBuf {
        data_dir().join("dictations.json")
    }

    /// A file that is missing is an empty history. One that cannot be read is put aside, not written over: it may be
    /// the only place where somebody's words are.
    pub fn open(path: &Path) -> Self {
        let items = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                log::error!("the history of dictations cannot be read: {error}");
                let aside = path.with_extension(format!("{}.damaged", new_id()));
                if let Err(error) = std::fs::rename(path, &aside) {
                    log::error!("and cannot be put aside: {error}");
                }
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self { path: path.to_owned(), items }
    }

    /// Newest first.
    pub fn items(&self) -> &[Dictated] {
        &self.items
    }

    /// Remembers a dictation that has just ended.
    pub fn add(&mut self, text: &str, fate: Fate) -> Result<()> {
        self.add_at(text, fate, now_iso())
    }

    /// For tests, which have a clock of their own.
    #[doc(hidden)]
    pub fn add_at(&mut self, text: &str, fate: Fate, created_at: String) -> Result<()> {
        let mut items = Vec::with_capacity(self.items.len() + 1);
        items.push(Dictated { id: new_id(), created_at, text: text.to_owned(), fate });
        items.extend(self.items.iter().take(KEPT - 1).cloned());
        self.keep(items)
    }

    /// Forgets one dictation. One that is not there is not missed.
    pub fn remove(&mut self, id: &str) -> Result<()> {
        if !self.items.iter().any(|item| item.id == id) {
            return Ok(());
        }
        self.keep(self.items.iter().filter(|item| item.id != id).cloned().collect())
    }

    /// Forgets everything. The file goes as well, so that no text is left in a file that looks empty in Echo.
    pub fn clear(&mut self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => {
                self.items.clear();
                Ok(())
            }
        }
    }

    fn keep(&mut self, items: Vec<Dictated>) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&self.path, &serde_json::to_vec_pretty(&items)?)?;
        self.items = items;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(history: &History) -> Vec<&str> {
        history.items().iter().map(|item| item.text.as_str()).collect()
    }

    #[test]
    fn what_was_dictated_is_still_there_after_a_restart_with_its_time_and_what_became_of_it() {
        let dir = tempfile::tempdir().unwrap();
        // A folder that is not there yet, with a name that no code page of Windows can spell.
        let path = dir.path().join("Данные 日本語").join("dictations.json");
        let mut history = History::open(&path);
        assert_eq!(history.items(), []);
        history.add_at("Привет, это первая диктовка. ", Fate::Inserted, "2026-12-24T09:00:00.000Z".into()).unwrap();
        history.add_at("А эта осталась в буфере обмена. ", Fate::Copied, "2026-12-24T09:05:00.000Z".into()).unwrap();
        history.add_at("А эта только здесь. ", Fate::Kept, "2026-12-24T09:06:00.000Z".into()).unwrap();

        let found = History::open(&path);
        let all = ["А эта только здесь. ", "А эта осталась в буфере обмена. ", "Привет, это первая диктовка. "];
        assert_eq!(texts(&found), all, "newest first");
        let fates: Vec<(Fate, &str)> = found.items().iter().map(|item| (item.fate, item.created_at.as_str())).collect();
        let times = ["2026-12-24T09:06:00.000Z", "2026-12-24T09:05:00.000Z", "2026-12-24T09:00:00.000Z"];
        assert_eq!(fates, [(Fate::Kept, times[0]), (Fate::Copied, times[1]), (Fate::Inserted, times[2])]);
        assert_ne!(found.items()[0].id, found.items()[1].id);
        // The clock of the computer, when nobody brings one.
        history.add("Сейчас. ", Fate::Inserted).unwrap();
        assert!(jiff::Timestamp::now().to_string()[..10] == history.items()[0].created_at[..10]);
    }

    #[test]
    fn only_the_last_hundred_dictations_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dictations.json");
        let mut history = History::open(&path);
        for number in 0..KEPT + 5 {
            history.add(&format!("диктовка {number}"), Fate::Inserted).unwrap();
        }
        assert_eq!(history.items().len(), KEPT);
        assert_eq!(history.items()[0].text, format!("диктовка {}", KEPT + 4));
        assert_eq!(history.items()[KEPT - 1].text, "диктовка 5", "the oldest five are gone");
        assert_eq!(History::open(&path).items(), history.items(), "and the file says the same");
    }

    #[test]
    fn one_dictation_can_be_removed_and_all_of_them_can_be_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dictations.json");
        let mut history = History::open(&path);
        for text in ["раз", "два", "три"] {
            history.add(text, Fate::Inserted).unwrap();
        }
        let second = history.items()[1].id.clone();
        history.remove(&second).unwrap();
        history.remove("no such dictation").unwrap();
        assert_eq!(texts(&history), ["три", "раз"]);
        assert_eq!(texts(&History::open(&path)), ["три", "раз"]);

        history.clear().unwrap();
        assert_eq!(history.items(), []);
        assert!(!path.exists(), "no text stays behind in a file");
        // Clearing what is clear already is no error, and the history goes on after it.
        history.clear().unwrap();
        history.add("снова", Fate::Kept).unwrap();
        assert_eq!(texts(&History::open(&path)), ["снова"]);
    }

    #[test]
    fn a_history_that_cannot_be_read_is_put_aside_and_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dictations.json");
        std::fs::write(&path, "{ half a file").unwrap();
        let mut history = History::open(&path);
        assert_eq!(history.items(), []);
        history.add("новая", Fate::Inserted).unwrap();
        assert_eq!(texts(&History::open(&path)), ["новая"]);
        let kept: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".damaged"))
            .collect();
        assert_eq!(kept.len(), 1, "the damaged file is still there: {kept:?}");
        assert_eq!(std::fs::read_to_string(dir.path().join(&kept[0])).unwrap(), "{ half a file");
    }

    #[test]
    fn a_history_that_cannot_be_written_says_so_and_keeps_what_it_had() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the folder of the history should be.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let mut history = History::open(&blocked.join("dictations.json"));
        assert!(history.add("не записать", Fate::Inserted).is_err());
        assert_eq!(history.items(), [], "the window never shows what the next start would not find");
    }
}
