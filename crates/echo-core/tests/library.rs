use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use echo_core::analysis::{Analysis, Kind, Moment};
use echo_core::library::{Library, clean_name, new_recording_dir, write_atomic};
use echo_core::model::EntryKind;
use echo_core::recording::Claim;
use echo_core::{Entry, Metadata, Note, Recording, Segment, Speaker, Summary};

mod common;
use common::raw_track;

fn library() -> (tempfile::TempDir, Library) {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path().join("Echo")).unwrap();
    (dir, library)
}

fn add(library: &Library, id: &str, name: &str) -> Entry {
    let json = format!(
        r#"{{"id":"{id}","fileName":"{name}","createdAt":"2026-12-22T09:30:00.000Z","fileExtension":"m4a",
            "segments":[{{"id":"1","startTime":0,"endTime":2.5,"text":"Привет"}}],"futureField":{{"keep":true}}}}"#
    );
    let entry: Entry = serde_json::from_str(&json).unwrap();
    library.add(&entry).unwrap();
    entry
}

/// The readable copies in a folder.
fn text_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".txt") || name.ends_with(".md"))
        .collect();
    names.sort();
    names
}

#[test]
fn fields_from_another_version_survive_an_edit() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    library.rename("a", "Разговор: итоги?.m4a").unwrap();
    let raw = fs::read_to_string(library.root().join(".echo/a.json")).unwrap();
    assert!(raw.contains("futureField") && raw.contains("keep"));
    // Characters that Windows forbids are gone.
    assert_eq!(library.entry("a").unwrap().file_name, "Разговор итоги.m4a");
    assert_eq!(text_files(library.root()), ["Разговор итоги_transcript.txt"]);

    // The same for folders, which have a file of their own.
    let folder = library.create_folder("Работа", None).unwrap();
    let file = library.root().join(".echo/_metadata.json");
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    raw["futureList"] = serde_json::json!([1, 2]);
    raw["folders"][0]["futureField"] = "keep".into();
    fs::write(&file, raw.to_string()).unwrap();
    library.rename_folder(&folder.id, "Дела").unwrap();
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!((&after["futureList"], &after["folders"][0]["futureField"]), (&raw["futureList"], &"keep".into()));
}

#[test]
fn the_text_copy_follows_its_entry_into_a_folder_and_back() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let work = library.create_folder("Работа", None).unwrap();
    let calls = library.create_folder("Созвоны", Some(&work.id)).unwrap();
    library.move_to_folder("a", Some(&calls.id)).unwrap();
    let dir = library.root().join("Работа/Созвоны");
    assert_eq!(text_files(&dir), ["talk_transcript.txt"]);

    library.rename_folder(&work.id, "Дела").unwrap();
    assert_eq!(text_files(&library.root().join("Дела/Созвоны")), ["talk_transcript.txt"]);

    library.delete_folder(&work.id).unwrap();
    assert_eq!(library.entry("a").unwrap().folder_id, None);
    assert_eq!(text_files(library.root()), ["talk_transcript.txt"]);
    assert!(!library.root().join("Дела").exists());
    assert!(library.metadata().folders.is_empty());
}

#[test]
fn deleting_a_folder_keeps_files_the_user_put_there() {
    let (_dir, library) = library();
    let folder = library.create_folder("Заметки", None).unwrap();
    let own = library.root().join("Заметки/мой файл.pdf");
    fs::write(&own, "pdf").unwrap();
    library.delete_folder(&folder.id).unwrap();
    assert!(own.exists());
}

#[test]
fn siblings_never_share_a_directory() {
    let (_dir, library) = library();
    let names: Vec<String> =
        ["План", "план", "CON", "Recordings"].iter().map(|n| library.create_folder(n, None).unwrap().name).collect();
    assert_eq!(names, ["План", "план 2", "_CON", "Recordings 2"]);
}

#[test]
fn deleting_one_of_two_entries_with_one_name_leaves_the_other_text() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    add(&library, "b", "talk.mp3");
    library.delete("a").unwrap();
    assert_eq!(text_files(library.root()), ["talk_transcript.txt"]);
    library.delete("b").unwrap();
    assert!(text_files(library.root()).is_empty());
}

#[test]
fn deleting_an_entry_touches_only_what_echo_made() {
    let (dir, library) = library();
    let original = dir.path().join("original.m4a");
    fs::write(&original, "sound").unwrap();
    let mut entry = add(&library, "a", "original.m4a");
    entry.source_file_path = Some(original.to_string_lossy().into_owned());
    library.add(&entry).unwrap();
    library.delete("a").unwrap();
    assert!(original.exists(), "a file dropped into Echo belongs to the user");

    // A call recorded by Echo goes away with its folder.
    let recording = Recording::new(new_recording_dir(&library, "Созвон").unwrap(), "Созвон");
    fs::write(recording.mix_path(), "sound").unwrap();
    let call = recording.entry();
    library.add(&call).unwrap();
    library.delete(&call.id).unwrap();
    assert!(!recording.dir.exists());

    // Someone edited the path by hand: nothing outside Recordings may be removed.
    let mut forged = add(&library, "c", "x.m4a");
    forged.kind = Some(EntryKind::Meeting);
    forged.source_file_path = Some(original.to_string_lossy().into_owned());
    library.add(&forged).unwrap();
    library.delete("c").unwrap();
    assert!(original.exists());
}

#[test]
fn a_damaged_file_is_skipped_and_never_overwritten() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    fs::write(library.root().join(".echo/bad.json"), "{ not json").unwrap();
    assert_eq!(library.entries().len(), 1);

    let metadata = library.root().join(".echo/_metadata.json");
    fs::write(&metadata, "{ not json").unwrap();
    assert!(library.create_folder("Новая", None).is_err());
    assert_eq!(fs::read_to_string(&metadata).unwrap(), "{ not json");
}

#[test]
fn an_interrupted_call_is_found_at_the_next_start() {
    let (_dir, library) = library();
    let dir = new_recording_dir(&library, "Созвон").unwrap();
    let hint = Note { question: "Когда?".into(), answer: "В пятницу".into(), at: Some(4.0), model: None };
    let words = Segment {
        id: "s".into(),
        start_time: 2.0,
        end_time: 3.5,
        text: "Когда будет готово?".into(),
        speaker: Some(Speaker::Others),
    };
    let recording =
        Recording { segments: vec![words], notes: vec![hint], ..Recording::new(dir.clone(), "Созвон") };
    recording.save_note().unwrap();
    fs::write(dir.join("system.wav"), raw_track()).unwrap();
    // Another Echo is started, or the library is opened once more, while the call goes on.
    assert!(Recording::unfinished(&library).is_empty(), "nobody else may touch a running call");

    // The computer loses power. What was written down during the call is there again as well.
    let written = Recording { claim: Claim::default(), ..recording.clone() };
    drop(recording);
    let found = Recording::unfinished(&library);
    assert_eq!(found, [written]);
    assert!(Recording::unfinished(&library).is_empty(), "it is found once, not twice");
    let entry = found[0].entry();
    assert_eq!((entry.segments.len(), entry.notes.len(), entry.word_count), (1, 1, Some(3)));
    drop(found);
    fs::remove_file(dir.join("system.wav")).unwrap();
    assert!(Recording::unfinished(&library).is_empty(), "a note without tracks is not a call");
    // A second call with the same name gets a folder of its own.
    assert_eq!(new_recording_dir(&library, "Созвон").unwrap().file_name().unwrap(), "Созвон 2");
}

#[test]
fn a_summary_travels_with_its_entry() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let summary = |text: &str| Summary { text: text.into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    library.set_summary("a", summary("## Кратко\nДоговорились")).unwrap();
    assert_eq!(text_files(library.root()), ["talk_summary.md", "talk_transcript.txt"]);

    let work = library.create_folder("Работа", None).unwrap();
    library.move_to_folder("a", Some(&work.id)).unwrap();
    library.rename("a", "Итоги.m4a").unwrap();
    let dir = library.root().join("Работа");
    assert_eq!(text_files(&dir), ["Итоги_summary.md", "Итоги_transcript.txt"]);
    assert_eq!(text_files(library.root()), [""; 0]);
    library.set_summary("a", summary("Новые")).unwrap();
    assert_eq!(fs::read_to_string(dir.join("Итоги_summary.md")).unwrap(), "Новые");

    let note = |question: &str| Note { question: question.into(), answer: "Да".into(), at: None, model: None };
    library.add_note("a", note("раз")).unwrap();
    library.add_note("a", note("два")).unwrap();
    assert_eq!(library.delete_note("a", &note("раз")).unwrap().notes, [note("два")]);
    library.delete("a").unwrap();
    assert_eq!(text_files(&dir), [""; 0]);
}

#[test]
fn a_folder_can_become_a_project() {
    let (_dir, library) = library();
    let folder = library.create_folder("Пекарня", None).unwrap();
    assert!(!folder.is_project());
    library.set_project(&folder.id, "Приложение для пекарни".into(), vec!["/tmp/offer.pdf".into()]).unwrap();
    library.rename_folder(&folder.id, "Булочная").unwrap();
    let meta = library.metadata();
    let project = meta.folder(&folder.id).unwrap();
    assert!(project.is_project() && project.about == "Приложение для пекарни" && project.documents.len() == 1);
}

#[test]
fn changes_from_different_threads_do_not_undo_each_other() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    std::thread::scope(|scope| {
        for thread in 0..4 {
            let library = &library;
            scope.spawn(move || {
                for note in 0..10 {
                    let note =
                        Note { question: format!("{thread}.{note}"), answer: String::new(), at: None, model: None };
                    library.add_note("a", note).unwrap();
                }
            });
        }
    });
    assert_eq!(library.entry("a").unwrap().notes.len(), 40);
}

/// Older versions made a second entry when a call was finished twice, for example after a crash.
#[test]
fn a_call_keeps_its_sound_until_its_last_entry_is_gone() {
    let (_dir, library) = library();
    let dir = new_recording_dir(&library, "Созвон").unwrap();
    let call = Recording::new(dir.clone(), "Созвон");
    fs::write(call.mix_path(), "sound").unwrap();
    let (first, second) = (call.entry(), call.entry());
    library.add(&first).unwrap();
    assert_eq!(library.entry_of(&dir).unwrap().id, first.id);
    library.add(&second).unwrap();
    library.delete(&first.id).unwrap();
    assert!(call.mix_path().exists());
    library.delete(&second.id).unwrap();
    assert!(!dir.exists());
}

// Names

#[test]
fn names_are_made_fit_for_a_mac_and_for_windows() {
    for (given, clean) in [
        ("Разговор: итоги?", "Разговор итоги"),
        ("  отчёт.  ", "отчёт"),
        ("a<b>c\"d/e\\f|g*h", "abcdefgh"),
        ("таб\tи\nстрока", "табистрока"),
        ("План 🎧 v1.2", "План 🎧 v1.2"),
        (".скрытый", "скрытый"),
        ("...", ""),
        ("?", ""),
    ] {
        assert_eq!(clean_name(given), clean, "{given:?}");
    }

    // A name of which nothing is left is no name, and the entry keeps the one it has.
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    for nothing in ["", "   ", "???", "..."] {
        assert!(library.rename("a", nothing).is_err(), "{nothing:?}");
    }
    assert_eq!(library.entry("a").unwrap().file_name, "talk.m4a");
    assert_eq!(text_files(library.root()), ["talk_transcript.txt"]);
}

/// A recording has the name of the file it was made from, and a Mac allows names that Windows takes for no file.
/// A library with such a recording may be opened on Windows, from a shared folder for one.
#[test]
fn a_recording_whose_name_windows_takes_for_no_file_is_stored_with_its_text_all_the_same() {
    let (_dir, library) = library();
    let entry = add(&library, "a", "Пекарня: старт? <1>.m4a");
    assert_eq!(text_files(library.root()).len(), 1, "its text lies beside it");
    assert_eq!(library.entry("a").unwrap().file_name, entry.file_name, "and its name is what it was");
    // Everything that writes the copies again goes on working, and they still go where the recording goes.
    summed_up(&library, "a");
    assert_eq!(text_files(library.root()).len(), 2);
    let work = library.create_folder("Дела", None).unwrap();
    library.move_to_folder("a", Some(&work.id)).unwrap();
    assert!(text_files(library.root()).is_empty());
    assert_eq!(text_files(&library.root().join("Дела")).len(), 2);
    library.delete("a").unwrap();
    assert!(text_files(&library.root().join("Дела")).is_empty(), "and they go with it");
}

/// A window shows a new folder at once and has it written afterwards. The folders on disk may change in between.
#[test]
fn a_folder_is_made_first_and_written_afterwards_with_a_name_that_is_still_free() {
    let (_dir, library) = library();
    let made = Library::new_folder("Клиенты", None, &library.metadata());
    assert_eq!(made.name, "Клиенты");
    assert!(library.metadata().folders.is_empty(), "nothing is written yet");
    assert!(!library.root().join("Клиенты").exists());
    // Another folder takes the name before this one is written.
    library.create_folder("Клиенты", None).unwrap();
    let written = library.add_folder(made.clone()).unwrap();
    assert_eq!((written.id.as_str(), written.name.as_str(), written.order), (made.id.as_str(), "Клиенты 2", 1));
    assert!(library.root().join("Клиенты 2").is_dir());
    assert_eq!(library.metadata().folders.len(), 2);
    // The same folder is not written twice.
    assert!(library.add_folder(made).is_err());
    assert_eq!(library.metadata().folders.len(), 2);
    // A name that is taken among the folders the window knows gets its number at once.
    assert_eq!(Library::new_folder("клиенты", None, &library.metadata()).name, "клиенты 3");
}

#[test]
fn a_folder_can_be_given_any_name() {
    let (_dir, library) = library();
    for (given, made) in [
        // Windows keeps these for its devices, with or without something behind a dot.
        ("nul", "_nul"),
        ("Com1", "_Com1"),
        ("LPT9.old", "_LPT9.old"),
        ("aux.2026.zip", "_aux.2026.zip"),
        ("PRN ", "_PRN"),
        // And these only look like them.
        ("Console", "Console"),
        ("COM10", "COM10"),
        ("Отчёты: 2026/Q4?", "Отчёты 2026Q4"),
        ("🎧 Подкасты.", "🎧 Подкасты"),
        ("..", "Folder"),
        ("   ", "Folder 2"),
    ] {
        let folder = library.create_folder(given, None).unwrap();
        assert_eq!(folder.name, made, "{given:?}");
        assert!(library.root().join(made).is_dir(), "{made:?}");
    }

    let long = library.create_folder(&"Очень длинное название папки ".repeat(20), None).unwrap();
    assert!(long.name.starts_with("Очень длинное") && long.name.chars().count() <= 100, "{:?}", long.name);
    assert!(!long.name.ends_with(' '));
    let inside = library.create_folder(&"И внутри такое же ".repeat(20), Some(&long.id)).unwrap();
    assert!(library.folder_dir(&inside.id, &library.metadata()).unwrap().is_dir());
}

#[test]
fn a_folder_keeps_its_name_apart_from_its_siblings_when_it_is_renamed() {
    let (_dir, library) = library();
    let work = library.create_folder("Работа", None).unwrap();
    let home = library.create_folder("Дом", None).unwrap();
    let name = |id: &str| library.metadata().folder(id).unwrap().name.clone();

    library.rename_folder(&home.id, "работа").unwrap();
    assert_eq!(name(&home.id), "работа 2", "one directory cannot serve two folders");
    library.rename_folder(&home.id, "Recordings").unwrap();
    assert_eq!(name(&home.id), "Recordings 2", "that directory is Echo's own");

    // Its own name in other letters is still its own name, and the directory follows.
    library.rename_folder(&work.id, "РАБОТА").unwrap();
    assert_eq!(name(&work.id), "РАБОТА");
    let directories: Vec<String> =
        fs::read_dir(library.root()).unwrap().flatten().map(|d| d.file_name().to_string_lossy().into_owned()).collect();
    assert!(
        directories.contains(&"РАБОТА".to_owned()) && !directories.contains(&"Работа".to_owned()),
        "{directories:?}"
    );

    // Inside another folder the same name is free again.
    assert_eq!(library.create_folder("Работа", Some(&home.id)).unwrap().name, "Работа");
    assert!(library.rename_folder("no such folder", "x").is_err());
}

/// Neither a Mac nor Windows tells `Talk` from `talk`: both entries have one text copy.
#[test]
fn deleting_one_of_two_entries_whose_names_differ_only_in_case_leaves_the_other_text() {
    let (_dir, library) = library();
    add(&library, "a", "Talk.m4a");
    add(&library, "b", "talk.mp3");
    library.delete("a").unwrap();
    assert!(library.root().join("talk_transcript.txt").exists());
    library.delete("b").unwrap();
    assert!(!library.root().join("talk_transcript.txt").exists());
}

// What lies in the folder of the library

#[test]
fn a_copy_of_an_entry_file_is_not_a_second_entry() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let echo = library.root().join(".echo");
    // Made in the Finder, and by a service that keeps two computers in step.
    fs::copy(echo.join("a.json"), echo.join("a copy.json")).unwrap();
    fs::copy(echo.join("a.json"), echo.join("a (conflicted copy 2026-12-22).json")).unwrap();
    // An entry that names a place outside the library is none: its name would say where to delete.
    let forged = r#"{"id":"../../Documents/important","fileName":"x.pdf","fileExtension":"pdf",
        "createdAt":"2027-01-01T00:00:00.000Z"}"#;
    fs::write(echo.join("forged.json"), forged).unwrap();

    let ids: Vec<String> = library.entries().into_iter().map(|entry| entry.id).collect();
    assert_eq!(ids, ["a"]);
    library.delete("a").unwrap();
    assert!(library.entries().is_empty());
    assert!(echo.join("a copy.json").exists() && echo.join("forged.json").exists(), "what is skipped is not deleted");
}

#[test]
fn whatever_else_lies_in_the_library_is_left_alone() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let echo = library.root().join(".echo");
    let own = [
        library.root().join("Мои заметки.txt"),
        echo.join(".DS_Store"),
        echo.join("Thumbs.db"),
        echo.join("notes.txt"),
        echo.join("_backup.json"),
    ];
    for file in &own {
        fs::write(file, "mine").unwrap();
    }
    // Left behind by a crash in the middle of saving.
    fs::write(echo.join(".a.json.5f0c.tmp"), r#"{"id":"a","fileName":"half"#).unwrap();
    // A folder with the name of an entry.
    fs::create_dir(echo.join("b.json")).unwrap();

    assert_eq!(library.entries().len(), 1);
    library.rename("a", "Итоги.m4a").unwrap();
    library.delete("a").unwrap();
    assert!(library.entries().is_empty());
    for file in &own {
        assert_eq!(fs::read_to_string(file).unwrap(), "mine", "{}", file.display());
    }
    assert!(echo.join(".a.json.5f0c.tmp").exists() && echo.join("b.json").is_dir());
}

#[test]
fn an_entry_that_cannot_be_read_is_never_changed() {
    let (_dir, library) = library();
    add(&library, "good", "talk.m4a");
    let damaged = [
        ("empty", ""),
        (
            "half",
            r#"{"id":"half","fileName":"x.m4a","createdAt":"2026-12-22T09:30:00.000Z","segments":[{"id":"1","sta"#,
        ),
        ("list", "[]"),
        ("nameless", r#"{"id":"nameless","createdAt":"2026-12-22T09:30:00.000Z"}"#),
        ("mistyped", r#"{"id":"mistyped","fileName":7,"createdAt":"2026-12-22T09:30:00.000Z"}"#),
    ];
    let file = |id: &str| library.root().join(".echo").join(format!("{id}.json"));
    for (id, content) in damaged {
        fs::write(file(id), content).unwrap();
    }
    let ids: Vec<String> = library.entries().into_iter().map(|entry| entry.id).collect();
    assert_eq!(ids, ["good"]);

    let summary = Summary { text: "Итоги".into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    let note = Note { question: "?".into(), answer: "!".into(), at: None, model: None };
    for (id, content) in damaged {
        assert!(format!("{:#}", library.entry(id).unwrap_err()).contains("is damaged"), "{id}");
        assert!(library.rename(id, "new.m4a").is_err(), "{id}");
        assert!(library.move_to_folder(id, None).is_err(), "{id}");
        assert!(library.set_tags(id, vec!["tag".into()]).is_err(), "{id}");
        assert!(library.set_summary(id, summary.clone()).is_err(), "{id}");
        assert!(library.add_note(id, note.clone()).is_err(), "{id}");
        assert!(library.delete(id).is_err(), "{id}");
        assert_eq!(fs::read_to_string(file(id)).unwrap(), content, "{id}");
    }
    assert!(library.entry("no such entry").is_err() && library.delete("no such entry").is_err());
    assert_eq!(text_files(library.root()), ["talk_transcript.txt"], "and nothing was written next to the library");
}

#[test]
fn folders_and_tags_that_cannot_be_read_are_never_written_over() {
    let (_dir, library) = library();
    let folder = library.create_folder("Работа", None).unwrap();
    let tag = library.create_tag("важное", "#ff0000").unwrap();
    add(&library, "a", "talk.m4a");
    let metadata = library.root().join(".echo").join("_metadata.json");
    for damage in ["", "{ \"folders\": [", "[]", r#"{"folders": 5}"#] {
        fs::write(&metadata, damage).unwrap();
        assert_eq!(library.metadata(), Metadata::default(), "{damage:?}");
        assert!(library.create_folder("Новая", None).is_err(), "{damage:?}");
        assert!(library.rename_folder(&folder.id, "Дела").is_err(), "{damage:?}");
        assert!(library.set_project(&folder.id, "О чём".into(), Vec::new()).is_err(), "{damage:?}");
        assert!(library.delete_folder(&folder.id).is_err(), "{damage:?}");
        assert!(library.create_tag("срочное", "#00ff00").is_err(), "{damage:?}");
        assert!(library.delete_tag(&tag.id).is_err(), "{damage:?}");
        assert_eq!(fs::read_to_string(&metadata).unwrap(), damage);
    }
    // The entries do not depend on that file.
    assert_eq!(library.rename("a", "Итоги.m4a").unwrap().file_name, "Итоги.m4a");
    assert!(library.root().join("Работа").is_dir(), "the directory of the folder is still there");
}

#[test]
fn a_folder_name_changed_by_hand_does_not_lead_out_of_the_library() {
    let (dir, library) = library();
    let folder = library.create_folder("Работа", None).unwrap();
    add(&library, "a", "talk.m4a");
    library.move_to_folder("a", Some(&folder.id)).unwrap();
    // Next to the library, and empty: `delete_folder` removes empty directories.
    let outside = dir.path().join("Чужое");
    fs::create_dir(&outside).unwrap();

    let file = library.root().join(".echo").join("_metadata.json");
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for name in ["../Чужое", "..", ".", "", "Работа/../../Чужое", outside.to_str().unwrap()] {
        raw["folders"][0]["name"] = name.into();
        fs::write(&file, raw.to_string()).unwrap();
        assert_eq!(library.folder_dir(&folder.id, &library.metadata()), None, "{name:?}");
    }
    raw["folders"][0]["name"] = "../Чужое".into();
    fs::write(&file, raw.to_string()).unwrap();

    let summary = Summary { text: "Итоги".into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    library.set_summary("a", summary).unwrap();
    library.rename("a", "Итоги.m4a").unwrap();
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing is written out there");
    library.delete_folder(&folder.id).unwrap();
    assert!(outside.is_dir(), "and nothing is removed there");
    assert_eq!(library.entry("a").unwrap().folder_id, None);
}

#[test]
fn text_copies_that_somebody_removed_by_hand_are_not_missed() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let folder = library.create_folder("Работа", None).unwrap();
    fs::remove_file(library.root().join("talk_transcript.txt")).unwrap();
    library.rename("a", "Итоги.m4a").unwrap();
    library.move_to_folder("a", Some(&folder.id)).unwrap();
    fs::remove_dir_all(library.root().join("Работа")).unwrap();
    library.move_to_folder("a", None).unwrap();
    library.delete_folder(&folder.id).unwrap();
    library.delete("a").unwrap();
    assert!(library.entries().is_empty() && library.metadata().folders.is_empty());
}

#[test]
fn a_file_is_replaced_whole_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let names = |dir: &Path| {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().flatten().map(|file| file.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    };
    let file = dir.path().join("Заметки к созвону.json");
    write_atomic(&file, b"first").unwrap();
    write_atomic(&file, "второй".as_bytes()).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "второй");
    write_atomic(&file, b"").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"");
    assert_eq!(names(dir.path()), ["Заметки к созвону.json"], "what was written on the way is gone");

    // A folder stands where the file should be, and a folder that should hold the file is missing.
    let folder = dir.path().join("Папка");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inside.txt"), "mine").unwrap();
    assert!(write_atomic(&folder, b"x").is_err());
    assert!(write_atomic(&dir.path().join("Нет такой").join("x.json"), b"x").is_err());
    assert_eq!(names(dir.path()), ["Заметки к созвону.json", "Папка"]);
    assert_eq!(names(&folder), ["inside.txt"]);
}

// The library as a whole

#[test]
fn a_library_is_only_made_when_it_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = dir.path().join("Нет такой папки");
    let named = Library::at(&nowhere);
    assert!(named.entries().is_empty() && named.metadata() == Metadata::default() && named.size() == 0);
    assert!(Recording::unfinished(&named).is_empty());
    assert!(!nowhere.exists(), "looking at a library does not make one");

    Library::open(nowhere.join("Глубже").join("Echo")).unwrap();
    assert!(nowhere.join("Глубже").join("Echo").join(".echo").join("media").is_dir());

    // A file stands where the library should be.
    let file = dir.path().join("Echo.txt");
    fs::write(&file, "not a folder").unwrap();
    let error = format!("{:#}", Library::open(&file).unwrap_err());
    assert!(error.contains("Echo.txt"), "{error}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "not a folder");
}

/// Windows has no folders that cannot be written to in this sense: its read-only mark on a folder is only a hint.
#[cfg(unix)]
#[test]
fn a_library_that_cannot_be_written_to_says_so_and_keeps_what_it_has() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let echo = library.root().join(".echo");
    let before = fs::read(echo.join("a.json")).unwrap();
    fs::set_permissions(&echo, fs::Permissions::from_mode(0o555)).unwrap();
    // Whoever runs the tests as root may write everywhere, and has nothing to see here.
    if fs::write(echo.join("probe"), "").is_err() {
        let error = format!("{:#}", library.rename("a", "Итоги.m4a").unwrap_err());
        assert!(error.contains("cannot write"), "{error}");
        assert!(library.create_folder("Работа", None).is_err());
        assert_eq!(fs::read(echo.join("a.json")).unwrap(), before);
        assert_eq!(library.entry("a").unwrap().file_name, "talk.m4a");
        assert_eq!(fs::read_dir(&echo).unwrap().count(), 2, "no half-written file stays behind");
    }
    fs::set_permissions(&echo, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_newest_entry_comes_first_and_the_size_counts_everything() {
    let (_dir, library) = library();
    for (id, day) in [("b", "21"), ("c", "23"), ("a", "22")] {
        let json = format!(r#"{{"id":"{id}","fileName":"{id}.m4a","createdAt":"2026-12-{day}T09:30:00.000Z"}}"#);
        library.add(&serde_json::from_str(&json).unwrap()).unwrap();
    }
    let ids: Vec<String> = library.entries().into_iter().map(|entry| entry.id).collect();
    assert_eq!(ids, ["c", "a", "b"]);

    let before = library.size();
    assert!(before > 0);
    let call = new_recording_dir(&library, "Созвон").unwrap();
    fs::write(call.join("mic.wav"), vec![0u8; 1000]).unwrap();
    fs::write(library.root().join("Мой файл.pdf"), vec![0u8; 10]).unwrap();
    assert_eq!(library.size(), before + 1010);
}

#[test]
fn sound_is_looked_for_where_it_may_be() {
    let (dir, library) = library();
    let mut entry = add(&library, "a", "Вебинар.mov");
    entry.file_extension = Some("mov".into());
    assert_eq!(library.media_path(&entry), None, "an entry of the old app without its file");

    // Copies that the old app made, the worst first.
    let media = library.media_dir();
    for copy in ["a.mov", "a.mp4", "a_fast.mp4"] {
        fs::write(media.join(copy), "copy").unwrap();
        assert_eq!(library.media_path(&entry), Some(media.join(copy)));
    }
    // The file itself is the best, for as long as it is where it was.
    let original = dir.path().join("Вебинар.mov");
    fs::write(&original, "sound").unwrap();
    entry.source_file_path = Some(original.to_string_lossy().into_owned());
    assert_eq!(library.media_path(&entry), Some(original.clone()));
    fs::remove_file(&original).unwrap();
    assert_eq!(library.media_path(&entry), Some(media.join("a_fast.mp4")));

    // All of that goes with the entry, and the thumbnail too. Videos are large.
    fs::write(library.thumbnail_path("a"), "picture").unwrap();
    library.add(&entry).unwrap();
    library.delete("a").unwrap();
    assert_eq!(fs::read_dir(&media).unwrap().count(), 0);
    assert!(!library.thumbnail_path("a").exists());
}

#[test]
fn a_library_that_was_moved_keeps_its_calls() {
    let dir = tempfile::tempdir().unwrap();
    let first = Library::open(dir.path().join("Старое место")).unwrap();
    let call = Recording::new(new_recording_dir(&first, "Созвон").unwrap(), "Созвон");
    fs::write(call.mix_path(), "sound").unwrap();
    fs::write(call.dir.join("system.m4a"), "sound").unwrap();
    let entry = call.entry();
    first.add(&entry).unwrap();
    // Windows moves no folder in which a file is open.
    drop(call);

    // A copy for another user of the computer, while the first library is still in its place.
    let copy = Library::open(dir.path().join("Копия")).unwrap();
    copy_folder(first.root(), copy.root());
    let there = copy.root().join("Recordings").join("Созвон");
    assert_eq!(copy.recording_dir(&entry), Some(there.clone()));
    assert_eq!(copy.media_path(&entry), Some(there.join("Созвон.m4a")), "each library plays its own file");
    copy.delete(&entry.id).unwrap();
    assert!(!there.exists() && first.media_path(&entry).is_some(), "and deletes only its own");

    let root = dir.path().join("Новое место");
    fs::rename(first.root(), &root).unwrap();
    let library = Library::open(&root).unwrap();
    let here = root.join("Recordings").join("Созвон");
    assert_eq!(library.entries(), std::slice::from_ref(&entry));
    assert_eq!(library.recording_dir(&entry), Some(here.clone()));
    assert_eq!(library.media_path(&entry), Some(here.join("Созвон.m4a")));
    assert_eq!(library.entry_of(&here).map(|found| found.id), Some(entry.id.clone()));
    library.delete(&entry.id).unwrap();
    assert!(!here.exists());
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for file in fs::read_dir(from).unwrap().flatten() {
        let target = to.join(file.file_name());
        if file.file_type().unwrap().is_dir() {
            copy_folder(&file.path(), &target);
        } else {
            fs::copy(file.path(), target).unwrap();
        }
    }
}

// Tags

#[test]
fn a_deleted_tag_leaves_its_entries() {
    let (_dir, library) = library();
    let urgent = library.create_tag("  срочное ", "#ff0000").unwrap();
    let work = library.create_tag("работа", "#00ff00").unwrap();
    assert_eq!(urgent.name, "срочное");
    add(&library, "a", "a.m4a");
    add(&library, "b", "b.m4a");
    library.set_tags("a", vec![urgent.id.clone(), work.id.clone()]).unwrap();
    library.set_tags("b", vec![urgent.id.clone()]).unwrap();

    library.delete_tag(&urgent.id).unwrap();
    assert_eq!(library.entry("a").unwrap().tag_ids, std::slice::from_ref(&work.id));
    assert!(library.entry("b").unwrap().tag_ids.is_empty());
    assert_eq!(library.metadata().tags, [work]);
    library.delete_tag("no such tag").unwrap();
    // The fields of another version are still in the entries.
    let stored = fs::read_to_string(library.root().join(".echo").join("a.json")).unwrap();
    assert!(stored.contains("futureField"));
}

// Many things at once

#[test]
fn everything_that_happens_to_an_entry_at_once_arrives() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let folder = library.create_folder("Работа", None).unwrap();
    let summary = Summary { text: "Итоги".into(), model: "Claude".into(), created_at: "2026-12-22".into() };
    std::thread::scope(|scope| {
        let library = &library;
        scope.spawn(|| library.rename("a", "Итоги.m4a").unwrap());
        scope.spawn(|| library.set_tags("a", vec!["tag".into()]).unwrap());
        scope.spawn(|| library.set_summary("a", summary.clone()).unwrap());
        scope.spawn(|| library.move_to_folder("a", Some(&folder.id)).unwrap());
        for note in 0..10 {
            scope.spawn(move || {
                let note = Note { question: format!("{note}"), answer: String::new(), at: None, model: None };
                library.add_note("a", note).unwrap()
            });
        }
        for name in 0..10 {
            scope.spawn(move || library.create_folder(&format!("Папка {name}"), None).unwrap());
        }
    });
    let entry = library.entry("a").unwrap();
    assert_eq!((entry.file_name.as_str(), entry.folder_id.as_ref()), ("Итоги.m4a", Some(&folder.id)));
    assert_eq!((entry.tag_ids.len(), entry.notes.len(), entry.summary), (1, 10, Some(summary)));
    assert_eq!(library.metadata().folders.len(), 11);
}

/// Ten hours of talking are twenty thousand phrases.
#[test]
fn a_very_long_call_is_stored_like_any_other() {
    let (_dir, library) = library();
    let segments: Vec<Segment> = (0..20_000)
        .map(|index| Segment {
            id: index.to_string(),
            start_time: f64::from(index) * 1.8,
            end_time: f64::from(index) * 1.8 + 1.5,
            text: format!("Фраза номер {index}, и ещё несколько слов для веса."),
            speaker: Some(if index % 2 == 0 { Speaker::Me } else { Speaker::Others }),
        })
        .collect();
    let entry = Entry { segments, ..add(&library, "a", "День.m4a") };
    library.add(&entry).unwrap();
    let stored = library.entry("a").unwrap();
    assert_eq!(stored.segments.len(), 20_000);
    let same = stored.segments.iter().zip(&entry.segments).all(|(stored, given)| {
        (&stored.text, stored.speaker) == (&given.text, given.speaker)
            && (stored.end_time - given.end_time).abs() < 1e-6
    });
    assert!(same, "every phrase is there, in its place and with its speaker");
    library.rename("a", "Долгий день.m4a").unwrap();
    let text = fs::read_to_string(library.root().join("Долгий день_transcript.txt")).unwrap();
    assert_eq!(text.lines().count(), 20_000);
    assert!(text.ends_with("[599:58] Фраза номер 19999, и ещё несколько слов для веса."), "{:?}", text.lines().last());
}

// The format on disk

/// What the Electron app wrote, and what this app wrote in version 0.2.0. Both have to be read by every later
/// version, and an edit must give every field back.
#[test]
fn entries_of_earlier_versions_are_understood_and_keep_their_fields() {
    let electron = r#"{
        "id": "5f0c2d1e-0000-4000-8000-000000000001",
        "fileName": "Вебинар по аналитике.mp4",
        "fileExtension": "mp4",
        "sourceFilePath": "/Users/me/Downloads/Вебинар по аналитике.mp4",
        "createdAt": "2026-11-20T09:00:00.000Z",
        "detectedLanguage": "Russian",
        "audioDuration": 1892,
        "transcriptionDuration": 129.6,
        "wordCount": 173,
        "characterCount": 977,
        "segments": [{"id": "s1", "startTime": 0, "endTime": 106.4, "text": "Всем привет"}],
        "folderId": null,
        "tagIds": ["t1"]
    }"#;
    let call = r###"{
        "id": "5f0c2d1e-0000-4000-8000-000000000002",
        "fileName": "Созвон 22.12.2026 12.30.m4a",
        "fileExtension": "m4a",
        "sourceFilePath": "/Users/me/Documents/EchoTranscripts/Recordings/Созвон 22.12.2026 12.30/Созвон 22.12.2026 12.30.m4a",
        "createdAt": "2026-12-22T09:30:00.000Z",
        "detectedLanguage": null,
        "audioDuration": 61.5,
        "transcriptionDuration": null,
        "wordCount": 2,
        "characterCount": 10,
        "segments": [
            {"id": "s1", "startTime": 0.5, "endTime": 2.0, "text": "Когда релиз?", "speaker": "others"},
            {"id": "s2", "startTime": 2.5, "endTime": 3.0, "text": "В пятницу", "speaker": "me"}
        ],
        "folderId": "f1",
        "tagIds": [],
        "kind": "meeting",
        "summary": {"text": "## Кратко\nРелиз в пятницу", "model": "Claude", "createdAt": "2026-12-22T09:40:00.000Z"},
        "notes": [{"question": "Когда релиз?", "answer": "В пятницу", "at": 1.0}, {"question": "А что ещё?", "answer": "-"}]
    }"###;
    let (_dir, library) = library();
    let file = |id: &str| library.root().join(".echo").join(format!("{id}.json"));
    for written in [electron, call] {
        let before: serde_json::Value = serde_json::from_str(written).unwrap();
        let id = before["id"].as_str().unwrap();
        fs::write(file(id), written).unwrap();
        library.set_tags(id, vec!["t2".into()]).unwrap();
        let mut after: serde_json::Value = serde_json::from_slice(&fs::read(file(id)).unwrap()).unwrap();
        assert_eq!(after["tagIds"], serde_json::json!(["t2"]));
        after["tagIds"] = before["tagIds"].clone();
        assert!(says_the_same(&after, &before), "nothing but the tags has changed:\n{after:#}\n{before:#}");
    }

    let entries = library.entries();
    let [call, electron] = &entries[..] else { panic!("{entries:?}") };
    assert_eq!((electron.file_name.as_str(), electron.audio_duration), ("Вебинар по аналитике.mp4", Some(1892.0)));
    assert_eq!(
        (electron.word_count, electron.character_count, electron.transcription_duration),
        (Some(173), Some(977), Some(129.6))
    );
    assert!(electron.is_video() && !electron.is_meeting() && electron.segments[0].speaker.is_none());
    assert!(call.is_meeting() && call.folder_id.as_deref() == Some("f1"));
    assert_eq!(call.segments.iter().map(|s| s.speaker).collect::<Vec<_>>(), [Some(Speaker::Others), Some(Speaker::Me)]);
    assert_eq!(call.summary.as_ref().map(|summary| summary.model.as_str()), Some("Claude"));
    assert_eq!(call.notes.iter().map(|note| note.at).collect::<Vec<_>>(), [Some(1.0), None]);
}

#[test]
fn folders_of_earlier_versions_are_understood_and_keep_their_fields() {
    let written = r##"{
        "folders": [
            {"id": "f1", "name": "Работа", "parentId": null, "color": null, "createdAt": "2026-11-20T09:00:00.000Z",
             "order": 0, "about": "Приложение для пекарни", "documents": ["/Users/me/Documents/Договор.pdf"]},
            {"id": "f2", "name": "Созвоны", "parentId": "f1", "color": "#ff0000", "createdAt": "2026-11-20T09:01:00.000Z",
             "order": 0}
        ],
        "tags": [{"id": "t1", "name": "важное", "color": "#ff0000"}]
    }"##;
    let (_dir, library) = library();
    let file = library.root().join(".echo").join("_metadata.json");
    fs::write(&file, written).unwrap();
    let meta = library.metadata();
    let work = meta.folder("f1").unwrap();
    assert!(work.is_project() && work.about == "Приложение для пекарни" && work.documents.len() == 1);
    let calls = meta.folder("f2").unwrap();
    assert_eq!(
        (calls.parent_id.as_deref(), calls.color.as_deref(), calls.is_project()),
        (Some("f1"), Some("#ff0000"), false)
    );
    assert_eq!(library.folder_dir("f2", &meta), Some(library.root().join("Работа").join("Созвоны")));
    assert_eq!(meta.tags[0].name, "важное");

    let tag = library.create_tag("срочное", "#00ff00").unwrap();
    library.delete_tag(&tag.id).unwrap();
    let before: serde_json::Value = serde_json::from_str(written).unwrap();
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert!(says_the_same(&after, &before), "{after:#}\n{before:#}");
}

/// Two files that hold the same for whoever reads them: `1892` and `1892.0` are one number.
fn says_the_same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::{Array, Number, Object};
    match (a, b) {
        (Number(a), Number(b)) => a.as_f64() == b.as_f64(),
        (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| says_the_same(a, b)),
        (Object(a), Object(b)) => {
            a.len() == b.len() && a.iter().all(|(key, a)| b.get(key).is_some_and(|b| says_the_same(a, b)))
        }
        _ => a == b,
    }
}

// The memory of a project

fn summed_up(library: &Library, id: &str) {
    let summary =
        Summary {
            text: "## Кратко\nДоговорились".into(), model: "Claude".into(), created_at: "2026-12-22".into()
        };
    library.set_summary(id, summary).unwrap();
}

/// A recording is in the memory of its project until the user takes it out, and only then its file says so. A
/// library in which nobody has answered that question is stored the way every earlier version stored it.
#[test]
fn a_recording_taken_out_of_the_memory_says_so_in_its_file_and_one_that_is_in_says_nothing() {
    let (_dir, library) = library();
    let added = add(&library, "a", "talk.m4a");
    assert!(added.in_project_memory && library.entry("a").unwrap().in_project_memory, "nobody was asked: it is in");
    let file = library.root().join(".echo/a.json");
    let stored = || -> serde_json::Value { serde_json::from_slice(&fs::read(&file).unwrap()).unwrap() };
    let untouched = stored();
    assert!(untouched.get("inProjectMemory").is_none(), "{untouched:#}");

    assert!(!library.set_in_project_memory("a", false).unwrap().in_project_memory);
    let mut taken_out = stored();
    assert_eq!(taken_out["inProjectMemory"], false);
    assert_eq!(taken_out["futureField"], serde_json::json!({"keep": true}), "the field of another version is there");
    taken_out.as_object_mut().unwrap().remove("inProjectMemory");
    assert!(says_the_same(&taken_out, &untouched), "nothing else has changed:\n{taken_out:#}\n{untouched:#}");
    assert!(!library.entry("a").unwrap().in_project_memory && !library.entries()[0].in_project_memory);

    // Whatever else happens to the recording, it stays out.
    library.rename("a", "Итоги.m4a").unwrap();
    library.set_tags("a", vec!["tag".into()]).unwrap();
    summed_up(&library, "a");
    library
        .add_note("a", Note { question: "Когда?".into(), answer: "В пятницу".into(), at: None, model: None })
        .unwrap();
    let after = stored();
    assert_eq!((&after["inProjectMemory"], &after["futureField"]), (&false.into(), &untouched["futureField"]));
    assert!(!library.entry("a").unwrap().in_project_memory);

    // Taken in again, its file is silent about it, like a file that was never asked.
    assert!(library.set_in_project_memory("a", true).unwrap().in_project_memory);
    assert!(stored().get("inProjectMemory").is_none() && stored()["futureField"] == untouched["futureField"]);
    assert!(library.entry("a").unwrap().in_project_memory);
    assert!(library.set_in_project_memory("no such recording", false).is_err());
}

/// The entry as versions 0.2.0 and 0.2.1 read and wrote it: the code of today without the memory of a project.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryBeforeTheMemory {
    id: String,
    file_name: String,
    #[serde(default)]
    file_extension: Option<String>,
    #[serde(default)]
    source_file_path: Option<String>,
    created_at: String,
    #[serde(default)]
    detected_language: Option<String>,
    #[serde(default)]
    audio_duration: Option<f64>,
    #[serde(default)]
    transcription_duration: Option<f64>,
    #[serde(default)]
    word_count: Option<u64>,
    #[serde(default)]
    character_count: Option<u64>,
    #[serde(default)]
    segments: Vec<Segment>,
    #[serde(default)]
    folder_id: Option<String>,
    #[serde(default)]
    tag_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<EntryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<Summary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<Note>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

/// Both apps and every version open the same folder. What this version writes there is read by the older ones, and a
/// recording that was taken out of the memory is still out when one of them has changed something else about it.
#[test]
fn an_older_version_and_the_electron_app_read_what_this_one_writes_and_give_the_memory_back() {
    let (_dir, library) = library();
    add(&library, "in", "in.m4a");
    add(&library, "out", "out.m4a");
    for id in ["in", "out"] {
        summed_up(&library, id);
    }
    library.set_in_project_memory("out", false).unwrap();
    let moment = Moment {
        at: 0.0,
        who: Some(Speaker::Others),
        kind: Kind::Tension,
        weight: 2,
        quote: "это дорого".into(),
        why: "сомнение в цене".into(),
    };
    let analysis =
        Analysis { moments: vec![moment], model: "Claude".into(), created_at: "2026-12-22".into(), unfound: 0 };
    library.set_analysis("out", analysis.clone()).unwrap();
    let file = |id: &str| library.root().join(".echo").join(format!("{id}.json"));
    let bytes = |id: &str| fs::read(file(id)).unwrap();
    let value = |id: &str| -> serde_json::Value { serde_json::from_slice(&bytes(id)).unwrap() };

    // A recording that is in the memory has nothing in its file that the older code would not have written itself.
    let known: EntryBeforeTheMemory = serde_json::from_slice(&bytes("in")).unwrap();
    assert_eq!(known.extra.keys().collect::<Vec<_>>(), ["futureField"], "only the field of the made-up future");
    assert!(says_the_same(&serde_json::to_value(&known).unwrap(), &value("in")));

    // One that is out is read as well, with every field in its place. The "no" is a field the older code does not
    // know, and so is what a model has found in the call. It writes such fields back as they are.
    let mut older: EntryBeforeTheMemory = serde_json::from_slice(&bytes("out")).unwrap();
    assert_eq!((older.id.as_str(), older.file_name.as_str(), older.segments.len()), ("out", "out.m4a", 1));
    assert_eq!(older.summary.as_ref().map(|summary| summary.model.as_str()), Some("Claude"));
    assert_eq!(older.extra.get("inProjectMemory"), Some(&false.into()));
    assert!(older.extra.contains_key("analysis"));
    older.tag_ids.push("tagged by 0.2.1".into());
    older.file_name = "Переименовано в 0.2.1.m4a".into();
    fs::write(file("out"), serde_json::to_vec_pretty(&older).unwrap()).unwrap();
    let back = library.entry("out").unwrap();
    assert!(!back.in_project_memory, "still out");
    assert_eq!(back.analysis, Some(analysis), "and still analysed");
    assert_eq!(
        (back.file_name.as_str(), &back.tag_ids[..]),
        ("Переименовано в 0.2.1.m4a", &["tagged by 0.2.1".to_owned()][..])
    );
    assert!(back.extra.contains_key("futureField") && !back.extra.contains_key("inProjectMemory"));

    // The Electron app reads a file as it is, changes what it was asked to change, and writes all of it back.
    let mut electron = value("out");
    electron["folderId"] = "a folder of the Electron app".into();
    fs::write(file("out"), serde_json::to_string_pretty(&electron).unwrap()).unwrap();
    let back = library.entry("out").unwrap();
    assert!(!back.in_project_memory && back.folder_id.as_deref() == Some("a folder of the Electron app"));
    assert!(library.entry("in").unwrap().in_project_memory);
}

/// What a recording says about the memory is its own. In another project it says the same.
#[test]
fn a_recording_moved_to_another_project_is_in_the_memory_there_if_it_was_in_before() {
    let (_dir, library) = library();
    let project = |name: &str| {
        let folder = library.create_folder(name, None).unwrap();
        library.set_project(&folder.id, format!("О проекте «{name}»"), Vec::new()).unwrap();
        folder.id
    };
    let (shop, blog) = (project("Магазин"), project("Блог"));
    for id in ["in", "out"] {
        add(&library, id, &format!("{id}.m4a"));
        summed_up(&library, id);
        library.move_to_folder(id, Some(&shop)).unwrap();
    }
    library.set_in_project_memory("out", false).unwrap();
    let memory = |project: &str| {
        let (meta, entries) = (library.metadata(), library.entries());
        let mut ids: Vec<String> = meta.memory(project, &entries).map(|entry| entry.id.clone()).collect();
        ids.sort();
        ids
    };
    assert_eq!((memory(&shop), memory(&blog)), (vec!["in".to_owned()], Vec::new()));

    for id in ["in", "out"] {
        library.move_to_folder(id, Some(&blog)).unwrap();
    }
    assert_eq!((memory(&shop), memory(&blog)), (Vec::new(), vec!["in".to_owned()]), "each as it was, in the new one");
    assert!(!library.entry("out").unwrap().in_project_memory && library.entry("in").unwrap().in_project_memory);
    library.set_in_project_memory("out", true).unwrap();
    assert_eq!(memory(&blog), ["in", "out"]);

    // A folder that is no project keeps a memory of its own, as it did before a recording could be taken out.
    let plain = library.create_folder("Разное", None).unwrap();
    library.move_to_folder("in", Some(&plain.id)).unwrap();
    assert_eq!((memory(&plain.id), memory(&blog)), (vec!["in".to_owned()], vec!["out".to_owned()]));
    library.set_in_project_memory("in", false).unwrap();
    assert_eq!(memory(&plain.id), [""; 0], "and a recording can be taken out of that one as well");
    library.set_in_project_memory("in", true).unwrap();
    // Only what lies in no folder at all is in nobody's memory. The recording still says what it said.
    library.move_to_folder("in", None).unwrap();
    assert_eq!((memory(&plain.id), memory(&shop), memory(&blog)), (Vec::new(), Vec::new(), vec!["out".to_owned()]));
    assert!(library.metadata().remembers(&library.entry("in").unwrap()).is_none());
    assert!(library.entry("in").unwrap().in_project_memory);
}

// Recorded calls

/// What version 0.2.0 leaves next to the tracks of a call, and what 0.1 left there.
#[test]
fn calls_interrupted_under_an_earlier_version_are_found() {
    let (_dir, library) = library();
    let notes = [
        (
            "Новый",
            r#"{"name": "Созвон 22.12.2026 12.30", "createdAt": "2026-12-22T09:30:00.000Z", "app": "Google Chrome",
                "folderId": "f1", "duration": 61.5,
                "segments": [{"id": "s1", "startTime": 0.5, "endTime": 2.0, "text": "Когда релиз?", "speaker": "others"}],
                "notes": [{"question": "Когда релиз?", "answer": "В пятницу", "at": 1.0}]}"#,
        ),
        ("Старый", r#"{"name": "Созвон 01.12.2026 10.00", "createdAt": "2026-12-01T07:00:00.000Z", "app": null}"#),
        // And what is no call: a note that cannot be read, one without a track, and a file among the folders.
        ("Битый", r#"{"name": "Созвон", "createdAt": "#),
        ("Пустой", r#"{"name": "Пустой", "createdAt": "2026-12-01T07:00:00.000Z", "app": null}"#),
    ];
    for (folder, note) in notes {
        let dir = library.recordings_dir().join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("recording.json"), note).unwrap();
        if folder != "Пустой" {
            fs::write(dir.join("mic.wav"), raw_track()).unwrap();
        }
    }
    fs::write(library.recordings_dir().join("Заметка.txt"), "mine").unwrap();
    fs::create_dir(library.recordings_dir().join("Без записки")).unwrap();

    let mut found = Recording::unfinished(&library);
    found.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let [new, old] = &found[..] else { panic!("{found:?}") };
    assert_eq!(
        (new.name.as_str(), new.app.as_deref(), new.folder_id.as_deref()),
        ("Созвон 22.12.2026 12.30", Some("Google Chrome"), Some("f1"))
    );
    assert_eq!((new.duration, new.segments.len(), new.notes.len()), (Some(61.5), 1, 1));
    assert_eq!(new.dir, library.recordings_dir().join("Новый"));
    assert_eq!((old.name.as_str(), old.app.as_deref(), old.duration), ("Созвон 01.12.2026 10.00", None, None));
    assert!(old.segments.is_empty() && old.notes.is_empty() && old.folder_id.is_none());

    let entry = new.entry();
    assert_eq!(
        (entry.file_name.as_str(), entry.created_at.as_str()),
        ("Созвон 22.12.2026 12.30.m4a", "2026-12-22T09:30:00.000Z")
    );
    assert_eq!((entry.audio_duration, entry.word_count, entry.character_count), (Some(61.5), Some(2), Some(11)));
    assert!(entry.is_meeting() && entry.folder_id.as_deref() == Some("f1") && entry.transcription_duration.is_none());
    assert_eq!(Path::new(entry.source_file_path.as_deref().unwrap()), new.mix_path());
    assert_eq!((old.entry().word_count, old.entry().audio_duration), (None, None), "nothing is known yet");
}

/// Not a test of its own: the other copy of Echo that the next test starts. It records a call until it is ended from
/// outside.
#[test]
fn another_echo() {
    let Some(dir) = std::env::var_os("ECHO_TEST_CALL") else { return };
    let call = Recording::new(dir.into(), "Созвон");
    call.save_note().unwrap();
    fs::write(call.dir.join("mic.wav"), raw_track()).unwrap();
    println!("recording");
    loop {
        std::thread::park();
    }
}

#[test]
fn a_call_belongs_to_the_echo_that_records_it_until_that_echo_is_gone() {
    let (_dir, library) = library();
    let dir = new_recording_dir(&library, "Созвон").unwrap();
    let mut other = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "another_echo", "--nocapture", "--test-threads=1"])
        .env("ECHO_TEST_CALL", &dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(other.stdout.take().unwrap()).lines();
    assert!(said.any(|line| line.unwrap().contains("recording")), "the other Echo has begun its call");

    assert!(Recording::unfinished(&library).is_empty(), "a running call is nobody else's to finish");
    assert!(Claim::take(&dir).is_none());

    // It crashes, or the computer is switched off.
    other.kill().unwrap();
    other.wait().unwrap();
    // Windows gives the locks of a dead program back when it finds the time.
    let since = Instant::now();
    let found = loop {
        let found = Recording::unfinished(&library);
        if !found.is_empty() {
            break found;
        }
        assert!(since.elapsed() < Duration::from_secs(30), "now the call needs somebody");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(found.len(), 1);
    assert!(Claim::take(&dir).is_none(), "and it is ours");
    drop(found);
    assert!(Claim::take(&dir).is_some());
}

/// Some network drives know no locks. There, a track that is still growing tells that a call is running.
#[test]
fn where_nothing_can_be_locked_a_growing_track_shows_a_running_call() {
    let (_dir, library) = library();
    let dir = new_recording_dir(&library, "Созвон").unwrap();
    // A folder in the place of the lock: no file can be made there.
    fs::create_dir(dir.join(".lock")).unwrap();
    let call = Recording::new(dir.clone(), "Созвон");
    call.save_note().unwrap();
    fs::write(dir.join("system.wav"), raw_track()).unwrap();
    assert!(Claim::take(&dir).is_none() && Recording::unfinished(&library).is_empty(), "written to a moment ago");

    let a_minute_ago = std::time::SystemTime::now() - Duration::from_secs(60);
    fs::File::options().write(true).open(dir.join("system.wav")).unwrap().set_modified(a_minute_ago).unwrap();
    assert_eq!(Recording::unfinished(&library).len(), 1, "nobody has written to it for a minute");
}

#[test]
fn a_call_gets_a_folder_of_its_own() {
    let (_dir, library) = library();
    let recordings = library.recordings_dir();
    let name = |dir: std::path::PathBuf| dir.strip_prefix(&recordings).unwrap().to_str().unwrap().to_owned();
    let first = new_recording_dir(&library, "Созвон").unwrap();
    fs::write(first.join("mic.wav"), raw_track()).unwrap();
    assert_eq!(name(first), "Созвон");
    assert_eq!(name(new_recording_dir(&library, "Созвон").unwrap()), "Созвон 2");
    // A Mac and Windows take these letters for the same name. The call must not land in the folder of the first.
    let shouted = new_recording_dir(&library, "СОЗВОН").unwrap();
    assert_eq!(fs::read_dir(&shouted).unwrap().count(), 0);
    assert!(["СОЗВОН", "СОЗВОН 3"].contains(&name(shouted).as_str()));
    // A file is in the way.
    fs::write(recordings.join("Планёрка"), "mine").unwrap();
    assert_eq!(name(new_recording_dir(&library, "Планёрка").unwrap()), "Планёрка 2");
    assert_eq!(name(new_recording_dir(&library, "").unwrap()), "Recording");
    assert_eq!(name(new_recording_dir(&library, "con").unwrap()), "_con");

    // The file to listen to lies in that folder, whatever the call is called.
    for called in ["Клиент: итоги 23/12?", "..", "", "nul", "Созвон."] {
        let dir = new_recording_dir(&library, called).unwrap();
        let call = Recording::new(dir.clone(), called);
        assert_eq!(call.mix_path().parent(), Some(dir.as_path()), "{called:?}");
        let file = call.mix_path().file_name().unwrap().to_str().unwrap().to_owned();
        assert!(file.len() > ".m4a".len() && !file.starts_with('.') && !file.contains([':', '?', '/']), "{file:?}");
        assert_eq!(call.entry().file_name, file);
    }
}

/// "й" as one letter and "й" as "и" with a sign after it look the same. A Mac hands out the second kind in file
/// names, and a keyboard the first.
#[test]
fn a_name_is_the_same_name_however_its_letters_were_put_together() {
    let (_dir, library) = library();
    let apart = |name: &str| name.replace('й', "и\u{306}").replace('ё', "е\u{308}");
    assert_ne!(apart("Матвей"), "Матвей");
    assert_eq!(clean_name(&apart("Матвей и ёж")), "Матвей и ёж");

    // An entry that an earlier version has stored in pieces is handed out whole.
    add(&library, "a", &apart("Матвей.m4a"));
    assert_eq!(library.entry("a").unwrap().file_name, "Матвей.m4a");
    assert_eq!(library.entries()[0].file_name, "Матвей.m4a");
    library.rename("a", &apart("Ёлка у Матвея.m4a")).unwrap();
    assert_eq!(library.entry("a").unwrap().file_name, "Ёлка у Матвея.m4a");

    // Two folders that look the same are one name, so the second gets a number.
    let first = library.create_folder("Матвей", None).unwrap();
    let second = library.create_folder(&apart("Матвей"), None).unwrap();
    assert_eq!(first.name, "Матвей");
    assert_eq!(second.name, "Матвей 2");
}

/// A note says who wrote its answer. A version of Echo from before that reads a note as it knew it, question,
/// answer and moment, and writes it back that way: what it does not know inside a note is gone then. Beside the
/// notes it keeps every field it does not know, so the authors are written down there as well.
#[test]
fn who_wrote_a_note_survives_a_version_of_echo_that_does_not_know_about_it() {
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let file = library.root().join(".echo/a.json");
    let stored = || serde_json::from_slice::<serde_json::Value>(&fs::read(&file).unwrap()).unwrap();
    let note = |question: &str, answer: &str, model: Option<&str>| Note {
        question: question.into(),
        answer: answer.into(),
        at: None,
        model: model.map(str::to_owned),
    };
    // Notes without an author are stored as they always were: nothing new is in the file.
    library.add_note("a", note("Когда?", "В пятницу", None)).unwrap();
    assert!(stored().get("noteAuthors").is_none() && stored()["notes"][0].get("model").is_none());
    library.add_note("a", note("Кто?", "Марина", Some("Claude Opus"))).unwrap();
    library.add_note("a", note("Сколько?", "Двенадцать дней", Some("Claude Sonnet"))).unwrap();
    assert_eq!(stored()["notes"][1]["model"], "Claude Opus");
    let authors = stored()["noteAuthors"].as_object().expect("the authors beside the notes").clone();
    assert_eq!(authors.len(), 2, "one for each note that has one: {authors:?}");
    let by = |library: &Library| -> Vec<Option<String>> {
        library.entry("a").unwrap().notes.into_iter().map(|note| note.model).collect()
    };
    assert_eq!(by(&library), [None, Some("Claude Opus".to_owned()), Some("Claude Sonnet".to_owned())]);

    // The older version saves the recording: it drops what it does not know in a note, and deletes a note too.
    let mut old = stored();
    let notes = old["notes"].as_array_mut().unwrap();
    notes.iter_mut().for_each(|note| drop(note.as_object_mut().unwrap().remove("model")));
    notes.remove(0);
    old["fileName"] = "Разговор.m4a".into();
    fs::write(&file, old.to_string()).unwrap();
    // Each note that is left has its author again, in the list of all recordings as well.
    assert_eq!(by(&library), [Some("Claude Opus".to_owned()), Some("Claude Sonnet".to_owned())]);
    let listed: Vec<Option<String>> = library.entries()[0].notes.iter().map(|note| note.model.clone()).collect();
    assert_eq!(listed, by(&library));
    assert_eq!(library.entry("a").unwrap().file_name, "Разговор.m4a", "and what that version changed is kept");

    // The next change of this version writes the authors into the notes again, and forgets a note that is gone.
    let gone = note("Кто?", "Марина", Some("Claude Opus"));
    library.delete_note("a", &gone).unwrap();
    assert_eq!(stored()["notes"][0]["model"], "Claude Sonnet");
    assert_eq!(stored()["noteAuthors"].as_object().unwrap().len(), 1);
    assert_eq!(stored()["futureField"], serde_json::json!({"keep": true}), "the field of another version is there");
    // A note that says the same as another one was written by the same author, whoever is asked.
    library.add_note("a", note("Сколько?", "Двенадцать дней", None)).unwrap();
    assert_eq!(by(&library), [Some("Claude Sonnet".to_owned()), Some("Claude Sonnet".to_owned())]);
}

/// The conversation with a model about a folder, or about all recordings, lies in the library next to its
/// recordings, one file for each.
#[test]
fn a_conversation_is_kept_in_the_library_and_gone_with_its_last_question_or_its_folder() {
    use echo_core::chat::{Conversation, Source, Turn};
    let (_dir, library) = library();
    add(&library, "a", "talk.m4a");
    let folder = library.create_folder("Работа", None).unwrap();
    let chats = library.root().join(".echo/chats");
    assert_eq!(library.conversation(None), Conversation::default(), "nothing was asked yet");
    assert!(!chats.exists(), "and looking for a conversation leaves nothing behind");

    let source =
        Source { entry: "a".into(), name: "talk".into(), created_at: "2026-12-22T09:30:00.000Z".into(), at: 2.5 };
    let turn = Turn {
        question: "Что решили?".into(),
        answer: "Берём **первый** вариант.".into(),
        model: Some("Claude Opus".into()),
        asked_at: "2026-12-22T12:00:00.000Z".into(),
        sources: vec![source],
        ..Turn::default()
    };
    let about_all = Conversation { turns: vec![turn.clone()], ..Conversation::default() };
    let about_folder = Conversation { turns: vec![turn.clone(), turn], ..Conversation::default() };
    library.save_conversation(None, &about_all).unwrap();
    library.save_conversation(Some(&folder.id), &about_folder).unwrap();
    assert_eq!(library.conversation(None), about_all);
    assert_eq!(library.conversation(Some(&folder.id)), about_folder);
    let mut files: Vec<String> =
        fs::read_dir(&chats).unwrap().flatten().map(|file| file.file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    let mut expected = [format!("{}.json", folder.id), "all-recordings.json".to_owned()];
    expected.sort();
    assert_eq!(files, expected, "and no file that was left over");
    // The recordings are still the recordings: a conversation is no entry.
    assert_eq!(library.entries().len(), 1);

    // A conversation without a question leaves no file, and a folder that is deleted takes its conversation along.
    library.save_conversation(None, &Conversation::default()).unwrap();
    assert!(!chats.join("all-recordings.json").exists());
    library.delete_folder(&folder.id).unwrap();
    assert!(!chats.join(format!("{}.json", folder.id)).exists());
    assert_eq!(library.conversation(Some(&folder.id)), Conversation::default());

    // A file that cannot be read is no conversation, and is put aside before a new one takes its place.
    fs::write(chats.join("all-recordings.json"), "{ not a conversation").unwrap();
    assert_eq!(library.conversation(None), Conversation::default());
    assert!(chats.join("all-recordings.json").exists(), "reading changes nothing");
    library.save_conversation(None, &about_all).unwrap();
    assert_eq!(library.conversation(None), about_all);
    assert_eq!(fs::read_to_string(chats.join("all-recordings.damaged")).unwrap(), "{ not a conversation");
}
