//! One job at a time, in the background: files and recorded calls become library entries.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use anyhow::{Context as _, Result};

use crate::library::Library;
use crate::model::{Entry, Segment, new_id, now_iso};
use crate::recording::{self, MIC, Recording, SYSTEM};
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
    Fraction {
        fraction: f32,
        eta: Option<u64>,
    },
    Language(String),
    Segments(Vec<Segment>),
    /// A call is in the library, with the text that was written down on the way. This comes at once, whatever else is
    /// being worked on, so the call can be read and summed up. Its sound follows.
    Written(Box<Entry>),
    /// The sound of a call is safe in the library. The transcript is still being made.
    Saved(Box<Entry>),
    Done(Box<Entry>),
    Cancelled,
    Failed(String),
}

/// Runs jobs in the order they were added. Only one thing does not wait for its turn: a call that has just ended is
/// written into the library at once.
pub struct Queue {
    jobs: Sender<Job>,
    pub events: Receiver<(String, Event)>,
    is_busy: Arc<AtomicBool>,
    ending: Cancel,
}

impl Queue {
    /// `wake` is called after every event, for example to redraw the window.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (jobs, arrivals) = mpsc::channel::<Job>();
        let (ready, inbox) = mpsc::channel::<(Job, bool)>();
        let (outbox, events) = mpsc::channel();
        let wake = Arc::new(wake);
        let is_busy = Arc::new(AtomicBool::new(false));
        let busy = is_busy.clone();
        let ending = Cancel::default();
        let end = ending.clone();
        std::thread::Builder::new()
            .name("arrivals".into())
            .spawn({
                let (outbox, wake) = (outbox.clone(), wake.clone());
                move || {
                    for job in arrivals {
                        let written = write_down(&job);
                        let is_written = written.is_some();
                        if let Some(entry) = written {
                            let _ = outbox.send((job.id.clone(), Event::Written(Box::new(entry))));
                            wake();
                        }
                        if ready.send((job, is_written)).is_err() {
                            break;
                        }
                    }
                }
            })
            .expect("the system allows one more thread");
        std::thread::Builder::new()
            .name("transcription".into())
            .spawn(move || {
                for (job, is_written) in inbox {
                    if end.is_cancelled() {
                        break;
                    }
                    busy.store(true, Ordering::Relaxed);
                    let send = |event| {
                        let _ = outbox.send((job.id.clone(), event));
                        wake();
                    };
                    send(Event::Started);
                    send(match run(&job, is_written, &end, &send) {
                        Ok(entry) => Event::Done(Box::new(entry)),
                        Err(error) if error.is::<Cancelled>() => Event::Cancelled,
                        Err(error) => {
                            log::error!("job failed: {error:#}");
                            Event::Failed(format!("{error:#}"))
                        }
                    });
                    busy.store(false, Ordering::Relaxed);
                }
            })
            .expect("the system allows one more thread");
        Self { jobs, events, is_busy, ending }
    }

    /// Echo is being closed. The program that is running now is stopped, and no other job begins. This also stops
    /// what a job does not let its user stop: the sound of a call is saved even when nobody wants its text any
    /// more, but a program that goes on without Echo would write into files that the next start takes up again.
    pub fn end(&self) {
        self.ending.cancel();
    }

    /// Whether ffmpeg or Whisper may be running at this moment.
    pub fn is_busy(&self) -> bool {
        self.is_busy.load(Ordering::Relaxed)
    }

    pub fn add(&self, job: Job) {
        // The worker lives as long as the queue does.
        let _ = self.jobs.send(job);
    }
}

/// Puts a call that has just ended into the library. Its text is there, so nobody has to wait for its sound, or for
/// the hour-long file that is being transcribed right now. `None` for everything else, and for a call that is in the
/// library already: that one was left over from an earlier run and is finished in its turn.
fn write_down(job: &Job) -> Option<Entry> {
    let Source::Call(recording) = &job.source else { return None };
    if job.library.entry_of(&recording.dir).is_some() {
        return None;
    }
    let entry = recording.entry();
    match job.library.add(&entry) {
        Ok(()) => Some(entry),
        Err(error) => {
            // The library is asked once more when the turn of the call has come.
            log::warn!("the call is not written down yet: {error:#}");
            None
        }
    }
}

fn run(job: &Job, is_written: bool, ending: &Cancel, send: &dyn Fn(Event)) -> Result<Entry> {
    // Cancelled while it was still waiting. A call gets into the library all the same, only without its exact text.
    if job.cancel.is_cancelled() && !matches!(job.source, Source::Call(_)) {
        return Err(Cancelled.into());
    }
    let scratch = Scratch::new()?;
    match &job.source {
        Source::File(path) => transcribe_file(job, path, &scratch, send),
        Source::Call(recording) => transcribe_call(job, recording, is_written, &scratch, ending, send),
        Source::Entry(entry) => transcribe_again(job, entry, &scratch, send),
    }
}

fn transcribe_file(job: &Job, path: &Path, scratch: &Scratch, send: &dyn Fn(Event)) -> Result<Entry> {
    let started = Instant::now();
    let transcript = transcribe_track(job, path, scratch, started, (0.0, 1.0), send)?;
    let mut entry = Entry {
        id: new_id(),
        file_name: text::composed(&path.file_name().unwrap_or_default().to_string_lossy()),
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
        summary: None,
        notes: Vec::new(),
        analysis: None,
        in_project_memory: true,
        note_authors: std::collections::BTreeMap::new(),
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

fn transcribe_call(
    job: &Job,
    recording: &Recording,
    is_written: bool,
    scratch: &Scratch,
    ending: &Cancel,
    send: &dyn Fn(Event),
) -> Result<Entry> {
    // Written down a moment ago, or left over from a crash: with changes the user may have made since then.
    let known = job.library.entry_of(&recording.dir);
    if is_written && known.is_none() {
        // Somebody has deleted the call while it waited for its turn. It stays deleted.
        return Err(Cancelled.into());
    }
    let (is_new, is_done) =
        (known.is_none(), known.as_ref().is_some_and(|entry| entry.transcription_duration.is_some()));
    let mut entry = known.unwrap_or_else(|| recording.entry());
    if !is_done {
        // The sound comes before the exact text: whatever happens to that, the call can be listened to. Not to be
        // stopped by the user, who may have given up on the text. Only by the end of Echo itself.
        recording.mix(&job.tools, ending)?;
        if is_new {
            job.library.add(&entry)?;
        } else {
            // An hour of sound takes a while. In that time the call may have got its summary, or have been deleted.
            entry = job.library.entry(&entry.id).map_err(|_| Cancelled)?;
        }
    }
    send(Event::Saved(Box::new(entry.clone())));

    let result = if is_done {
        // Only the tracks were left to be packed.
        Ok(entry)
    } else {
        let started = Instant::now();
        let tracks = (recording.track(SYSTEM), recording.track(MIC));
        let transcript = transcribe_both(job, tracks, scratch, started, send);
        transcript.and_then(|transcript| store_text(job, &entry.id, transcript, started))
    };
    // This also happens after a failure, or the raw tracks would take the space of a film. If it goes wrong, the call
    // and its text are safe, and the next start tries again.
    if let Err(error) = recording.pack(&job.tools, ending) {
        log::error!("cannot pack the tracks in {}: {error:#}", recording.dir.display());
    }
    result
}

fn transcribe_again(job: &Job, entry: &Entry, scratch: &Scratch, send: &dyn Fn(Event)) -> Result<Entry> {
    let started = Instant::now();
    let dir = job.library.recording_dir(entry);
    let track = |name| dir.as_deref().and_then(|dir| recording::track(dir, name));
    let transcript = match (track(SYSTEM), track(MIC)) {
        (None, None) => {
            let media = job.library.media_path(entry).context("the media file is gone")?;
            transcribe_track(job, &media, scratch, started, (0.0, 1.0), send)?
        }
        tracks => transcribe_both(job, tracks, scratch, started, send)?,
    };
    store_text(job, &entry.id, transcript, started)
}

fn store_text(job: &Job, id: &str, transcript: Transcript, started: Instant) -> Result<Entry> {
    job.library.set_transcript(id, |entry| fill(entry, transcript, started))
}

/// The sound of the call and the microphone, as far as they were recorded.
fn transcribe_both(
    job: &Job,
    (others, me): (Option<PathBuf>, Option<PathBuf>),
    scratch: &Scratch,
    started: Instant,
    send: &dyn Fn(Event),
) -> Result<Transcript> {
    let track = |path: Option<PathBuf>, part| match path {
        Some(path) => transcribe_track(job, &path, scratch, started, part, send),
        None => Ok(Transcript::default()),
    };
    let others = track(others, (0.0, 0.5))?;
    let me = track(me, (0.5, 1.0))?;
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
