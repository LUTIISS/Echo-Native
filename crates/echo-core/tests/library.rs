use std::fs;
use std::path::Path;

use echo_core::library::{Library, new_recording_dir};
use echo_core::model::EntryKind;
use echo_core::recording::Claim;
use echo_core::{Entry, Note, Recording, Segment, Speaker, Summary};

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
    let hint = Note { question: "Когда?".into(), answer: "В пятницу".into(), at: Some(4.0) };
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
    fs::write(dir.join("system.wav"), "sound").unwrap();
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

    let note = |question: &str| Note { question: question.into(), answer: "Да".into(), at: None };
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
                    let note = Note { question: format!("{thread}.{note}"), answer: String::new(), at: None };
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
