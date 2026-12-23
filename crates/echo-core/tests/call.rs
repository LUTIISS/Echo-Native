//! A whole call with the real programs. The Mac speaks both sides itself.
//!
//! Run it after every update of whisper.cpp: `cargo test -p echo-core --test call -- --ignored`. Version 1.8.4 mixed
//! up the times once silence was cut out, and the replies came out in the wrong order.

use std::path::Path;
use std::process::Command;

use echo_core::library::new_recording_dir;
use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::tools::Tools;
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Library, Recording, Speaker};

const TALK: [(Speaker, f64, &str); 5] = [
    (Speaker::Others, 1.0, "Всем привет, давайте начнём. Сегодня хочу решить, что мы берём в ближайший релиз."),
    (Speaker::Me, 7.6, "Привет. Я подготовил два варианта, первый ближе к текущему, второй смелее."),
    (Speaker::Others, 13.2, "Мне важно, чтобы это не замедлило загрузку, у нас и так тяжёлая страница."),
    (Speaker::Me, 19.1, "Картинки грузятся по одной, поэтому страница откроется даже быстрее, чем сейчас."),
    (Speaker::Others, 24.9, "Отлично. Тогда берём первый вариант, а второй проверим на маленькой группе."),
];

/// Puts the phrases of one track at their times. `bleed` is how loud the other side is in this track.
fn track(ffmpeg: &Path, phrases: &Path, speaker: Speaker, bleed: f64, output: &Path) {
    let mut run = Command::new(ffmpeg);
    run.args(["-v", "error"]);
    let mut filter = String::new();
    let mut count = 0;
    for (index, (who, start, _)) in TALK.iter().enumerate() {
        let volume = if *who == speaker { 1.0 } else { bleed };
        if volume > 0.0 {
            run.arg("-i").arg(phrases.join(format!("{index}.aiff")));
            filter += &format!("[{count}]volume={volume},adelay={}[a{count}];", (start * 1000.0) as u32);
            count += 1;
        }
    }
    let inputs: String = (0..count).map(|input| format!("[a{input}]")).collect();
    // The quiet minute at the end is where Whisper likes to thank people for subtitles.
    filter += &format!("{inputs}amix=inputs={count}:normalize=0,apad=whole_dur=60");
    run.args(["-filter_complex", &filter, "-ar", "48000", "-ac", "1"]).arg(output);
    assert!(run.status().unwrap().success());
}

#[test]
#[ignore = "needs a Mac with the Milena voice, ffmpeg, whisper-cli and a model"]
fn a_call_reads_like_the_conversation_it_was() {
    let tools = Tools::find();
    let dir = tempfile::tempdir().unwrap();
    for (index, (.., text)) in TALK.iter().enumerate() {
        let file = dir.path().join(format!("{index}.aiff"));
        assert!(
            Command::new("say")
                .args(["-v", "Milena", "-r", "190", "-o"])
                .arg(file)
                .arg(text)
                .status()
                .unwrap()
                .success()
        );
    }
    let library = Library::open(dir.path().join("library")).unwrap();
    let call = Recording::new(new_recording_dir(&library, "Созвон").unwrap(), "Созвон");
    call.save_note().unwrap();
    let ffmpeg = tools.ffmpeg.clone().unwrap();
    track(&ffmpeg, dir.path(), Speaker::Others, 0.0, &call.dir.join("system.wav"));
    // No headphones: the microphone hears the others as well.
    track(&ffmpeg, dir.path(), Speaker::Me, 0.18, &call.dir.join("mic.wav"));

    let queue = Queue::new(|| {});
    queue.add(Job {
        id: "call".into(),
        source: Source::Call(call.clone()),
        options: Options { language: None, use_gpu: true },
        tools,
        library: library.clone(),
        cancel: Cancel::default(),
    });
    let entry = queue
        .events
        .iter()
        .find_map(|(_, event)| match event {
            Event::Done(entry) => Some(entry),
            Event::Failed(message) => panic!("{message}"),
            _ => None,
        })
        .unwrap();

    for segment in &entry.segments {
        println!("{:5.1} {:?} {}", segment.start_time, segment.speaker.unwrap(), segment.text);
    }
    let mut turns = entry.segments.clone();
    turns.dedup_by(|next, previous| next.speaker == previous.speaker);
    let speakers: Vec<Speaker> = turns.iter().map(|turn| turn.speaker.unwrap()).collect();
    assert_eq!(speakers, TALK.map(|(speaker, ..)| speaker), "who spoke when");
    for (turn, (_, start, _)) in turns.iter().zip(TALK) {
        assert!((turn.start_time - start).abs() < 1.2, "{:?} should start at {start}", turn.text);
    }
    let text = entry.segments.iter().map(|segment| segment.text.as_str()).collect::<Vec<_>>().join(" ");
    assert!(text.contains("Мне важно"), "a phrase must not turn into its opposite: {text}");

    // The sound is packed, and nothing raw is left behind.
    assert!(call.mix_path().is_file() && call.track("mic").unwrap().extension().unwrap() == "m4a");
    assert!(Recording::unfinished(&library).is_empty());
}
