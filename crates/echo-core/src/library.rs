//! The transcript library: a folder with one JSON file per entry and readable text copies next to them.
//!
//! The layout is the one the Electron app uses, so both can open the same folder:
//! `.echo/<id>.json`, `.echo/_metadata.json`, `.echo/media/`, `<name>_transcript.txt` (inside the entry's folder). New
//! here is `<name>_summary.md` next to the transcript.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context as _, Result, bail};

use crate::model::{Entry, Folder, Metadata, Note, Summary, Tag, new_id, now_iso};
use crate::text;

#[derive(Clone, Debug)]
pub struct Library {
    root: PathBuf,
}

/// A transcript, a summary and a new name may arrive for one entry at the same moment, from different threads. Each
/// change reads the file, changes it and writes it back, so they have to take turns, or one would undo the other.
fn take_turns() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Library {
    /// Names a library without looking at the disk.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let library = Self::at(root);
        library.prepare()?;
        Ok(library)
    }

    /// Makes sure that the folder exists and may be read. On a Mac this can take until the user has answered a
    /// question, so it does not belong on an interface thread.
    pub fn prepare(&self) -> Result<()> {
        fs::create_dir_all(self.media_dir()).with_context(|| format!("cannot create {}", self.root.display()))?;
        fs::read_dir(self.echo_dir()).with_context(|| format!("no access to {}", self.root.display()))?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn echo_dir(&self) -> PathBuf {
        self.root.join(".echo")
    }

    pub fn media_dir(&self) -> PathBuf {
        self.echo_dir().join("media")
    }

    /// The text of a project's documents, so that they are not read again every time.
    pub(crate) fn project_path(&self, folder: &str) -> PathBuf {
        self.echo_dir().join("projects").join(format!("{folder}.json"))
    }

    /// Calls recorded by Echo live in plain sight, one folder per call.
    pub fn recordings_dir(&self) -> PathBuf {
        self.root.join("Recordings")
    }

    fn entry_path(&self, id: &str) -> PathBuf {
        self.echo_dir().join(format!("{id}.json"))
    }

    // Entries

    /// Every readable entry, newest first. A damaged file is skipped and logged, never deleted.
    pub fn entries(&self) -> Vec<Entry> {
        let Ok(files) = fs::read_dir(self.echo_dir()) else { return Vec::new() };
        let mut entries: Vec<Entry> = files
            .flatten()
            .map(|file| file.path())
            .filter(|path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                name.ends_with(".json") && !name.starts_with(['_', '.'])
            })
            .filter_map(|path| match read_json(&path) {
                Ok(entry) => Some(entry),
                Err(error) => {
                    log::warn!("skipping {}: {error:#}", path.display());
                    None
                }
            })
            .collect();
        entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        entries
    }

    pub fn entry(&self, id: &str) -> Result<Entry> {
        read_json(&self.entry_path(id))
    }

    /// Also `true` for a damaged entry, which must not be written over.
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.entry_path(id).exists()
    }

    /// The entry of the call that was recorded into this folder.
    pub fn entry_of(&self, recording: &Path) -> Option<Entry> {
        self.entries().into_iter().find(|entry| self.recording_dir(entry).as_deref() == Some(recording))
    }

    /// Stores a new entry and its readable copies.
    pub fn add(&self, entry: &Entry) -> Result<()> {
        write_json(&self.entry_path(&entry.id), entry)?;
        self.write_copies(entry)
    }

    /// Applies a change to the entry as it is on disk now, so a stale copy in memory cannot undo newer edits.
    fn update(&self, id: &str, change: impl FnOnce(&mut Entry)) -> Result<Entry> {
        let _turn = take_turns();
        let mut entry = self.entry(id)?;
        change(&mut entry);
        write_json(&self.entry_path(id), &entry)?;
        Ok(entry)
    }

    /// Like `update`, for changes that also move the readable copies.
    fn update_with_copies(&self, id: &str, change: impl FnOnce(&mut Entry)) -> Result<Entry> {
        let meta = self.metadata();
        let before = self.copies(&self.entry(id)?, &meta);
        let shared = self.are_copies_shared(id, &before, &meta);
        let entry = self.update(id, change)?;
        if shared {
            self.write_copies(&entry)?;
        } else {
            for (before, after) in before.iter().zip(&self.copies(&entry, &meta)) {
                move_file(before, after);
            }
        }
        Ok(entry)
    }

    /// Two entries with one name in one folder share their copies, so neither may take them away from the other.
    fn are_copies_shared(&self, id: &str, copies: &[PathBuf; 2], meta: &Metadata) -> bool {
        self.entries().iter().any(|other| other.id != id && self.copies(other, meta) == *copies)
    }

    fn write_copies(&self, entry: &Entry) -> Result<()> {
        let [transcript, summary] = self.copies(entry, &self.metadata());
        if let Some(dir) = transcript.parent() {
            fs::create_dir_all(dir)?;
        }
        write_atomic(&transcript, text::timestamped(&entry.segments, None).as_bytes())?;
        match &entry.summary {
            Some(notes) => write_atomic(&summary, notes.text.as_bytes()),
            None => Ok(()),
        }
    }

    /// Where the readable copies of an entry are: the transcript and the summary.
    fn copies(&self, entry: &Entry, meta: &Metadata) -> [PathBuf; 2] {
        let dir =
            entry.folder_id.as_deref().and_then(|id| self.folder_dir(id, meta)).unwrap_or_else(|| self.root.clone());
        ["transcript.txt", "summary.md"].map(|kind| dir.join(format!("{}_{kind}", entry.base_name())))
    }

    /// Renames the entry and its copies. Characters that Windows forbids are dropped on every system.
    pub fn rename(&self, id: &str, new_name: &str) -> Result<Entry> {
        let name = clean_name(new_name);
        if name.is_empty() {
            bail!("the name is empty");
        }
        self.update_with_copies(id, |entry| entry.file_name = name)
    }

    pub fn move_to_folder(&self, id: &str, folder_id: Option<&str>) -> Result<Entry> {
        self.update_with_copies(id, |entry| entry.folder_id = folder_id.map(str::to_owned))
    }

    pub fn set_tags(&self, id: &str, tag_ids: Vec<String>) -> Result<Entry> {
        self.update(id, |entry| entry.tag_ids = tag_ids)
    }

    /// Fills in what a transcription has found out. Whatever the user has changed in the meantime stays.
    pub(crate) fn set_transcript(&self, id: &str, change: impl FnOnce(&mut Entry)) -> Result<Entry> {
        let entry = self.update(id, change)?;
        self.write_copies(&entry)?;
        Ok(entry)
    }

    pub fn set_summary(&self, id: &str, summary: Summary) -> Result<Entry> {
        let entry = self.update(id, |entry| entry.summary = Some(summary))?;
        self.write_copies(&entry)?;
        Ok(entry)
    }

    pub fn add_note(&self, id: &str, note: Note) -> Result<Entry> {
        self.update(id, |entry| entry.notes.push(note))
    }

    pub fn delete_note(&self, id: &str, note: &Note) -> Result<Entry> {
        self.update(id, |entry| entry.delete_note(note))
    }

    /// Deletes the entry with everything Echo made for it. A file the user dropped in stays where it is.
    pub fn delete(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let meta = self.metadata();
        let mut files = vec![self.media_dir().join(format!("{id}_fast.mp4")), self.thumbnail_path(id)];
        let copies = self.copies(&entry, &meta);
        if !self.are_copies_shared(id, &copies, &meta) {
            files.extend(copies);
        }
        if let Some(extension) = &entry.file_extension {
            files.push(self.media_dir().join(format!("{id}.{extension}")));
        }
        for file in files {
            remove_file(&file);
        }
        let recording = self.recording_dir(&entry);
        fs::remove_file(self.entry_path(id)).with_context(|| format!("cannot delete entry {id}"))?;
        // Older versions could make two entries for one call. Its sound goes with the last of them.
        if let Some(dir) = recording.filter(|dir| self.entry_of(dir).is_none())
            && let Err(error) = fs::remove_dir_all(&dir)
        {
            log::warn!("cannot remove {}: {error}", dir.display());
        }
        Ok(())
    }

    /// The folder of a call recorded by Echo. `None` for anything outside `Recordings`, so that a path edited by
    /// hand can never make Echo delete someone's own folder.
    pub fn recording_dir(&self, entry: &Entry) -> Option<PathBuf> {
        if !entry.is_meeting() {
            return None;
        }
        let dir = Path::new(entry.source_file_path.as_deref()?).parent()?.to_path_buf();
        (dir.parent() == Some(self.recordings_dir().as_path()) && dir.is_dir()).then_some(dir)
    }

    /// The best playable file for an entry: the original first, then copies made by the Electron app.
    pub fn media_path(&self, entry: &Entry) -> Option<PathBuf> {
        let copy = |suffix: String| self.media_dir().join(format!("{}{suffix}", entry.id));
        let original = entry.source_file_path.as_deref().map(PathBuf::from);
        let copies = [
            Some(copy("_fast.mp4".into())),
            Some(copy(".mp4".into())),
            entry.file_extension.as_ref().map(|extension| copy(format!(".{extension}"))),
        ];
        original.into_iter().chain(copies.into_iter().flatten()).find(|path| path.is_file())
    }

    pub fn thumbnail_path(&self, id: &str) -> PathBuf {
        self.echo_dir().join(format!("{id}_thumb.jpg"))
    }

    /// Bytes used by the library, including recordings.
    pub fn size(&self) -> u64 {
        fn walk(dir: &Path) -> u64 {
            let Ok(entries) = fs::read_dir(dir) else { return 0 };
            entries
                .flatten()
                .map(|entry| match entry.file_type() {
                    Ok(kind) if kind.is_dir() => walk(&entry.path()),
                    Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
                    _ => 0,
                })
                .sum()
        }
        walk(&self.root)
    }

    // Folders and tags

    fn metadata_path(&self) -> PathBuf {
        self.echo_dir().join("_metadata.json")
    }

    pub fn metadata(&self) -> Metadata {
        let path = self.metadata_path();
        if !path.exists() {
            return Metadata::default();
        }
        read_json(&path).unwrap_or_else(|error| {
            log::warn!("cannot read folders and tags: {error:#}");
            Metadata::default()
        })
    }

    /// Changes folders and tags. Refuses to work on a damaged file: writing over it would lose every folder.
    fn update_metadata<T>(&self, change: impl FnOnce(&mut Metadata) -> Result<T>) -> Result<T> {
        let _turn = take_turns();
        let path = self.metadata_path();
        let mut meta = if path.exists() { read_json(&path)? } else { Metadata::default() };
        let result = change(&mut meta)?;
        write_json(&path, &meta)?;
        Ok(result)
    }

    /// Where a folder lives on disk. Folders mirror as real directories.
    pub fn folder_dir(&self, id: &str, meta: &Metadata) -> Option<PathBuf> {
        let mut names = Vec::new();
        let mut current = Some(id.to_owned());
        while let Some(id) = current {
            let folder = meta.folder(&id)?;
            names.push(folder.name.clone());
            if names.len() > meta.folders.len() {
                return None;
            }
            current = folder.parent_id.clone();
        }
        Some(names.iter().rev().fold(self.root.clone(), |path, name| path.join(name)))
    }

    pub fn create_folder(&self, name: &str, parent_id: Option<&str>) -> Result<Folder> {
        let folder = self.update_metadata(|meta| {
            let folder = Folder {
                id: new_id(),
                name: unique_name(name, parent_id, meta, None),
                parent_id: parent_id.map(str::to_owned),
                color: None,
                created_at: now_iso(),
                order: meta.children(parent_id).len() as i64,
                about: String::new(),
                documents: Vec::new(),
                extra: serde_json::Map::new(),
            };
            meta.folders.push(folder.clone());
            Ok(folder)
        })?;
        if let Some(dir) = self.folder_dir(&folder.id, &self.metadata()) {
            fs::create_dir_all(dir)?;
        }
        Ok(folder)
    }

    pub fn rename_folder(&self, id: &str, name: &str) -> Result<()> {
        let before = self.folder_dir(id, &self.metadata());
        self.update_metadata(|meta| {
            let parent = meta.folder(id).context("no such folder")?.parent_id.clone();
            let name = unique_name(name, parent.as_deref(), meta, Some(id));
            if let Some(folder) = meta.folders.iter_mut().find(|f| f.id == id) {
                folder.name = name;
            }
            Ok(())
        })?;
        if let (Some(before), Some(after)) = (before, self.folder_dir(id, &self.metadata())) {
            move_file(&before, &after);
        }
        Ok(())
    }

    /// Makes a folder a project, or an ordinary folder again.
    pub fn set_project(&self, id: &str, about: String, documents: Vec<PathBuf>) -> Result<()> {
        self.update_metadata(|meta| {
            let folder = meta.folders.iter_mut().find(|folder| folder.id == id).context("no such folder")?;
            (folder.about, folder.documents) = (about, documents);
            Ok(())
        })
    }

    /// Deletes a folder with its subfolders. Entries move to the top level, and files the user put into the
    /// directory by hand stay on disk.
    pub fn delete_folder(&self, id: &str) -> Result<()> {
        let meta = self.metadata();
        let ids = meta.subtree(id);
        for entry in self.entries() {
            if entry.folder_id.as_ref().is_some_and(|folder| ids.contains(folder)) {
                self.move_to_folder(&entry.id, None)?;
            }
        }
        // Children first: a directory can only be removed once it is empty.
        for dir in ids.iter().rev().filter_map(|id| self.folder_dir(id, &meta)) {
            let _ = fs::remove_dir(dir);
        }
        for id in &ids {
            remove_file(&self.project_path(id));
        }
        self.update_metadata(|meta| {
            meta.folders.retain(|f| !ids.contains(&f.id));
            Ok(())
        })
    }

    pub fn create_tag(&self, name: &str, color: &str) -> Result<Tag> {
        self.update_metadata(|meta| {
            let tag = Tag { id: new_id(), name: name.trim().to_owned(), color: color.to_owned() };
            meta.tags.push(tag.clone());
            Ok(tag)
        })
    }

    pub fn delete_tag(&self, id: &str) -> Result<()> {
        for entry in self.entries() {
            if entry.tag_ids.iter().any(|tag| tag == id) {
                let tags = entry.tag_ids.iter().filter(|tag| *tag != id).cloned().collect();
                self.set_tags(&entry.id, tags)?;
            }
        }
        self.update_metadata(|meta| {
            meta.tags.retain(|t| t.id != id);
            Ok(())
        })
    }
}

/// Removes characters that Windows does not allow in file names, and dots and spaces around the name.
pub fn clean_name(name: &str) -> String {
    let allowed: String = name.chars().filter(|c| !r#"<>:"/\|?*"#.contains(*c) && !c.is_control()).collect();
    allowed.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_owned()
}

/// A folder name that is valid everywhere and not taken by a sibling. Two siblings with one name would share one
/// directory, and deleting the first would take the second one's files with it.
fn unique_name(name: &str, parent: Option<&str>, meta: &Metadata, except: Option<&str>) -> String {
    let mut base = clean_name(name);
    if base.is_empty() {
        base = "Folder".into();
    }
    let upper = base.to_uppercase();
    let numbered_device = (upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.len() == 4
        && upper.ends_with(|c: char| ('1'..='9').contains(&c));
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered_device {
        base.insert(0, '_');
    }
    let taken = |candidate: &str| {
        // The top level also holds Echo's own `Recordings` folder.
        (parent.is_none() && candidate.eq_ignore_ascii_case("recordings"))
            || meta.folders.iter().any(|f| {
                f.parent_id.as_deref() == parent
                    && Some(f.id.as_str()) != except
                    && f.name.to_lowercase() == candidate.to_lowercase()
            })
    };
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base} {n}")).find(|name| !taken(name)).unwrap_or(base)
}

/// A free path for a new call: `Recordings/<name>`, with a number when the name is taken.
pub fn new_recording_dir(library: &Library, name: &str) -> Result<PathBuf> {
    let name = clean_name(name);
    let dir = library.recordings_dir();
    let path = std::iter::once(dir.join(&name))
        .chain((2..1000).map(|n| dir.join(format!("{name} {n}"))))
        .find(|path| !path.exists())
        .context("no free name for the recording")?;
    fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
    Ok(path)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} is damaged", path.display()))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

/// Writes next to the target and renames over it, so a crash leaves either the old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", new_id()));
    let written = fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.with_context(|| format!("cannot write {}", path.display()))
}

fn move_file(from: &Path, to: &Path) {
    if from == to || !from.exists() {
        return;
    }
    let made = to.parent().map_or(Ok(()), fs::create_dir_all);
    if let Err(error) = made.and_then(|()| fs::rename(from, to)) {
        log::warn!("cannot move {} to {}: {error}", from.display(), to.display());
    }
}

fn remove_file(path: &Path) {
    if path.exists()
        && let Err(error) = fs::remove_file(path)
    {
        log::warn!("cannot remove {}: {error}", path.display());
    }
}
