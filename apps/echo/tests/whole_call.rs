//! A call from the first word to the summary, with everything real except the people: the Mac speaks both sides, Whisper
//! writes it down, and Claude helps, sums it up and points at the moments that say how it went.
//! `cargo test -p echo --test whole_call -- --ignored --nocapture`

use std::process::Command;
use std::time::{Duration, Instant};

use echo::analysis::Reading;
use echo::study::{Finished, Material, Study};
use echo::talk::{Hint, Kind, Setup, State, Talk};
use echo_ai::{Service, chat::Connection};
use echo_capture::{Heard, Side};
use echo_core::live::Options;
use echo_core::tools::Tools;
use echo_core::{Library, Recording, Speaker};

const TALK: [(Side, f64, &str); 6] = [
    (Side::Call, 1.0, "Добрый день! Мы посмотрели ваше предложение, в целом всё нравится."),
    (Side::Microphone, 6.5, "Здравствуйте, рад слышать. Готов ответить на вопросы."),
    (Side::Call, 11.0, "А за сколько дней вы сделаете прототип?"),
    (Side::Microphone, 20.0, "Прототип сделаем за двенадцать рабочих дней, если начнём в понедельник."),
    (Side::Call, 26.0, "Хорошо. И сколько стоит поддержка после запуска?"),
    (Side::Microphone, 35.0, "Тридцать тысяч в месяц. Договор пришлю вам завтра до обеда."),
];
const RATE: usize = 48_000;
const LENGTH: usize = 41;

fn speak(tools: &Tools) -> [Vec<f32>; 2] {
    let dir = tempfile::tempdir().unwrap();
    let mut tracks = [vec![0.0f32; RATE * LENGTH], vec![0.0f32; RATE * LENGTH]];
    for (index, (side, start, text)) in TALK.iter().enumerate() {
        let (spoken, sound) = (dir.path().join(format!("{index}.aiff")), dir.path().join(format!("{index}.raw")));
        assert!(Command::new("say").args(["-v", "Milena", "-o"]).arg(&spoken).arg(text).status().unwrap().success());
        let mut convert = Command::new(tools.ffmpeg.as_ref().unwrap());
        convert.args(["-v", "error", "-i"]).arg(&spoken).args(["-f", "f32le", "-ac", "1", "-ar", "48000"]).arg(&sound);
        assert!(convert.status().unwrap().success());
        for (offset, sample) in std::fs::read(&sound).unwrap().as_chunks::<4>().0.iter().enumerate() {
            let at = (start * RATE as f64) as usize + offset;
            tracks[usize::from(*side == Side::Call)][at] = f32::from_le_bytes(*sample);
        }
    }
    tracks
}

#[test]
#[ignore = "needs a Mac with the Milena voice, the models, and Claude Code signed in. Uses a little of the subscription"]
fn from_the_first_word_to_the_summary() {
    let tools = Tools::find();
    let tracks = speak(&tools);
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path().join("Echo")).unwrap();
    let offer = dir.path().join("Предложение.txt");
    std::fs::write(
        &offer,
        "Приложение для пекарни «Колос». Прототип: 12 рабочих дней. Поддержка: 30 000 рублей в месяц.",
    )
    .unwrap();
    let folder = library.create_folder("Пекарня", None).unwrap();
    library.set_project(&folder.id, "Заказчик: Марина".into(), vec![offer]).unwrap();
    let project = library.metadata().folder(&folder.id).cloned();
    let connection = Connection::new(Service::Claude, None);

    let setup = Setup {
        options: Options { language: None, use_gpu: true },
        connection: Some(connection.clone()),
        library: library.clone(),
        project: project.clone(),
        earlier: Vec::new(),
    };
    let mut talk = Talk::start(&tools, setup, || {});
    let listener = talk.listener().unwrap();
    let start = Instant::now();
    // When the first words of every hint could be read, by the moment of the call that it belongs to.
    let mut first_words: Vec<(f64, f64)> = Vec::new();
    for piece in 0..LENGTH * 25 {
        for side in [Side::Microphone, Side::Call] {
            let track = &tracks[usize::from(side == Side::Call)];
            let samples = &track[piece * 1920..(piece + 1) * 1920];
            listener(Heard { side, samples, rate: RATE as u32, start: piece as f64 * 0.04 });
        }
        let next = start + Duration::from_millis(40 * (piece as u64 + 1));
        while Instant::now() < next {
            talk.update(start.elapsed(), true, true);
            for hint in talk.hints.iter().filter(|hint| hint.is_visible()) {
                if first_words.iter().all(|(at, _)| *at != hint.at) {
                    first_words.push((hint.at, start.elapsed().as_secs_f64()));
                }
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    drop(listener);
    for phrase in &talk.text.phrases {
        println!("{:5.1} {:?} {}", phrase.start_time, phrase.speaker.unwrap(), phrase.text);
    }
    let questions: Vec<f64> = talk
        .text
        .phrases
        .iter()
        .filter(|phrase| phrase.speaker == Some(Speaker::Others) && phrase.text.contains('?'))
        .map(|phrase| phrase.end_time)
        .collect();
    // Nobody presses the button. The questions are answered at once, and the model may notice something besides.
    let (answers, noticed): (Vec<&Hint>, Vec<&Hint>) =
        talk.hints.iter().partition(|hint| matches!(hint.kind, Kind::Heard(_)));
    for hint in noticed {
        println!("--- noticed at {:.0} s: {:?}\n{}", hint.at, hint.kind, hint.answer);
    }
    for (hint, asked) in answers.iter().zip(&questions) {
        let shown = first_words.iter().find(|(at, _)| *at == hint.at).unwrap().1;
        println!(
            "--- {:?}\n    the first words came {:.1} s after the question\n{}",
            hint.kind,
            shown - asked,
            hint.answer
        );
        assert_eq!(hint.state, State::Done);
        assert!(shown - asked < 4.0);
    }
    assert_eq!(answers.len(), 2);
    assert!(answers[0].answer.contains("12") || answers[0].answer.contains("двенадцат"));
    assert!(answers[1].answer.contains("30"));

    let (segments, notes) = talk.finish(Duration::from_secs(8));
    let recording = Recording {
        folder_id: Some(folder.id),
        segments,
        notes,
        ..Recording::new(dir.path().to_owned(), "Созвон с Мариной")
    };
    let entry = std::sync::Arc::new(recording.entry());
    let mut study = Study::default();
    let start = Instant::now();
    let material = || Material { entry: entry.clone(), library: library.clone(), project: project.clone() };
    study.summarize(material(), connection.clone(), "Claude".into(), || {});
    // And how the call went: the moments that the model points at, each with words that were said.
    study.analysis = Some(Reading::start(material(), connection.clone(), "Claude".into(), || {}));
    study.ask("Что я обещал и к какому сроку?".into(), material(), connection, "Claude".into(), || {});
    let mut finished = 0;
    while finished < 3 {
        assert!(start.elapsed() < Duration::from_secs(90));
        // An answer that could not be had or could not be read ends nothing: it would be waited for in vain.
        assert_eq!(study.analysis.as_ref().and_then(|reading| reading.problem.clone()), None);
        for done in study.update() {
            finished += 1;
            match done {
                Finished::Summary(summary) => {
                    println!("=== summary after {:.1} s\n{}", start.elapsed().as_secs_f64(), summary.text);
                    assert!(summary.text.contains("- [ ]") && summary.text.contains("[00:3"));
                }
                Finished::Note(note) => {
                    println!("=== answer after {:.1} s\n{}", start.elapsed().as_secs_f64(), note.answer);
                }
                Finished::Analysis(analysis) => {
                    let (after, thrown_away) = (start.elapsed().as_secs_f64(), analysis.unfound);
                    println!("=== analysis after {after:.1} s, {thrown_away} thrown away");
                    for moment in &analysis.moments {
                        let (at, who) = (echo_core::text::timestamp(moment.at), moment.who);
                        println!("{at} {who:?} {:?} {} «{}»: {}", moment.kind, moment.weight, moment.quote, moment.why);
                    }
                    // Whatever is here was said: these are words of the transcript, at the time of their line.
                    let said = |at: f64| entry.segments.iter().any(|line| line.start_time == at);
                    assert!(analysis.moments.iter().all(|moment| said(moment.at)));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
