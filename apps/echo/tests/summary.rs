//! What a recording comes down to: when its summary begins, what the model is told for it, and that a call can be
//! read before its sound is there. The model is the stand-in for Claude Code.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Screen, connected, id};
use echo::app::{Action, View};
use echo::study::{Finished, Material, Study, Tab};
use echo_ai::Service;
use echo_ai::chat::Connection;
use echo_core::library::new_recording_dir;
use echo_core::queue::{Event, Source};
use echo_core::{Entry, Recording, Segment, Speaker};

/// A recording in which the others say one thing.
fn recording(screen: &mut Screen, words: &str) -> Entry {
    let mut entry = screen.app().entry(&id(1)).unwrap().as_ref().clone();
    let said = |start: f64, speaker: Speaker, text: &str| Segment {
        id: format!("{start}"),
        start_time: start,
        end_time: start + 2.0,
        text: text.into(),
        speaker: Some(speaker),
    };
    entry.segments = vec![said(4.0, Speaker::Others, words), said(9.0, Speaker::Me, "Да, хорошо.")];
    entry.summary = None;
    entry
}

/// What the stand-in writes as the summary of a recording.
fn summary_of(material: Material) -> String {
    let mut study = Study::default();
    study.summarize(material, Connection::new(Service::Claude, None), "Claude Opus".into(), || {});
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(20), "no summary");
        for finished in study.update() {
            if let Finished::Summary(summary) = finished {
                return summary.text;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A summary is about the call. A model that is given two hundred kilobytes of documents for it reads eight times as
/// much and writes the same, and a subscription has a limit.
#[test]
fn a_summary_is_told_what_was_said_and_only_what_belongs_to_it_from_the_project() {
    let documents = tempfile::tempdir().unwrap();
    let offer = "Прототип каталога: 12 рабочих дней, 180 000 рублей. Макеты готовит Марина в Figma.\n\n".repeat(3);
    let recipes = "Тесто для ржаного хлеба замешивают вечером, утром ставят в печь.\n\n".repeat(400);
    std::fs::write(documents.path().join("Предложение.txt"), offer).unwrap();
    std::fs::write(documents.path().join("Рецепты.txt"), recipes).unwrap();
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Заказ выпечки онлайн".into(), vec![documents.path().to_owned()]).unwrap();
    let project = library.metadata().folder(&id(901)).cloned();
    let words = "stand-in, say it back. А сколько дней займёт прототип каталога?";
    let entry = Arc::new(recording(&mut screen, words));

    let told = summary_of(Material { entry, library, project });
    assert!(told.contains("[00:04] Others: ") && told.contains("[00:09] Me: Да, хорошо."), "{told}");
    assert!(told.contains("Заказ выпечки онлайн") && told.contains("12 рабочих дней"), "{told}");
    assert!(!told.contains("ржаного хлеба"), "nobody has spoken about bread");
    assert!(told.len() < 12_000, "{} bytes", told.len());
}

/// Somebody has just hung up and waits. The model is not told to think for long.
#[test]
fn a_summary_begins_without_long_thinking() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    let entry = Arc::new(recording(&mut screen, "stand-in, which arguments"));
    let arguments = summary_of(Material { entry, library, project: None });
    assert!(arguments.contains("--effort\nlow"), "{arguments}");
}

/// The text of a call is there when it ends. Its sound takes a while to put together, longer behind other work.
#[test]
fn a_call_can_be_read_and_is_summed_up_before_its_sound_is_there() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let library = screen.app().library.clone();
    let dir = new_recording_dir(&library, "Созвон").unwrap();
    let segments = screen.app().entry(&id(1)).unwrap().segments[..4].to_vec();
    let call = Recording { segments, duration: Some(60.0), ..Recording::new(dir, "Созвон") };
    let (entry, sound) = (call.entry(), call.mix_path());
    library.add(&entry).unwrap();
    let session = screen.app().add_session_for_test("Созвон", Source::Call(call));
    screen.act(Action::Show(View::Session(session.clone())));

    // It is written down, and nothing more has happened: another file may have the whole computer to itself.
    screen.app().on_event(&session, Event::Written(Box::new(entry.clone())));
    screen.settle();
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(entry.id.clone()), Tab::Summary));
    assert!(screen.has("Звук созвона ещё сохраняется. Текст уже можно читать."));
    assert!(!screen.has("Слушать"), "there is nothing to play yet");
    screen.wait("the summary", |app| app.library.entry(&entry.id).unwrap().summary.is_some());
    screen.click("Текст");
    assert!(screen.shows("Давай начнём с первого") || screen.shows("Привет"), "the text can be read");
    screen.save("call-without-sound-yet-dark");

    // The sound is there. The recording that is open gets its player, and no second summary is written.
    std::fs::write(&sound, "sound").unwrap();
    let saved = library.entry(&entry.id).unwrap();
    screen.app().on_event(&session, Event::Saved(Box::new(saved)));
    screen.settle();
    assert!(screen.has("Слушать") && !screen.shows("ещё сохраняется"));
    assert_eq!(screen.app().tab, Tab::Text, "whoever reads the text goes on reading it");
    assert!(screen.app().studies.values().all(|study| study.summary.is_none()));
}
