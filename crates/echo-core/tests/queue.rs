//! What becomes of files and recorded calls on their way into the library, also when something goes wrong on that
//! way. Stand-ins take the place of ffmpeg and Whisper: `crates/echo-stand-in` says how they are steered.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use echo_core::library::new_recording_dir;
use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::recording::{MIC, SYSTEM};
use echo_core::tools::Tools;
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Entry, Library, Note, Recording, Segment, Speaker, Summary};

mod common;
use common::raw_track;

/// How long anything may take on a slow computer before a test gives up.
const PATIENCE: Duration = Duration::from_secs(60);

struct Desk {
    dir: tempfile::TempDir,
    library: Library,
    tools: Tools,
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Like the folders of a real user: Russian letters and a space.
        let programs = dir.path().join("Программы Echo");
        std::fs::create_dir(&programs).unwrap();
        let model = programs.join("model.bin");
        std::fs::write(&model, "").unwrap();
        let tools = Tools {
            ffmpeg: Some(echo_stand_in::place(&programs, "ffmpeg")),
            whisper: Some(echo_stand_in::place(&programs, "whisper-cli")),
            model: Some(model),
            ..Tools::default()
        };
        let library = Library::open(dir.path().join("Мои записи")).unwrap();
        Self { dir, library, tools }
    }

    /// A file next to the stand-ins: they look for some, and write others.
    fn beside(&self, name: &str) -> PathBuf {
        self.dir.path().join("Программы Echo").join(name)
    }

    fn put(&self, name: &str) {
        std::fs::write(self.beside(name), "").unwrap();
    }

    fn take(&self, name: &str) {
        std::fs::remove_file(self.beside(name)).unwrap();
    }

    /// What Whisper will hear, one result for each of its runs.
    fn whisper_hears(&self, results: &[&str]) {
        std::fs::write(self.beside("whisper-says"), results.join("\n")).unwrap();
    }

    /// The arguments of every run of a stand-in so far.
    fn runs(&self, program: &str) -> Vec<Vec<String>> {
        let notes = std::fs::read_to_string(self.beside(&format!("{program}-runs"))).unwrap_or_default();
        notes.lines().map(|run| run.split('\t').map(str::to_owned).collect()).collect()
    }

    /// A file that somebody drops into Echo.
    fn media(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join("Мои файлы");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(name);
        std::fs::write(&file, "the sound of a lecture").unwrap();
        file
    }

    /// A call that has just ended, with the text that was written down on the way.
    fn call(&self, name: &str, tracks: &[&str]) -> Recording {
        let words = Segment {
            id: "live".into(),
            start_time: 0.0,
            end_time: 1.0,
            text: "Примерный текст".into(),
            speaker: Some(Speaker::Others),
        };
        let dir = new_recording_dir(&self.library, name).unwrap();
        let call = Recording { segments: vec![words], duration: Some(3.0), ..Recording::new(dir, name) };
        for track in tracks {
            std::fs::write(call.dir.join(format!("{track}.wav")), raw_track()).unwrap();
        }
        call.save_note().unwrap();
        call
    }

    fn job(&self, id: &str, source: Source, options: Options, cancel: Cancel) -> Job {
        Job { id: id.into(), source, options, tools: self.tools.clone(), library: self.library.clone(), cancel }
    }

    /// Works on one thing until the end, and returns everything that was reported on the way.
    fn work_with(&self, source: Source, options: Options, cancel: Cancel) -> Vec<Event> {
        let queue = Queue::new(|| {});
        queue.add(self.job("job", source, options, cancel));
        let events = until_the_end(&queue, "job");
        // The job lets go of its call a moment after its last report.
        wait_for("the queue to rest", || !queue.is_busy());
        events
    }

    fn work(&self, source: Source) -> Vec<Event> {
        self.work_with(source, Options::default(), Cancel::default())
    }

    /// Calls that wait to be finished, as the next start of Echo finds them.
    fn unfinished(&self) -> Vec<Recording> {
        Recording::unfinished(&self.library)
    }

    /// The one call that waits to be finished. The job that has given it up may need a moment to let go of it.
    fn found_at_the_next_start(&self) -> Recording {
        let mut found = Vec::new();
        wait_for("the call to be found", || {
            found = self.unfinished();
            !found.is_empty()
        });
        assert_eq!(found.len(), 1);
        found.remove(0)
    }

    /// The readable copies in a folder of the library.
    fn copies(&self, folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".txt") || name.ends_with(".md"))
            .collect();
        names.sort();
        names
    }
}

fn is_the_end(event: &Event) -> bool {
    matches!(event, Event::Done(_) | Event::Failed(_) | Event::Cancelled)
}

/// Everything that is reported about one job, up to its end. Meanwhile a call that has just ended may be written down:
/// that waits for nobody.
fn until_the_end(queue: &Queue, id: &str) -> Vec<Event> {
    let mut events = Vec::new();
    loop {
        let (job, event) = queue.events.recv_timeout(PATIENCE).expect("the job comes to an end");
        if job != id && matches!(event, Event::Written(_)) {
            continue;
        }
        assert_eq!(job, id, "jobs are worked on one after the other: {event:?}");
        let ended = is_the_end(&event);
        events.push(event);
        if ended {
            return events;
        }
    }
}

fn wait_for(what: &str, mut is_there: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_there() {
        assert!(start.elapsed() < PATIENCE, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn done(events: &[Event]) -> &Entry {
    match events.last() {
        Some(Event::Done(entry)) => entry,
        _ => panic!("the job did not end well: {events:?}"),
    }
}

fn failure(events: &[Event]) -> &str {
    match events.last() {
        Some(Event::Failed(message)) => message,
        _ => panic!("the job did not fail: {events:?}"),
    }
}

/// The argument that follows `flag` in a run of a stand-in.
fn after<'a>(run: &'a [String], flag: &str) -> Option<&'a str> {
    let at = run.iter().position(|argument| argument == flag)?;
    run.get(at + 1).map(String::as_str)
}

fn has(dir: &Path, names: &[&str]) -> bool {
    names.iter().all(|name| dir.join(name).exists())
}

fn texts(entry: &Entry) -> Vec<(Option<Speaker>, f64, &str)> {
    entry.segments.iter().map(|segment| (segment.speaker, segment.start_time, segment.text.as_str())).collect()
}

// Files

#[test]
fn a_file_becomes_an_entry_with_its_text_next_to_the_library() {
    let desk = Desk::new();
    let file = desk.media("Лекция №1.MP3");
    let events = desk.work(Source::File(file.clone()));
    let entry = done(&events);

    assert!(matches!(events[0], Event::Started), "{events:?}");
    assert!(events.iter().any(|event| matches!(event, Event::Language(language) if language == "Russian")));
    assert!(events.iter().any(|event| matches!(event, Event::Fraction { fraction, .. } if *fraction == 0.5)));
    assert!(events.iter().any(|event| matches!(event, Event::Segments(heard) if heard[0].text == "Точный текст")));

    assert_eq!((entry.file_name.as_str(), entry.file_extension.as_deref()), ("Лекция №1.MP3", Some("mp3")));
    assert_eq!(entry.source_file_path.as_deref(), file.to_str());
    assert_eq!(texts(entry), [(None, 0.0, "Точный текст")]);
    assert_eq!(entry.detected_language.as_deref(), Some("Russian"));
    assert_eq!((entry.audio_duration, entry.word_count, entry.character_count), (Some(3.0), Some(2), Some(11)));
    assert!(entry.transcription_duration.is_some() && entry.kind.is_none() && entry.folder_id.is_none());
    assert_eq!(desk.library.entries(), std::slice::from_ref(entry), "what was reported is what is stored");

    let copy = desk.library.root().join("Лекция №1_transcript.txt");
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "[00:00] Точный текст");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "the sound of a lecture", "the file belongs to the user");

    // Whisper worked in a folder of its own, and that folder is gone.
    let whisper = &desk.runs("whisper")[0];
    let scratch = Path::new(after(whisper, "-f").unwrap()).parent().unwrap().to_owned();
    assert!(scratch.starts_with(std::env::temp_dir()) && !scratch.exists(), "{}", scratch.display());
}

/// A Mac hands out file names with "й" and "ё" in two pieces each. In the library the name is whole, so that it is
/// found by a search and looks the same on Windows.
#[test]
fn a_name_that_the_finder_has_taken_apart_is_put_together_again() {
    let desk = Desk::new();
    let apart = "Интервью с Матвеем о ёлке.m4a".replace('й', "и\u{306}").replace('ё', "е\u{308}");
    assert_ne!(apart, "Интервью с Матвеем о ёлке.m4a");
    let file = desk.media(&apart);
    let events = desk.work(Source::File(file.clone()));
    let entry = done(&events);
    assert_eq!(entry.file_name, "Интервью с Матвеем о ёлке.m4a");
    assert_eq!(entry.source_file_path.as_deref(), file.to_str(), "the file itself is found where it is");
    assert!(desk.library.root().join("Интервью с Матвеем о ёлке_transcript.txt").is_file());
}

#[test]
fn the_choices_of_the_user_reach_whisper() {
    let mut desk = Desk::new();
    let file = desk.media("talk.m4a");
    let as_it_comes = Options { language: None, use_gpu: true };
    desk.work_with(Source::File(file.clone()), as_it_comes, Cancel::default());
    let speech = desk.beside("speech.bin");
    std::fs::write(&speech, "").unwrap();
    desk.tools.vad = Some(speech.clone());
    let chosen = Options { language: Some("de".into()), use_gpu: false };
    desk.work_with(Source::File(file), chosen, Cancel::default());

    let runs = desk.runs("whisper");
    let [as_it_comes, chosen] = &runs[..] else { panic!("{runs:?}") };
    assert_eq!(after(as_it_comes, "-l"), Some("auto"));
    assert!(!as_it_comes.contains(&"-ng".to_owned()), "{as_it_comes:?}");
    assert!(!as_it_comes.contains(&"--vad".to_owned()), "without its model the search for speech is left out");
    assert_eq!(after(chosen, "-l"), Some("de"));
    assert!(chosen.contains(&"-ng".to_owned()), "{chosen:?}");
    assert_eq!(after(chosen, "-vm"), speech.to_str());
    assert_eq!(after(chosen, "-m"), desk.tools.model.as_deref().and_then(Path::to_str));
}

/// Whisper invents phrases when there is nothing to hear.
#[test]
fn silence_is_not_given_to_whisper() {
    let desk = Desk::new();
    desk.put("quiet");
    let events = desk.work(Source::File(desk.media("Тишина.m4a")));
    let entry = done(&events);
    assert!(entry.segments.is_empty() && entry.word_count == Some(0));
    assert!(desk.runs("whisper").is_empty());
    assert_eq!(std::fs::read_to_string(desk.library.root().join("Тишина_transcript.txt")).unwrap(), "");
}

#[test]
fn a_file_that_cannot_be_read_leaves_nothing_in_the_library() {
    let desk = Desk::new();
    let gone = desk.dir.path().join("Мои файлы").join("Нет такого.mp3");
    let message = failure(&desk.work(Source::File(gone))).to_owned();
    assert!(message.contains("cannot read the sound of") && message.contains("Нет такого.mp3"), "{message}");
    assert!(message.contains("No such file or directory"), "what the program said is part of the message: {message}");

    let empty = desk.media("Пусто.mp3");
    std::fs::write(&empty, "").unwrap();
    assert!(failure(&desk.work(Source::File(empty))).contains("Invalid data"));

    let file = desk.media("talk.mp3");
    desk.put("no-result");
    assert!(failure(&desk.work(Source::File(file.clone()))).contains("Whisper produced no result"));
    desk.take("no-result");

    desk.whisper_hears(&["this is not what Whisper writes"]);
    failure(&desk.work(Source::File(file.clone())));

    desk.put("whisper-fails");
    let with_card = Options { use_gpu: true, ..Options::default() };
    let message = failure(&desk.work_with(Source::File(file), with_card, Cancel::default())).to_owned();
    assert!(message.contains("Whisper could not process this recording") && message.ends_with("\n100"), "{message}");
    let runs = desk.runs("whisper");
    assert!(!runs[runs.len() - 2].contains(&"-ng".to_owned()) && runs[runs.len() - 1].contains(&"-ng".to_owned()));

    assert!(desk.library.entries().is_empty());
    assert!(desk.copies(desk.library.root()).is_empty());
}

#[test]
fn a_video_gets_a_picture_and_can_do_without_one() {
    let desk = Desk::new();
    let with = done(&desk.work(Source::File(desk.media("Вебинар.MP4")))).clone();
    assert!(with.is_video() && desk.library.thumbnail_path(&with.id).is_file());

    desk.put("no-picture");
    let without = done(&desk.work(Source::File(desk.media("Запись экрана.mov")))).clone();
    assert!(without.is_video() && !desk.library.thumbnail_path(&without.id).exists());
    let sound_only = done(&desk.work(Source::File(desk.media("Голос.m4a")))).clone();
    assert!(!sound_only.is_video() && !desk.library.thumbnail_path(&sound_only.id).exists());
    assert_eq!(desk.library.entries().len(), 3);
}

/// A folder holds names of up to 255 letters. The name of the text copy is longer than the name of the file.
#[test]
fn a_file_with_a_very_long_name_gets_into_the_library() {
    let desk = Desk::new();
    let name = format!("{}.mp3", "Лекция ".repeat(35).trim_end());
    assert_eq!(name.chars().count(), 248);
    let entry = done(&desk.work(Source::File(desk.media(&name)))).clone();
    assert_eq!(entry.file_name, name);
    let copies = desk.copies(desk.library.root());
    assert!(matches!(&copies[..], [copy] if copy.starts_with("Лекция Лекция") && copy.ends_with("_transcript.txt")));
    assert_eq!(copies[0].encode_utf16().count(), 255, "as much of the name as fits");

    // Even longer, by hand. The copy moves along, and nothing is left behind when the entry goes.
    desk.library.rename(&entry.id, &format!("{}.mp3", "Очень длинное имя ".repeat(30))).unwrap();
    let copies = desk.copies(desk.library.root());
    assert!(matches!(&copies[..], [copy] if copy.starts_with("Очень длинное") && copy.ends_with("_transcript.txt")));
    assert!(copies[0].encode_utf16().count() <= 255);
    desk.library.delete(&entry.id).unwrap();
    assert!(desk.copies(desk.library.root()).is_empty());
}

// Stopping

#[test]
fn stopping_a_job_ends_its_program_and_the_next_job_begins() {
    let desk = Desk::new();
    desk.put("whisper-waits");
    let queue = Queue::new(|| {});
    assert!(!queue.is_busy());
    let cancel = Cancel::default();
    queue.add(desk.job("first", Source::File(desk.media("Первый.mp3")), Options::default(), cancel.clone()));
    queue.add(desk.job("second", Source::File(desk.media("Второй.mp3")), Options::default(), Cancel::default()));
    wait_for("Whisper to begin", || desk.runs("whisper").len() == 1);
    assert!(queue.is_busy());

    let asked = Instant::now();
    cancel.cancel();
    let events = until_the_end(&queue, "first");
    assert!(matches!(events.last(), Some(Event::Cancelled)), "{events:?}");
    assert!(asked.elapsed() < Duration::from_secs(10), "stopping took {:?}", asked.elapsed());
    let scratch = Path::new(after(&desk.runs("whisper")[0], "-f").unwrap()).parent().unwrap().to_owned();
    assert!(!scratch.exists(), "nothing of a stopped job is left in {}", scratch.display());

    // The second job has been waiting for its turn.
    wait_for("Whisper to begin again", || desk.runs("whisper").len() == 2);
    desk.take("whisper-waits");
    let entry = done(&until_the_end(&queue, "second")).clone();
    assert_eq!(desk.library.entries(), [entry]);
    wait_for("the queue to rest", || !queue.is_busy());
    // A program that had only been left alone would have come to its end by now, too.
    assert_eq!(std::fs::read_to_string(desk.beside("whisper-ends")).unwrap().lines().count(), 1);
}

#[test]
fn a_job_that_was_stopped_while_it_waited_never_starts() {
    let desk = Desk::new();
    let cancel = Cancel::default();
    cancel.cancel();
    let events = desk.work_with(Source::File(desk.media("talk.mp3")), Options::default(), cancel);
    assert!(matches!(&events[..], [Event::Started, Event::Cancelled]), "{events:?}");
    assert!(desk.runs("ffmpeg").is_empty() && desk.library.entries().is_empty());
}

// Calls

#[test]
fn a_call_is_written_down_from_both_sides() {
    let desk = Desk::new();
    let project = desk.library.create_folder("Пекарня", None).unwrap();
    let hint = Note {
        question: "Когда релиз?".into(), answer: "В пятницу".into(), at: Some(0.5), model: None
    };
    let call = Recording {
        folder_id: Some(project.id.clone()),
        notes: vec![hint.clone()],
        ..desk.call("Созвон с Мариной", &[MIC, SYSTEM])
    };
    call.save_note().unwrap();
    let dir = call.dir.clone();
    // The others are heard first, then the microphone.
    desk.whisper_hears(&[
        r#"{"result": {"language": "ru"}, "transcription": [
            {"offsets": {"from": 0, "to": 1500}, "text": " Всем привет, начнём?"},
            {"offsets": {"from": 5000, "to": 6500}, "text": " Отлично, показывай."}]}"#
            .replace('\n', " ")
            .as_str(),
        r#"{"transcription": [{"offsets": {"from": 2000, "to": 4000}, "text": " Привет, я готов."}]}"#,
    ]);
    let events = desk.work(Source::Call(call));
    let entry = done(&events);

    assert_eq!(
        texts(entry),
        [
            (Some(Speaker::Others), 0.0, "Всем привет, начнём?"),
            (Some(Speaker::Me), 2.0, "Привет, я готов."),
            (Some(Speaker::Others), 5.0, "Отлично, показывай."),
        ]
    );
    assert!(entry.is_meeting() && entry.file_name == "Созвон с Мариной.m4a");
    assert_eq!((entry.folder_id.as_ref(), &entry.notes), (Some(&project.id), &vec![hint]));
    assert_eq!((entry.audio_duration, entry.detected_language.as_deref()), (Some(3.0), Some("Russian")));
    assert_eq!(desk.library.entries(), std::slice::from_ref(entry));

    // The call was in the library before its exact text was there, with what had been written down on the way.
    let saved = events.iter().position(|event| matches!(event, Event::Saved(_))).unwrap();
    let Event::Saved(early) = &events[saved] else { unreachable!() };
    assert_eq!(
        (early.id.as_str(), texts(early)),
        (entry.id.as_str(), vec![(Some(Speaker::Others), 0.0, "Примерный текст")])
    );
    assert!(early.transcription_duration.is_none());
    let fractions: Vec<f32> = events
        .iter()
        .filter_map(|event| match event {
            Event::Fraction { fraction, .. } => Some(*fraction),
            _ => None,
        })
        .collect();
    assert_eq!(fractions, [0.25, 0.75], "each side is half of the work");

    // One file to listen to, both sides kept apart and small, and nothing raw.
    let mix = &desk.runs("ffmpeg")[0];
    assert!(
        mix.last().unwrap().ends_with("mix.part.m4a") && mix.iter().any(|a| a.starts_with("amix=inputs=2")),
        "half a file is never found under the name of the whole one"
    );
    assert!(has(&dir, &["Созвон с Мариной.m4a", "mic.m4a", "system.m4a"]) && !has(&dir, &["mix.part.m4a"]));
    assert!(!has(&dir, &["mic.wav"]) && !has(&dir, &["system.wav"]) && !has(&dir, &["recording.json"]));
    assert_eq!(desk.library.media_path(entry), Some(dir.join("Созвон с Мариной.m4a")));
    assert!(desk.unfinished().is_empty());
    let copy = desk.library.root().join("Пекарня").join("Созвон с Мариной_transcript.txt");
    assert_eq!(
        std::fs::read_to_string(copy).unwrap(),
        "[00:00] Всем привет, начнём?\n[00:02] Привет, я готов.\n[00:05] Отлично, показывай."
    );
}

#[test]
fn a_call_without_a_microphone_has_one_side() {
    let desk = Desk::new();
    let call = desk.call("Вебинар", &[SYSTEM]);
    let dir = call.dir.clone();
    let events = desk.work(Source::Call(call));
    assert_eq!(texts(done(&events)), [(Some(Speaker::Others), 0.0, "Точный текст")]);
    let mix = &desk.runs("ffmpeg")[0];
    assert!(!mix.contains(&"-filter_complex".to_owned()), "one track needs no mixing: {mix:?}");
    assert!(has(&dir, &["Вебинар.m4a", "system.m4a"]) && !has(&dir, &["system.wav"]));
}

#[test]
fn a_full_disk_does_not_cost_the_text_and_the_rest_is_done_later() {
    let desk = Desk::new();
    let call = desk.call("Созвон", &[SYSTEM]);
    let dir = call.dir.clone();
    desk.put("full-disk");
    let entry = done(&desk.work(Source::Call(call))).clone();
    assert_eq!(desk.library.entry(&entry.id).unwrap().segments[0].text, "Точный текст");
    assert!(has(&dir, &["system.wav", "recording.json"]), "the only copy of the sound stays");

    // The next start finds the call. The user has renamed it, and there is space again.
    desk.take("full-disk");
    desk.library.rename(&entry.id, "Решили всё.m4a").unwrap();
    done(&desk.work(Source::Call(desk.found_at_the_next_start())));
    let entries = desk.library.entries();
    assert_eq!((entries.len(), entries[0].file_name.as_str()), (1, "Решили всё.m4a"));
    assert_eq!(desk.runs("whisper").len(), 1, "the exact text was there already");
    assert!(has(&dir, &["system.m4a", "Созвон.m4a"]) && !has(&dir, &["system.wav"]) && !has(&dir, &["recording.json"]));
    assert!(desk.unfinished().is_empty());
}

/// The text of a call is there when it ends. An hour of sound takes a quarter of a minute to put together, and a long
/// file that was dropped before takes much more: nobody waits for either to read the call or to have it summed up.
#[test]
fn a_call_is_in_the_library_at_once_while_another_file_is_still_being_transcribed() {
    let desk = Desk::new();
    desk.put("whisper-waits");
    let queue = Queue::new(|| {});
    queue.add(desk.job("file", Source::File(desk.media("Лекция.mp3")), Options::default(), Cancel::default()));
    wait_for("Whisper to begin", || desk.runs("whisper").len() == 1);
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    queue.add(desk.job("call", Source::Call(call), Options::default(), Cancel::default()));

    let written = loop {
        match queue.events.recv_timeout(PATIENCE).unwrap() {
            (id, Event::Written(entry)) => {
                assert_eq!(id, "call");
                break entry;
            }
            (_, event) => assert!(!is_the_end(&event), "{event:?}"),
        }
    };
    assert_eq!(texts(&written), [(Some(Speaker::Others), 0.0, "Примерный текст")]);
    assert_eq!(desk.library.entries(), [*written.clone()], "with its text, while the file is still being worked on");
    assert!(desk.library.media_path(&written).is_none() && has(&dir, &["mic.wav", "system.wav"]), "the sound follows");

    // Meanwhile it is summed up and gets a better name. Neither is lost when its turn comes.
    let summary =
        Summary { text: "Договорились".into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    desk.library.set_summary(&written.id, summary.clone()).unwrap();
    desk.library.rename(&written.id, "Решили всё.m4a").unwrap();
    desk.take("whisper-waits");
    until_the_end(&queue, "file");
    let events = until_the_end(&queue, "call");
    let Some(Event::Saved(saved)) = events.iter().find(|event| matches!(event, Event::Saved(_))) else {
        panic!("{events:?}")
    };
    let entry = done(&events);
    for entry in [saved, entry] {
        assert_eq!((entry.id.as_str(), entry.file_name.as_str()), (written.id.as_str(), "Решили всё.m4a"));
        assert_eq!(entry.summary.as_ref(), Some(&summary));
    }
    assert_eq!(desk.library.entries().len(), 2, "the file and the call, once each");
    assert!(desk.library.media_path(entry).is_some());
}

/// The sound of an hour takes a while to put together, and a summary may be ready before that.
#[test]
fn a_summary_that_is_ready_before_the_sound_is_still_there_when_the_sound_comes() {
    let desk = Desk::new();
    desk.put("ffmpeg-waits");
    let queue = Queue::new(|| {});
    queue.add(desk.job("call", Source::Call(desk.call("Созвон", &[SYSTEM])), Options::default(), Cancel::default()));
    wait_for("ffmpeg to begin", || desk.runs("ffmpeg").len() == 1);
    let call = desk.library.entries().remove(0);
    let summary =
        Summary { text: "Договорились".into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    desk.library.set_summary(&call.id, summary.clone()).unwrap();
    desk.take("ffmpeg-waits");
    let events = until_the_end(&queue, "call");
    let saved = events.iter().find_map(|event| match event {
        Event::Saved(entry) => Some(entry.summary.clone()),
        _ => None,
    });
    assert_eq!(saved, Some(Some(summary.clone())), "whoever is told that the sound is there is told all of it");
    assert_eq!(done(&events).summary, Some(summary));
}

#[test]
fn a_call_that_is_deleted_while_it_waits_for_its_turn_does_not_come_back() {
    let desk = Desk::new();
    desk.put("whisper-waits");
    let queue = Queue::new(|| {});
    queue.add(desk.job("file", Source::File(desk.media("Лекция.mp3")), Options::default(), Cancel::default()));
    wait_for("Whisper to begin", || desk.runs("whisper").len() == 1);
    queue.add(desk.job("call", Source::Call(desk.call("Созвон", &[SYSTEM])), Options::default(), Cancel::default()));
    wait_for("the call", || !desk.library.entries().is_empty());
    let call = desk.library.entries()[0].id.clone();
    desk.library.delete(&call).unwrap();
    desk.take("whisper-waits");
    until_the_end(&queue, "file");
    let events = until_the_end(&queue, "call");
    assert!(matches!(events.last(), Some(Event::Cancelled)), "{events:?}");
    wait_for("the queue to rest", || !queue.is_busy());
    drop(queue);
    let left: Vec<String> = desk.library.entries().into_iter().map(|entry| entry.file_name).collect();
    assert_eq!(left, ["Лекция.mp3"]);
    assert!(desk.unfinished().is_empty());
}

/// Its text is in the library at once. What is missing is the sound, and everything that it is made of waits.
#[test]
fn a_call_that_cannot_be_mixed_is_finished_at_the_next_start() {
    let desk = Desk::new();
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    desk.put("no-space");
    assert!(failure(&desk.work(Source::Call(call))).contains("cannot mix the recording"));
    let first = desk.library.entries();
    assert_eq!((first.len(), texts(&first[0])), (1, vec![(Some(Speaker::Others), 0.0, "Примерный текст")]));
    assert!(desk.library.media_path(&first[0]).is_none());
    assert!(has(&dir, &["mic.wav", "system.wav", "recording.json"]), "everything waits for the next try");

    assert!(desk.runs("whisper").is_empty());

    desk.take("no-space");
    let entry = done(&desk.work(Source::Call(desk.found_at_the_next_start()))).clone();
    assert_eq!(texts(&entry).len(), 2, "both sides: {:?}", texts(&entry));
    assert_eq!(entry.id, first[0].id, "the same call, and not a second one");
    assert_eq!(desk.library.entries(), [entry]);
    assert!(has(&dir, &["mic.m4a", "system.m4a", "Созвон.m4a"]) && desk.unfinished().is_empty());
}

/// Echo is closed while ffmpeg mixes a call. Left alone, ffmpeg would go on writing after Echo is gone, into the
/// very file that the next start begins anew.
#[test]
fn closing_echo_ends_the_program_that_mixes_a_call_and_the_next_start_finishes_it() {
    let desk = Desk::new();
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    desk.put("ffmpeg-waits");
    let queue = Queue::new(|| {});
    queue.add(desk.job("call", Source::Call(call), Options::default(), Cancel::default()));
    queue.add(desk.job("file", Source::File(desk.media("Лекция.mp3")), Options::default(), Cancel::default()));
    wait_for("ffmpeg to begin", || desk.runs("ffmpeg").len() == 1);

    let asked = Instant::now();
    queue.end();
    wait_for("the queue to rest", || !queue.is_busy());
    assert!(asked.elapsed() < Duration::from_secs(10), "ending took {:?}", asked.elapsed());
    assert_eq!(desk.runs("ffmpeg").len(), 1, "and nothing else was begun");
    assert_eq!(desk.library.entries().len(), 1, "the call with its text, and nothing of the file");
    assert!(has(&dir, &["mic.wav", "system.wav", "recording.json"]), "everything waits for the next start");
    drop(queue);

    desk.take("ffmpeg-waits");
    let entry = done(&desk.work(Source::Call(desk.found_at_the_next_start()))).clone();
    assert_eq!(desk.library.entries(), [entry]);
    assert!(has(&dir, &["mic.m4a", "system.m4a", "Созвон.m4a"]));
}

#[test]
fn a_call_that_was_stopped_while_it_waited_is_not_lost() {
    let desk = Desk::new();
    let cancel = Cancel::default();
    cancel.cancel();
    let events = desk.work_with(Source::Call(desk.call("Созвон", &[SYSTEM])), Options::default(), cancel);
    assert!(matches!(events.last(), Some(Event::Cancelled)), "{events:?}");
    let entries = desk.library.entries();
    assert_eq!((entries.len(), entries[0].segments[0].text.as_str()), (1, "Примерный текст"));
    assert_eq!((entries[0].audio_duration, desk.runs("whisper").len()), (Some(3.0), 0));
    assert!(desk.library.media_path(&entries[0]).is_some());
    assert!(desk.unfinished().is_empty());
}

#[test]
fn a_call_whose_text_was_stopped_half_way_keeps_its_sound_and_its_first_text() {
    let desk = Desk::new();
    desk.put("whisper-waits");
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    let queue = Queue::new(|| {});
    let cancel = Cancel::default();
    queue.add(desk.job("call", Source::Call(call), Options::default(), cancel.clone()));
    wait_for("Whisper to begin", || desk.runs("whisper").len() == 1);
    cancel.cancel();
    let events = until_the_end(&queue, "call");
    assert!(matches!(events.last(), Some(Event::Cancelled)), "{events:?}");

    let entries = desk.library.entries();
    assert_eq!((entries.len(), texts(&entries[0])), (1, vec![(Some(Speaker::Others), 0.0, "Примерный текст")]));
    assert!(entries[0].transcription_duration.is_none(), "the exact text can still be asked for");
    assert!(has(&dir, &["Созвон.m4a", "mic.m4a", "system.m4a"]) && !has(&dir, &["recording.json"]));

    // Asked for again, from the entry: the packed tracks are enough.
    desk.take("whisper-waits");
    queue.add(desk.job("again", Source::Entry(Box::new(entries[0].clone())), Options::default(), Cancel::default()));
    let again = done(&until_the_end(&queue, "again")).clone();
    assert_eq!(again.id, entries[0].id);
    let speakers: Vec<_> = again.segments.iter().map(|segment| segment.speaker).collect();
    assert_eq!(speakers, [Some(Speaker::Me), Some(Speaker::Others)], "{:?}", texts(&again));
    assert!(again.transcription_duration.is_some());
}

/// The recording comes first: Whisper may fail in any way it likes.
#[test]
fn a_call_that_whisper_cannot_read_is_in_the_library_all_the_same() {
    let desk = Desk::new();
    desk.put("whisper-fails");
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    let events = desk.work(Source::Call(call));
    assert!(failure(&events).contains("Whisper could not process this recording"));
    assert!(events.iter().any(|event| matches!(event, Event::Saved(_))), "{events:?}");

    let entries = desk.library.entries();
    assert_eq!((entries.len(), texts(&entries[0])), (1, vec![(Some(Speaker::Others), 0.0, "Примерный текст")]));
    assert!(entries[0].transcription_duration.is_none());
    assert_eq!(desk.library.media_path(&entries[0]), Some(dir.join("Созвон.m4a")));
    assert!(has(&dir, &["mic.m4a", "system.m4a"]) && !has(&dir, &["mic.wav"]) && !has(&dir, &["system.wav"]));
    assert!(desk.unfinished().is_empty(), "the next start does not fail in the same way again");
}

/// Echo went down while Whisper worked. The call is in the library already, and the user has given it a name.
#[test]
fn a_call_that_was_interrupted_while_its_text_was_made_is_not_stored_twice() {
    let desk = Desk::new();
    let call = desk.call("Созвон", &[MIC, SYSTEM]);
    let dir = call.dir.clone();
    let entry = call.entry();
    desk.library.add(&entry).unwrap();
    std::fs::write(call.mix_path(), "half of the sound").unwrap();
    drop(call);
    desk.library.rename(&entry.id, "Важный разговор.m4a").unwrap();

    let again = done(&desk.work(Source::Call(desk.found_at_the_next_start()))).clone();
    assert_eq!((again.id.as_str(), again.file_name.as_str()), (entry.id.as_str(), "Важный разговор.m4a"));
    assert_eq!(texts(&again).len(), 2, "the exact text of both sides: {:?}", texts(&again));
    assert_eq!(desk.library.entries(), [again]);
    assert_eq!(std::fs::read_to_string(dir.join("Созвон.m4a")).unwrap(), "sound", "the file to listen to is whole");
    assert!(has(&dir, &["mic.m4a", "system.m4a"]) && desk.unfinished().is_empty());
}

/// The computer went down in the first moment of a call: one track has not even its beginning.
#[test]
fn a_track_that_cannot_be_read_does_not_cost_the_other_one() {
    let desk = Desk::new();
    let call = desk.call("Созвон", &[SYSTEM]);
    let dir = call.dir.clone();
    std::fs::write(dir.join("mic.wav"), "").unwrap();
    let events = desk.work(Source::Call(call));
    assert_eq!(texts(done(&events)), [(Some(Speaker::Others), 0.0, "Точный текст")]);
    assert!(has(&dir, &["Созвон.m4a", "system.m4a"]) && !has(&dir, &["system.wav"]));
    assert!(desk.unfinished().is_empty(), "the call is finished, and the next start has nothing to repeat");

    // Nothing was recorded at all. There is no call to finish, at this start or at any later one.
    let nothing = desk.call("Пусто", &[]);
    std::fs::write(nothing.dir.join("mic.wav"), "").unwrap();
    std::fs::write(nothing.dir.join("system.wav"), [0u8; 4096]).unwrap();
    drop(nothing);
    assert!(desk.unfinished().is_empty());
    assert_eq!(desk.library.entries().len(), 1);
}

#[test]
fn a_call_that_is_deleted_while_its_text_is_made_does_not_come_back() {
    let desk = Desk::new();
    desk.put("whisper-waits");
    let queue = Queue::new(|| {});
    queue.add(desk.job("call", Source::Call(desk.call("Созвон", &[SYSTEM])), Options::default(), Cancel::default()));
    let saved = loop {
        match queue.events.recv_timeout(PATIENCE).unwrap().1 {
            Event::Saved(entry) => break entry,
            event => assert!(!is_the_end(&event), "{event:?}"),
        }
    };
    wait_for("Whisper to begin", || desk.runs("whisper").len() == 1);
    desk.library.delete(&saved.id).unwrap();
    desk.take("whisper-waits");
    until_the_end(&queue, "call");
    wait_for("the queue to rest", || !queue.is_busy());
    drop(queue);
    assert!(desk.library.entries().is_empty());
    assert!(desk.unfinished().is_empty());
}

/// Nobody gives a call such names today. Whoever does later must not lose a call to a slash.
#[test]
fn a_call_may_have_any_name() {
    let desk = Desk::new();
    let long = "Очень длинное название созвона ".repeat(12);
    let names = ["Клиент: итоги 23/12?", "CON", "nul.txt", "", " . ", "Созвон 🎧 с Мариной.", "a\\b|c*", long.as_str()];
    for name in names {
        let call = desk.call(name, &[SYSTEM]);
        let dir = call.dir.clone();
        assert_eq!(dir.parent(), Some(desk.library.recordings_dir().as_path()), "{name:?}");
        let folder = dir.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(!folder.is_empty() && !folder.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']), "{folder:?}");
        assert!(
            !folder.ends_with(['.', ' ']) && !folder.starts_with(' ') && folder.chars().count() <= 100,
            "{folder:?}"
        );
        let device = folder.split('.').next().unwrap().to_uppercase();
        assert!(!["CON", "NUL"].contains(&device.as_str()), "Windows keeps the name {folder:?} for itself");

        let entry = done(&desk.work(Source::Call(call))).clone();
        let sound = desk.library.media_path(&entry).unwrap_or_else(|| panic!("no sound for {name:?}"));
        assert_eq!(sound.parent(), Some(dir.as_path()), "{name:?}");
        assert_eq!(desk.library.entry_of(&dir).map(|found| found.id), Some(entry.id.clone()), "{name:?}");
        desk.library.delete(&entry.id).unwrap();
        assert!(!dir.exists(), "{name:?}");
    }
    assert!(desk.library.entries().is_empty() && desk.unfinished().is_empty());
}

// Making the text again

#[test]
fn the_text_is_made_again_and_what_the_user_changed_stays() {
    let desk = Desk::new();
    let file = desk.media("talk.mp3");
    let first = done(&desk.work(Source::File(file.clone()))).clone();

    let work = desk.library.create_folder("Работа", None).unwrap();
    let tag = desk.library.create_tag("важное", "#ff0000").unwrap();
    let note = Note { question: "О чём это?".into(), answer: "О релизе".into(), at: None, model: None };
    desk.library.rename(&first.id, "Итоги.mp3").unwrap();
    desk.library.move_to_folder(&first.id, Some(&work.id)).unwrap();
    desk.library.set_tags(&first.id, vec![tag.id.clone()]).unwrap();
    desk.library.add_note(&first.id, note.clone()).unwrap();

    // The window still holds the entry as it was before all that.
    desk.whisper_hears(&[
        r#"{"transcription": [{"offsets": {"from": 500, "to": 900}, "text": " Теперь без ошибок"}]}"#,
    ]);
    let again = done(&desk.work(Source::Entry(Box::new(first.clone())))).clone();
    assert_eq!((again.id.as_str(), texts(&again)), (first.id.as_str(), vec![(None, 0.5, "Теперь без ошибок")]));
    assert_eq!((again.file_name.as_str(), again.folder_id.as_ref()), ("Итоги.mp3", Some(&work.id)));
    assert_eq!((&again.tag_ids, &again.notes, again.word_count), (&vec![tag.id], &vec![note], Some(3)));
    assert_eq!(desk.library.entries(), std::slice::from_ref(&again));
    let folder = desk.library.root().join("Работа");
    assert_eq!(std::fs::read_to_string(folder.join("Итоги_transcript.txt")).unwrap(), "[00:00] Теперь без ошибок");
    assert!(desk.copies(desk.library.root()).is_empty(), "no second copy under the old name");

    // The file has been moved away since. The text that is there stays.
    std::fs::remove_file(&file).unwrap();
    assert!(failure(&desk.work(Source::Entry(Box::new(again.clone())))).contains("the media file is gone"));
    assert_eq!(desk.library.entries(), [again]);
}
