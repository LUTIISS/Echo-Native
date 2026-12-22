use std::fs;
use std::path::Path;

use echo_core::library::{Library, new_recording_dir};
use echo_core::model::EntryKind;
use echo_core::{Entry, Recording};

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

fn text_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".txt"))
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
    let recording = Recording {
        dir: new_recording_dir(&library, "Созвон").unwrap(),
        name: "Созвон".into(),
        created_at: "2026-12-22T09:30:00.000Z".into(),
        app: None,
    };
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
    let recording = Recording {
        dir: dir.clone(),
        name: "Созвон".into(),
        created_at: "2026-12-22T09:30:00.000Z".into(),
        app: Some("Google Chrome".into()),
    };
    recording.save_note().unwrap();
    assert!(Recording::unfinished(&library).is_empty(), "a note without tracks is not a call");
    fs::write(dir.join("system.wav"), "sound").unwrap();
    assert_eq!(Recording::unfinished(&library), [recording]);
    // A second call with the same name gets a folder of its own.
    assert_eq!(new_recording_dir(&library, "Созвон").unwrap().file_name().unwrap(), "Созвон 2");
}
