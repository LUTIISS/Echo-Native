//! One job at a time, in the background: files and recorded calls become library entries.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use anyhow::{Context as _, Result};

use crate::library::Library;
use crate::model::{Entry, Segment, new_id, now_iso};
use crate::recording::{MIC, Recording, SYSTEM};
use crate::text;
use crate::tools::{Tools, command};
use crate::transcribe::{self, Cancel, Cancelled, Options, Progress, Transcript};

#[derive(Clone, Debug)]
pub enum Source {
    File(PathBuf),
    Call(Recording),
    /// An entry that has sound but no text yet, or whose text should be made again.
    Entry(Box<Entry>),
}

pub struct Job {
    pub id: String,
    pub source: Source,
    pub options: Options,
    pub tools: Tools,
    pub library: Library,
    pub cancel: Cancel,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Comes again when the work has to begin anew.
    Started,
    Fraction { fraction: f32, eta: Option<u64> },
    Language(String),
    Segments(Vec<Segment>),
    /// The sound of a call is safe in the library. The transcript is still being made.
    Saved(Box<Entry>),
    Done(Box<Entry>),
    Cancelled,
    Failed(String),
}

/// Runs jobs in the order they were added.
pub struct Queue {
    jobs: Sender<Job>,
    pub events: Receiver<(String, Event)>,
}

impl Queue {
    /// `wake` is called after every event, for example to redraw the window.
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (outbox, events) = mpsc::channel();
        std::thread::Builder::new()
            .name("transcription".into())
            .spawn(move || {
                for job in inbox {
                    let send = |event| {
                        let _ = outbox.send((job.id.clone(), event));
                        wake();
                    };
                    send(Event::Started);
                    send(match run(&job, &send) {
                        Ok(entry) => Event::Done(Box::new(entry)),
                        Err(error) if error.is::<Cancelled>() => Event::Cancelled,
                        Err(error) => {
                            log::error!("job failed: {error:#}");
                            Event::Failed(format!("{error:#}"))
                        }
                    });
                }
            })
            .expect("the system allows one more thread");
        Self { jobs, events }
    }

    pub fn add(&self, job: Job) {
        // The worker lives as long as the queue does.
        let _ = self.jobs.send(job);
    }
}

fn run(job: &Job, send: &dyn Fn(Event)) -> Result<Entry> {
    // A job cancelled while it was still waiting.
    if job.cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    let scratch = Scratch::new()?;
    match &job.source {
        Source::File(path) => transcribe_file(job, path, &scratch, send),
        Source::Call(recording) => transcribe_call(job, recording, &scratch, send),
        Source::Entry(entry) => transcribe_again(job, entry, &scratch, send),
    }
}

fn transcribe_file(job: &Job, path: &Path, scratch: &Scratch, send: &dyn Fn(Event)) -> Result<Entry> {
    let started = Instant::now();
    let transcript = transcribe_track(job, path, scratch, started, (0.0, 1.0), send)?;
    let mut entry = Entry {
        id: new_id(),
        file_name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        file_extension: path.extension().map(|e| e.to_string_lossy().to_lowercase()),
        source_file_path: Some(path.to_string_lossy().into_owned()),
        created_at: now_iso(),
        detected_language: None,
        audio_duration: None,
        transcription_duration: None,
        word_count: None,
        character_count: None,
        segments: Vec::new(),
        folder_id: None,
        tag_ids: Vec::new(),
        kind: None,
        extra: serde_json::Map::new(),
    };
    fill(&mut entry, transcript, started);
    if entry.is_video()
        && let Err(error) = make_thumbnail(job, path, &job.library.thumbnail_path(&entry.id))
    {
        log::warn!("no thumbnail: {error:#}");
    }
    job.library.add(&entry)?;
    Ok(entry)
}

fn transcribe_call(job: &Job, recording: &Recording, scratch: &Scratch, send: &dyn Fn(Event)) -> Result<Entry> {
    // The sound comes first: whatever happens to the transcript, the call itself is already in the library.
    let entry = recording.entry();
    recording.mix(&job.tools, &Cancel::default())?;
    job.library.add(&entry)?;
    send(Event::Saved(Box::new(entry.clone())));

    let started = Instant::now();
    let result = transcribe_both(job, recording, scratch, started, send);
    // Packing also runs after a failure, or the raw tracks would take the space of a film.
    recording.pack(&job.tools, &Cancel::default())?;
    store_text(job, &entry.id, result?, started)
}

fn transcribe_again(job: &Job, entry: &Entry, scratch: &Scratch, send: &dyn Fn(Event)) -> Result<Entry> {
    let started = Instant::now();
    let tracks = job.library.recording_dir(entry).map(|dir| Recording {
        dir,
        name: entry.base_name().to_owned(),
        created_at: entry.created_at.clone(),
        app: None,
    });
    let transcript = match tracks {
        Some(call) if call.track(SYSTEM).is_some() || call.track(MIC).is_some() => {
            transcribe_both(job, &call, scratch, started, send)?
        }
        _ => {
            let media = job.library.media_path(entry).context("the media file is gone")?;
            transcribe_track(job, &media, scratch, started, (0.0, 1.0), send)?
        }
    };
    store_text(job, &entry.id, transcript, started)
}

/// Adds the text to the entry as it is now: the user may have renamed or moved it in the meantime.
fn store_text(job: &Job, id: &str, transcript: Transcript, started: Instant) -> Result<Entry> {
    let mut entry = job.library.entry(id)?;
    fill(&mut entry, transcript, started);
    job.library.add(&entry)?;
    Ok(entry)
}

fn transcribe_both(
    job: &Job,
    recording: &Recording,
    scratch: &Scratch,
    started: Instant,
    send: &dyn Fn(Event),
) -> Result<Transcript> {
    let track = |name: &str, part| match recording.track(name) {
        Some(path) => transcribe_track(job, &path, scratch, started, part, send),
        None => Ok(Transcript::default()),
    };
    let others = track(SYSTEM, (0.0, 0.5))?;
    let me = track(MIC, (0.5, 1.0))?;
    Ok(Transcript {
        language: others.language.or(me.language),
        audio_duration: me.audio_duration.max(others.audio_duration),
        segments: transcribe::merge_tracks(me.segments, others.segments),
    })
}

/// `part` is the share of the job's progress that this track covers.
fn transcribe_track(
    job: &Job,
    path: &Path,
    scratch: &Scratch,
    started: Instant,
    part: (f32, f32),
    send: &dyn Fn(Event),
) -> Result<Transcript> {
    let wav = scratch.0.join("track.wav");
    transcribe::to_wav(&job.tools, path, &wav, &job.cancel)?;
    transcribe::transcribe(&job.tools, &wav, &job.options, &job.cancel, |progress| {
        send(match progress {
            Progress::Fraction(done) => {
                let fraction = part.0 + (part.1 - part.0) * done;
                Event::Fraction { fraction, eta: transcribe::eta(started, fraction) }
            }
            Progress::Language(language) => Event::Language(language),
            Progress::Segments(segments) => Event::Segments(segments),
            Progress::Restarted => Event::Started,
        });
    })
}

fn fill(entry: &mut Entry, transcript: Transcript, started: Instant) {
    let all = text::plain(&transcript.segments, None);
    entry.detected_language = transcript.language;
    entry.audio_duration = Some(transcript.audio_duration);
    entry.transcription_duration = Some(started.elapsed().as_secs_f64());
    entry.word_count = Some(text::count_words(&all));
    entry.character_count = Some(text::count_characters(&all));
    entry.segments = transcript.segments;
}

fn make_thumbnail(job: &Job, video: &Path, output: &Path) -> Result<()> {
    let ffmpeg = job.tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
    let mut run = command(ffmpeg);
    run.args(["-v", "error", "-nostdin", "-y", "-ss", "1", "-i"]).arg(video);
    run.args(["-frames:v", "1", "-vf", "scale=144:144:force_original_aspect_ratio=increase,crop=144:144"]).arg(output);
    transcribe::run_to_end(run, &job.cancel, |_| {})
}

/// A private temporary folder that disappears with the job.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("echo-{}", new_id()));
        std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
