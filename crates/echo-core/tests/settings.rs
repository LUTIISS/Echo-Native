//! The preferences on disk. People keep this file for years, so every version has to read what an earlier one wrote.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use echo_core::settings::{
    AiSettings, BarSettings, DictationGesture, DictationSettings, Models, Navigation, Settings, default_library_dir,
};

/// The file of a user who has changed everything, as version 0.2.0 writes it.
const WRITTEN_BY_0_2_0: &str = r#"{
  "uiLanguage": "ru",
  "language": "de",
  "dark": true,
  "useGpu": false,
  "libraryDir": "/Users/me/Записи Echo",
  "callApp": "com.google.Chrome",
  "microphone": "MacBook Pro Microphone",
  "callFolder": "5f0c2d1e-0000-4000-8000-000000000901",
  "liveText": false,
  "ai": {
    "service": "Ollama",
    "models": {
      "Claude": {
        "hints": "claude-opus-5-5",
        "summary": null
      },
      "Ollama": {
        "hints": "gemma3:1b",
        "summary": "gemma3:4b"
      }
    },
    "address": "http://localhost:11434/v1",
    "autoHints": false,
    "autoSummary": false
  }
}"#;

fn everything_changed() -> Settings {
    // Version 0.2.0 had no model of its own for answers: the one for hints wrote them, and still does.
    let models = |hints: &str, summary: Option<&str>| Models {
        hints: Some(hints.into()),
        summary: summary.map(Into::into),
        answers: None,
    };
    Settings {
        ui_language: Some("ru".into()),
        language: Some("de".into()),
        dark: Some(true),
        use_gpu: false,
        library_dir: Some(PathBuf::from("/Users/me/Записи Echo")),
        call_app: Some("com.google.Chrome".into()),
        microphone: Some("MacBook Pro Microphone".into()),
        call_folder: Some("5f0c2d1e-0000-4000-8000-000000000901".into()),
        live_text: false,
        // Version 0.2.0 did not have the first steps, so whoever comes from it sees them once, and the tour after
        // them.
        setup_done: false,
        tour_seen: false,
        // Nor could the navigation be moved. It is where the new window has it by itself.
        navigation: Navigation::Left,
        // And it had no control bar: that one begins as a new computer has it, and the window is not hidden.
        bar: BarSettings::default(),
        hide_window: false,
        // Nor keys for the whole computer: they work, as on a new computer.
        global_keys: true,
        // Nor dictation: it is off until somebody switches it on, as on a new computer.
        dictation: DictationSettings::default(),
        ai: AiSettings {
            service: Some("Ollama".into()),
            models: BTreeMap::from([
                ("Claude".to_owned(), models("claude-opus-5-5", None)),
                ("Ollama".to_owned(), models("gemma3:1b", Some("gemma3:4b"))),
            ]),
            address: Some("http://localhost:11434/v1".into()),
            auto_hints: false,
            auto_summary: false,
            // Version 0.2.0 knew nothing of the analysis of a call. Whoever comes from there has it switched on.
            auto_analysis: true,
        },
    }
}

/// A field with a new name would be read as if the user had never set it, and nobody would notice.
#[test]
fn the_file_of_version_0_2_0_is_read_field_by_field() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let settings = Settings::load(&file);
    assert_eq!(settings, everything_changed());

    // And what is written now can be read by 0.2.0: every field it knows is there, under its name.
    settings.save(&file).unwrap();
    let before: serde_json::Value = serde_json::from_str(WRITTEN_BY_0_2_0).unwrap();
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert!(holds(&after, &before), "{after:#}");
}

/// Whether `file` has everything that `expected` has. Fields may be added, never renamed or dropped.
fn holds(file: &serde_json::Value, expected: &serde_json::Value) -> bool {
    match (file, expected) {
        (serde_json::Value::Object(file), serde_json::Value::Object(expected)) => {
            expected.iter().all(|(key, expected)| file.get(key).is_some_and(|value| holds(value, expected)))
        }
        _ => file == expected,
    }
}

/// The navigation of the window is on the left unless the user has moved it. A file from before that choice, or
/// one that names a place this version does not know, leaves it there and keeps everything else.
#[test]
fn the_place_of_the_navigation_is_kept_and_an_old_file_has_it_on_the_left() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("navigation"), "the old file knows nothing of it");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert_eq!(settings.navigation, Navigation::Left);

    settings.navigation = Navigation::Top;
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["navigation"], "top", "under a name that the next version can rely on");
    assert_eq!(Settings::load(&file), settings);
    settings.navigation = Navigation::Left;
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file).navigation, Navigation::Left, "and back");

    for odd in ["\"bottom\"", "\"Top\"", "1", "null", "[\"top\"]"] {
        fs::write(&file, WRITTEN_BY_0_2_0.replacen('{', &format!("{{\n  \"navigation\": {odd},"), 1)).unwrap();
        assert_eq!(Settings::load(&file), everything_changed(), "after {odd}");
    }
}

/// A service remembers a model for answers next to those for hints and summaries. A file from before knows none,
/// and until somebody chooses one the file says nothing about it, so that it stays what version 0.2.0 wrote.
#[test]
fn the_model_for_answers_is_kept_and_a_file_without_one_is_written_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("answers"), "the old file knows nothing of it");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert!(settings.ai.models.values().all(|models| models.answers.is_none()));
    settings.save(&file).unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains("answers"), "nothing is added that nobody has chosen");

    settings.ai.models.get_mut("Claude").unwrap().answers = Some("claude-sonnet-5".into());
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["ai"]["models"]["Claude"]["answers"], "claude-sonnet-5");
    assert_eq!(written["ai"]["models"]["Claude"]["hints"], "claude-opus-5-5", "the hints keep their model");
    assert!(written["ai"]["models"]["Ollama"].get("answers").is_none(), "and another service knows nothing of it");
    assert_eq!(Settings::load(&file), settings);
    // Everything that 0.2.0 has written is still there for it.
    let before: serde_json::Value = serde_json::from_str(WRITTEN_BY_0_2_0).unwrap();
    assert!(holds(&written, &before), "{written:#}");
}

/// Whether a call is analysed by itself is a switch of its own. A file from before knows nothing of it and has it on,
/// and a "no" is kept.
#[test]
fn the_switch_for_the_analysis_of_a_call_is_kept_and_an_old_file_has_it_on() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("autoAnalysis"), "the old file knows nothing of it");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert!(settings.ai.auto_analysis && !settings.ai.auto_summary, "on, whatever the switch for summaries says");
    settings.ai.auto_analysis = false;
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["ai"]["autoAnalysis"], false, "under a name that the next version can rely on");
    assert_eq!(Settings::load(&file), settings);
    // Everything that 0.2.0 has written is still there for it.
    let before: serde_json::Value = serde_json::from_str(WRITTEN_BY_0_2_0).unwrap();
    assert!(holds(&written, &before), "{written:#}");
}

#[test]
fn a_new_computer_starts_with_these() {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings::load(&dir.path().join("Нет такой папки").join("settings.json"));
    assert_eq!(settings, Settings::default());
    assert!(settings.use_gpu && settings.live_text && settings.ai.auto_hints && settings.ai.auto_summary);
    assert!(settings.ai.auto_analysis, "a call is analysed after it, unless somebody says no");
    assert!(settings.ai.service.is_none(), "nothing is sent anywhere until the user chooses a service");
    assert!(settings.ui_language.is_none() && settings.language.is_none() && settings.dark.is_none());
    assert!(settings.microphone.is_none() && settings.call_app.is_none() && settings.call_folder.is_none());
    assert_eq!(settings.navigation, Navigation::Left);
    // Nobody has said whether the bar of a call is to be kept out of a shared screen, so the window decides by
    // what the system does. The window of Echo is not kept out.
    assert_eq!(settings.bar, BarSettings { place: None, expanded: false, stays_closed: false, hidden: None });
    assert!(!settings.hide_window);
    assert!(settings.global_keys, "the keys work until somebody switches them off");
    assert!(!settings.setup_done && !settings.tour_seen, "the first steps and the tour are still to come");
    assert_eq!(settings.library_dir(), default_library_dir());
    assert!(default_library_dir().ends_with(PathBuf::from("Documents").join("EchoTranscripts")));
    assert!(!dir.path().join("Нет такой папки").exists(), "reading settings makes no files");
}

#[test]
fn damaged_settings_do_not_stop_echo_and_are_not_touched_by_reading() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let damaged: [&[u8]; 7] =
        [b"", b"   \n", b"{ \"dark\": tr", b"[]", b"null", b"\"ru\"", b"\xff\xfe{\x00\"\x00d\x00a\x00r\x00k\x00"];
    for content in damaged {
        fs::write(&file, content).unwrap();
        assert_eq!(Settings::load(&file), Settings::default(), "{:?}", String::from_utf8_lossy(content));
        assert_eq!(fs::read(&file).unwrap(), content);
    }
    // A folder where the file should be.
    assert_eq!(Settings::load(dir.path()), Settings::default());
}

#[test]
fn settings_of_another_version_keep_what_they_say() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    // An older one knew less, a newer one knows more.
    let written = r#"{"dark": false, "useGpu": false, "ai": {"service": "Claude"}, "notYetInvented": {"a": [1, 2]}}"#;
    fs::write(&file, written).unwrap();
    let settings = Settings::load(&file);
    let expected = Settings {
        dark: Some(false),
        use_gpu: false,
        ai: AiSettings { service: Some("Claude".into()), ..AiSettings::default() },
        ..Settings::default()
    };
    assert_eq!(settings, expected);
    assert!(
        settings.live_text && settings.ai.auto_hints,
        "what the file does not mention stays as a new computer has it"
    );
}

#[test]
fn saving_makes_the_folder_and_replaces_the_file_whole() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Application Support").join("Эхо");
    let file = folder.join("settings.json");
    let mut settings = everything_changed();
    // A path as Windows writes it, with a space and letters of two alphabets.
    settings.library_dir = Some(PathBuf::from(r"C:\Users\Матвей\Documents\Мои записи"));
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file), settings);
    assert_eq!(settings.library_dir(), PathBuf::from(r"C:\Users\Матвей\Documents\Мои записи"));

    settings.microphone = Some(String::new());
    settings.ai.models.clear();
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file), settings);
    let files: Vec<_> = fs::read_dir(&folder).unwrap().flatten().map(|file| file.file_name()).collect();
    assert_eq!(files, ["settings.json"], "nothing half-written is left next to it");

    // No place to write to: the settings in memory are what counts, and the file stays as it was.
    let blocked = file.join("settings.json");
    assert!(Settings::default().save(&blocked).is_err());
    assert_eq!(Settings::load(&file), settings);
}

/// Another version may write one choice in a way that this one cannot read. That choice falls back to what it is
/// without anybody choosing. Everything else stays: above all the folder of the library, without which Echo would
/// open an empty one.
#[test]
fn one_choice_that_cannot_be_read_does_not_cost_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let whole = everything_changed();
    type Lost = Box<dyn Fn(&mut Settings)>;
    let cases: [(&str, &str, Lost); 5] = [
        ("\"dark\": true", "\"dark\": \"yes\"", Box::new(|settings| settings.dark = None)),
        ("\"useGpu\": false", "\"useGpu\": 0", Box::new(|settings| settings.use_gpu = true)),
        ("\"liveText\": false", "\"liveText\": {}", Box::new(|settings| settings.live_text = true)),
        ("\"autoHints\": false", "\"autoHints\": \"never\"", Box::new(|settings| settings.ai.auto_hints = true)),
        ("\"language\": \"de\"", "\"language\": [\"de\", \"en\"]", Box::new(|settings| settings.language = None)),
    ];
    for (written, odd, expected) in cases {
        assert!(WRITTEN_BY_0_2_0.contains(written), "{written}");
        fs::write(&path, WRITTEN_BY_0_2_0.replace(written, odd)).unwrap();
        let mut wanted = whole.clone();
        expected(&mut wanted);
        assert_eq!(Settings::load(&path), wanted, "after {odd}");
    }
    // The whole part about models is something else by now. The rest is still there.
    fs::write(&path, WRITTEN_BY_0_2_0.replace("\"address\": \"http://localhost:11434/v1\"", "\"address\": 11434"))
        .unwrap();
    let read = Settings::load(&path);
    assert_eq!(read.ai.address, None);
    assert_eq!((read.ai.service.as_deref(), read.library_dir), (Some("Ollama"), whole.library_dir));
}

/// The control bar of a call is found where it was left, and as it was left: open or closed, hidden from a shared
/// screen or not. A file from before the bar, or one with a place that is no place, begins like a new computer.
#[test]
fn the_bar_of_a_call_is_kept_as_it_was_left_and_an_old_file_has_it_as_a_new_computer() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("bar") && !WRITTEN_BY_0_2_0.contains("hideWindow"), "the old file knows none");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert_eq!((settings.bar.clone(), settings.hide_window), (BarSettings::default(), false));

    settings.bar = BarSettings { place: Some([1180.5, 64.0]), expanded: true, stays_closed: true, hidden: Some(false) };
    settings.hide_window = true;
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    // Under names that the next version can rely on.
    let names = serde_json::json!({"place": [1180.5, 64.0], "expanded": true, "staysClosed": true, "hidden": false});
    assert_eq!(written["bar"], names);
    assert_eq!(written["hideWindow"], true);
    assert_eq!(Settings::load(&file), settings);

    // One part of the bar that cannot be read falls back alone. The rest of the bar and of the file stays.
    type Lost = Box<dyn Fn(&mut Settings)>;
    let cases: [(&str, &str, Lost); 6] = [
        ("[1180.5, 64.0]", "\"top right\"", Box::new(|settings| settings.bar.place = None)),
        ("[1180.5, 64.0]", "[1180.5]", Box::new(|settings| settings.bar.place = None)),
        ("[1180.5, 64.0]", "[null, null]", Box::new(|settings| settings.bar.place = None)),
        ("\"expanded\": true", "\"expanded\": \"yes\"", Box::new(|settings| settings.bar.expanded = false)),
        ("\"staysClosed\": true", "\"staysClosed\": 1", Box::new(|settings| settings.bar.stays_closed = false)),
        ("\"hidden\": false", "\"hidden\": 0", Box::new(|settings| settings.bar.hidden = None)),
    ];
    let good = String::from_utf8(fs::read(&file).unwrap()).unwrap();
    for (written, odd, expected) in cases {
        let spaced = good.replace("[\n      1180.5,\n      64.0\n    ]", "[1180.5, 64.0]");
        assert!(spaced.contains(written), "{written} in {spaced}");
        fs::write(&file, spaced.replace(written, odd)).unwrap();
        let mut wanted = settings.clone();
        expected(&mut wanted);
        assert_eq!(Settings::load(&file), wanted, "after {odd}");
    }
    // A bar that is something else altogether by now, and a switch that is no switch.
    fs::write(&file, good.replace("\"hideWindow\": true", "\"hideWindow\": \"always\"")).unwrap();
    assert_eq!(Settings::load(&file), Settings { hide_window: false, ..settings.clone() });
    let without_bar = serde_json::json!({"dark": true, "bar": [1, 2], "useGpu": false});
    fs::write(&file, without_bar.to_string()).unwrap();
    let expected = Settings { dark: Some(true), use_gpu: false, ..Settings::default() };
    assert_eq!(Settings::load(&file), expected);
}

/// The keys that work in any program are on until the user switches them off, also for whoever comes from a
/// version that did not have them.
#[test]
fn the_keys_for_the_whole_computer_work_until_they_are_switched_off_and_that_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("globalKeys"), "the old file does not know them");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert!(settings.global_keys);
    settings.global_keys = false;
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["globalKeys"], false, "under a name that the next version can rely on");
    assert!(!Settings::load(&file).global_keys);
    // A value that is neither yes nor no falls back alone, to what a new computer has.
    let good = fs::read_to_string(&file).unwrap();
    fs::write(&file, good.replace("\"globalKeys\": false", "\"globalKeys\": \"some\"")).unwrap();
    assert_eq!(Settings::load(&file), Settings { global_keys: true, ..settings });
}

/// The version before this one wrote `"hide": true` into the bar of every file it saved, whether anybody had
/// touched the switch or not. Taken for a choice, it would ask a system for something that system does not do. So
/// what the user says has a name of its own, and the old one counts as nothing said.
#[test]
fn what_the_user_says_about_hiding_the_bar_is_kept_and_what_an_older_version_wrote_by_itself_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    for (written, said) in [
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true, "hide": true}}"#, None),
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true, "hide": false}}"#, None),
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true}}"#, None),
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true, "hidden": null}}"#, None),
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true, "hidden": true, "hide": false}}"#, Some(true)),
        (r#"{"bar": {"place": [10.0, 20.0], "expanded": true, "hidden": false, "hide": true}}"#, Some(false)),
    ] {
        fs::write(&file, written).unwrap();
        let settings = Settings::load(&file);
        let bar = BarSettings { place: Some([10.0, 20.0]), expanded: true, stays_closed: false, hidden: said };
        assert_eq!(settings.bar, bar, "{written}");
        // Saved again, the old name is gone, and what was said is still said.
        settings.save(&file).unwrap();
        let on_disk = fs::read_to_string(&file).unwrap();
        assert!(!on_disk.contains("\"hide\""), "{on_disk}");
        assert_eq!(Settings::load(&file).bar, bar, "{written}");
    }
}

/// Dictation listens to keys, so nothing about it is on before somebody has said so. And a file that says something
/// this version cannot read costs that one choice and no other.
#[test]
fn dictation_is_off_until_somebody_switches_it_on_and_its_choices_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    assert!(!WRITTEN_BY_0_2_0.contains("dictation"), "the old file does not know it");
    fs::write(&file, WRITTEN_BY_0_2_0).unwrap();
    let mut settings = Settings::load(&file);
    assert_eq!(settings.dictation, DictationSettings { enabled: false, gesture: None, paste: false, strip: false });
    assert_eq!(Settings::default().dictation, settings.dictation);

    settings.dictation =
        DictationSettings { enabled: true, gesture: Some(DictationGesture::HoldRightOption), paste: true, strip: true };
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let on_disk = serde_json::json!({"enabled": true, "gesture": "holdRightOption", "paste": true, "strip": true});
    assert_eq!(written["dictation"], on_disk);
    assert_eq!(Settings::load(&file), settings);

    // A gesture of a later version: the switch and the rest are kept, and so is everything around them.
    let later = fs::read_to_string(&file).unwrap().replace("holdRightOption", "tapTheNose");
    fs::write(&file, later).unwrap();
    let read = Settings::load(&file);
    assert_eq!(read.dictation, DictationSettings { gesture: None, ..settings.dictation.clone() });
    assert_eq!((read.language, read.use_gpu), (settings.language, settings.use_gpu));
}

/// The tour of the window is shown once, to somebody new. A file from before the tour does not mention it: if
/// its first steps are done, its user knows Echo and is not shown around. If they are not, the tour is still to
/// come, after them.
#[test]
fn the_tour_is_seen_by_whoever_used_an_earlier_version_and_not_by_somebody_new() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let read = |written: &str| {
        fs::write(&file, written).unwrap();
        Settings::load(&file)
    };
    assert!(read(r#"{"setupDone": true, "dark": true}"#).tour_seen, "an earlier version, in use");
    assert!(!read(r#"{"setupDone": false}"#).tour_seen, "an earlier version, never set up");
    assert!(!read(r#"{"dark": true}"#).tour_seen, "a version from before the first steps");
    // What this version has written counts as it is written, whatever the first steps say.
    assert!(!read(r#"{"setupDone": true, "tourSeen": false}"#).tour_seen, "not shown yet");
    assert!(read(r#"{"setupDone": false, "tourSeen": true}"#).tour_seen, "shown, and the first steps brought back");

    // Shown once, it stays shown: the file says so under its name, and the next start reads it.
    let settings = Settings { setup_done: true, tour_seen: true, ..Settings::default() };
    settings.save(&file).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["tourSeen"], true);
    assert_eq!(Settings::load(&file), settings);
    // And a file that has nothing else right about it still does not show the tour to a user of long standing.
    let odd = r#"{"setupDone": true, "dark": "yes", "ai": {"address": 11434}}"#;
    let rescued = read(odd);
    assert!(rescued.setup_done && rescued.tour_seen && rescued.dark.is_none());
}
