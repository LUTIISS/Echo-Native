//! A recorded call on its way from raw tracks to a library entry.
//!
//! The recorder leaves `mic.wav`, `system.wav` and `recording.json` in a folder of their own. Until the tracks are
//! packed, the note stays there, so a call interrupted by a crash can be found and finished at the next start.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::library::Library;
use crate::model::{Entry, EntryKind, new_id};
use crate::tools::{Tools, command};
use crate::transcribe::{Cancel, run_to_end};

pub const MIC: &str = "mic";
pub const SYSTEM: &str = "system";
const NOTE: &str = "recording.json";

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
}

impl Recording {
    pub fn save_note(&self) -> Result<()> {
        crate::library::write_atomic(&self.dir.join(NOTE), &serde_json::to_vec_pretty(self)?)
    }

    /// A track as recorded, or as packed afterwards.
    pub fn track(&self, name: &str) -> Option<PathBuf> {
        ["wav", "m4a"].iter().map(|ext| self.dir.join(format!("{name}.{ext}"))).find(|path| path.is_file())
    }

    pub fn mix_path(&self) -> PathBuf {
        self.dir.join(format!("{}.m4a", self.name))
    }

    /// Calls that were recorded but never packed, for example because the computer lost power.
    pub fn unfinished(library: &Library) -> Vec<Self> {
        let Ok(dirs) = std::fs::read_dir(library.recordings_dir()) else { return Vec::new() };
        dirs.flatten()
            .filter_map(|dir| {
                let note = std::fs::read(dir.path().join(NOTE)).ok()?;
                let recording: Self = serde_json::from_slice(&note).ok()?;
                Some(Self { dir: dir.path(), ..recording })
            })
            .filter(|recording| recording.track(MIC).or_else(|| recording.track(SYSTEM)).is_some())
            .collect()
    }

    /// The library entry of this call, still without a transcript.
    pub fn entry(&self) -> Entry {
        Entry {
            id: new_id(),
            file_name: format!("{}.m4a", self.name),
            file_extension: Some("m4a".into()),
            source_file_path: Some(self.mix_path().to_string_lossy().into_owned()),
            created_at: self.created_at.clone(),
            detected_language: None,
            audio_duration: None,
            transcription_duration: None,
            word_count: None,
            character_count: None,
            segments: Vec::new(),
            folder_id: None,
            tag_ids: Vec::new(),
            kind: Some(EntryKind::Meeting),
            extra: serde_json::Map::new(),
        }
    }

    /// Mixes both tracks into one file to listen to.
    pub fn mix(&self, tools: &Tools, cancel: &Cancel) -> Result<()> {
        let tracks: Vec<PathBuf> = [MIC, SYSTEM].iter().filter_map(|name| self.track(name)).collect();
        let ffmpeg = tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
        let mut run = command(ffmpeg);
        run.args(["-v", "error", "-nostdin", "-y"]);
        for track in &tracks {
            run.arg("-i").arg(track);
        }
        if tracks.len() > 1 {
            let mix = "amix=inputs=2:duration=longest:normalize=0,alimiter=limit=0.95";
            run.args(["-filter_complex", mix]);
        }
        run.args(["-ar", "48000", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"]).arg(self.mix_path());
        run_to_end(run, cancel, |_| {}).context("cannot mix the recording")
    }

    /// Compresses the raw tracks. A raw track is removed only once its compressed copy is in place.
    pub fn pack(&self, tools: &Tools, cancel: &Cancel) -> Result<()> {
        let ffmpeg = tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
        for name in [MIC, SYSTEM] {
            let raw = self.dir.join(format!("{name}.wav"));
            if !raw.is_file() {
                continue;
            }
            let packed = self.dir.join(format!("{name}.m4a"));
            let partial = self.dir.join(format!("{name}.part.m4a"));
            let mut run = command(ffmpeg);
            run.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(&raw);
            run.args(["-c:a", "aac", "-b:a", "96k"]).arg(&partial);
            run_to_end(run, cancel, |_| {}).context("cannot compress a track")?;
            std::fs::rename(&partial, &packed)?;
            std::fs::remove_file(&raw)?;
        }
        remove_note(&self.dir)
    }
}

fn remove_note(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join(NOTE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}
