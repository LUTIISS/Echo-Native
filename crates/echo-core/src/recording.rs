//! A recorded call on its way from raw tracks to a library entry.
//!
//! The recorder leaves `mic.wav`, `system.wav` and `recording.json` in a folder of their own. Until the tracks are
//! packed, the note stays there, so a call interrupted by a crash can be found and finished at the next start. Whoever
//! works on a call holds a lock in its folder, so that nobody else takes a running call for an interrupted one.

use std::fs::{File, TryLockError};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::library::{Library, safe_name};
use crate::model::{Entry, EntryKind, Note, Segment, new_id, now_iso};
use crate::text;
use crate::tools::{Tools, add_input, command};
use crate::transcribe::{Cancel, run_to_end};

pub const MIC: &str = "mic";
pub const SYSTEM: &str = "system";
const NOTE: &str = "recording.json";
const LOCK: &str = ".lock";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    #[serde(skip)]
    pub dir: PathBuf,
    pub name: String,
    /// ISO 8601.
    pub created_at: String,
    /// The app the call was recorded from. `None` is the whole system.
    pub app: Option<String>,
    /// The project the call belongs to.
    #[serde(default)]
    pub folder_id: Option<String>,
    /// What was written down while the call went on. It is there at once, until the exact transcript takes its place.
    #[serde(default)]
    pub segments: Vec<Segment>,
    /// The hints that were given during the call.
    #[serde(default)]
    pub notes: Vec<Note>,
    /// How long the call was, in seconds. Known when it is over.
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(skip)]
    pub claim: Claim,
}

/// Holds a recording for one copy of Echo, until the last clone is gone. A crash gives it back as well.
#[derive(Clone, Debug, Default)]
pub struct Claim(#[expect(dead_code, reason = "keeps the lock")] Option<Arc<File>>);

/// Two recordings are the same, whoever works on them.
impl PartialEq for Claim {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Claim {
    /// `None` when somebody else holds it.
    pub fn take(dir: &Path) -> Option<Self> {
        let file = File::options().create(true).truncate(false).write(true).open(dir.join(LOCK));
        match file.map(|file| (file.try_lock(), file)) {
            Ok((Ok(()), file)) => Some(Self(Some(Arc::new(file)))),
            Ok((Err(TryLockError::WouldBlock), _)) => None,
            Ok((Err(TryLockError::Error(error)), _)) | Err(error) => {
                // Some network drives have no locks. There, a track that is still growing gives a running call away.
                log::warn!("cannot lock {}: {error}", dir.display());
                (!is_growing(dir)).then(Self::default)
            }
        }
    }
}

/// The recorder writes at least every two seconds.
fn is_growing(dir: &Path) -> bool {
    [MIC, SYSTEM].iter().any(|name| {
        let changed = std::fs::metadata(dir.join(format!("{name}.wav"))).and_then(|file| file.modified());
        changed.is_ok_and(|changed| changed.elapsed().is_ok_and(|ago| ago < Duration::from_secs(10)))
    })
}

impl Recording {
    /// A call that begins now. From here on it belongs to this copy of Echo.
    pub fn new(dir: PathBuf, name: impl Into<String>) -> Self {
        // The name becomes the name of a file, like the folder's own.
        let folder = dir.file_name().map_or_else(|| "Recording".into(), |name| name.to_string_lossy().into_owned());
        Self {
            claim: Claim::take(&dir).unwrap_or_default(),
            name: safe_name(&name.into(), &folder, 80),
            dir,
            created_at: now_iso(),
            app: None,
            folder_id: None,
            segments: Vec::new(),
            notes: Vec::new(),
            duration: None,
        }
    }

    pub fn save_note(&self) -> Result<()> {
        crate::library::write_atomic(&self.dir.join(NOTE), &serde_json::to_vec_pretty(self)?)
    }

    pub fn track(&self, name: &str) -> Option<PathBuf> {
        track(&self.dir, name)
    }

    pub fn mix_path(&self) -> PathBuf {
        self.dir.join(format!("{}.m4a", self.name))
    }

    /// Calls that were recorded but never packed, for example because the computer lost power. Those that somebody is
    /// still recording or working on are left out.
    pub fn unfinished(library: &Library) -> Vec<Self> {
        let Ok(dirs) = std::fs::read_dir(library.recordings_dir()) else { return Vec::new() };
        dirs.flatten()
            .filter_map(|dir| {
                let note = std::fs::read(dir.path().join(NOTE)).ok()?;
                let recording: Self = serde_json::from_slice(&note).ok()?;
                let recording = Self { dir: dir.path(), ..recording };
                recording.track(MIC).or_else(|| recording.track(SYSTEM))?;
                let claim = Claim::take(&recording.dir)?;
                Some(Self { claim, ..recording })
            })
            .collect()
    }

    /// The library entry of this call, with the text that was written down on the way.
    pub fn entry(&self) -> Entry {
        let all = text::plain(&self.segments, None);
        let has_text = !self.segments.is_empty();
        Entry {
            id: new_id(),
            file_name: format!("{}.m4a", self.name),
            file_extension: Some("m4a".into()),
            source_file_path: Some(self.mix_path().to_string_lossy().into_owned()),
            created_at: self.created_at.clone(),
            detected_language: None,
            audio_duration: self.duration,
            transcription_duration: None,
            word_count: has_text.then(|| text::count_words(&all)),
            character_count: has_text.then(|| text::count_characters(&all)),
            segments: self.segments.clone(),
            folder_id: self.folder_id.clone(),
            tag_ids: Vec::new(),
            kind: Some(EntryKind::Meeting),
            summary: None,
            notes: self.notes.clone(),
            analysis: None,
            in_project_memory: true,
            note_authors: std::collections::BTreeMap::new(),
            extra: serde_json::Map::new(),
        }
    }

    /// Mixes both tracks into one file to listen to. Until it is whole it has another name: the call is in the library
    /// already, and somebody may want to listen to it.
    pub fn mix(&self, tools: &Tools, cancel: &Cancel) -> Result<()> {
        let tracks: Vec<PathBuf> = [MIC, SYSTEM].iter().filter_map(|name| self.track(name)).collect();
        let ffmpeg = tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
        let mut run = command(ffmpeg);
        run.args(["-v", "error", "-nostdin", "-y"]);
        for track in &tracks {
            add_input(&mut run, track);
        }
        if tracks.len() > 1 {
            let mix = "amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95";
            run.args(["-filter_complex", mix]);
        }
        let partial = self.dir.join("mix.part.m4a");
        run.args(["-ar", "48000", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"]).arg(&partial);
        run_to_end(run, cancel, |_| {}).context("cannot mix the recording")?;
        std::fs::rename(&partial, self.mix_path()).context("cannot mix the recording")
    }

    /// Compresses the raw tracks. A raw track is removed only once its compressed copy is in place.
    pub fn pack(&self, tools: &Tools, cancel: &Cancel) -> Result<()> {
        let ffmpeg = tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
        for name in [MIC, SYSTEM] {
            let raw = self.dir.join(format!("{name}.wav"));
            // What is no recording stays as it is, for somebody to look at. The call is finished without it.
            if !is_sound(&raw) {
                continue;
            }
            let packed = self.dir.join(format!("{name}.m4a"));
            let partial = self.dir.join(format!("{name}.part.m4a"));
            let mut run = command(ffmpeg);
            run.args(["-v", "error", "-nostdin", "-y"]);
            add_input(&mut run, &raw);
            run.args(["-c:a", "aac", "-b:a", "96k"]).arg(&partial);
            run_to_end(run, cancel, |_| {}).context("cannot compress a track")?;
            std::fs::rename(&partial, &packed)?;
            std::fs::remove_file(&raw)?;
        }
        // Without its note the call is finished, whether the lock can be removed or not.
        remove_file(&self.dir.join(NOTE))?;
        remove_file(&self.dir.join(LOCK)).or_else(|error| {
            log::info!("the lock stays in {}: {error}", self.dir.display());
            Ok(())
        })
    }
}

/// A track as recorded, or as packed afterwards.
pub(crate) fn track(dir: &Path, name: &str) -> Option<PathBuf> {
    let raw = dir.join(format!("{name}.wav"));
    let packed = dir.join(format!("{name}.m4a"));
    if is_sound(&raw) { Some(raw) } else { packed.is_file().then_some(packed) }
}

/// Whether a raw track begins the way a recording does. A computer that goes down in the first moments of a call
/// leaves an empty file or one full of zeros. ffmpeg gives up on such a file, and on everything mixed with it.
fn is_sound(wav: &Path) -> bool {
    let mut start = [0u8; 4];
    File::open(wav).and_then(|mut file| file.read_exact(&mut start)).is_ok() && &start == b"RIFF"
}

fn remove_file(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
