//! What the user has chosen: it takes effect at once, is on disk at once, and is still there after a restart.

mod common;

use common::Screen;
use echo::app::Action;
use echo::i18n::Language;
use echo::settings_window::Section;
use echo_core::settings::Settings;

fn saved(home: &std::path::Path) -> Settings {
    Settings::load(&home.join("settings.json"))
}

/// A computer where Echo has been used in Russian before.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let settings =
        Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    settings.save(&home.path().join("settings.json")).unwrap();
    home
}

#[test]
fn every_choice_is_kept_and_found_again_after_a_restart() {
    let home = home();
    let mut screen = Screen::start(home.path());

    // What is spoken in the recordings.
    screen.click("Настройки");
    screen.click("Автоматически");
    screen.click("English");
    assert_eq!(saved(home.path()).language.as_deref(), Some("en"), "it is on disk before the window is closed");
    // The processor instead of the graphics card.
    screen.click("Система");
    screen.click("CPU");
    assert!(!saved(home.path()).use_gpu);
    // The language of the window changes while the window is open.
    screen.click("Основные");
    screen.click("Русский");
    screen.click("Deutsch");
    assert_eq!(screen.app().language, Language::German);
    assert!(screen.has("Allgemein") && !screen.has("Основные"), "every text follows at once");
    screen.act(Action::OpenSettings(None));

    screen.click(&Language::German.strings().light_mode.clone());
    assert_eq!(saved(home.path()).dark, Some(false));

    // What the last call was recorded from, and into which project.
    screen.click(&Language::German.strings().mode_live.clone());
    screen.click(&Language::German.strings().whole_system.clone());
    screen.click("zoom.us");
    screen.click(&Language::German.strings().microphone_default.clone());
    screen.click("MacBook Pro Microphone");
    screen.click(&Language::German.strings().no_project.clone());
    screen.click("Работа");
    drop(screen);

    let mut screen = Screen::start(home.path());
    let settings = screen.app().settings.clone();
    assert_eq!(screen.app().language, Language::German);
    assert_eq!((settings.language.as_deref(), settings.use_gpu, settings.dark), (Some("en"), false, Some(false)));
    assert_eq!(settings.call_app.as_deref(), Some("/Applications/zoom.us.app"));
    assert_eq!(settings.microphone.as_deref(), Some("MacBook Pro Microphone"));
    assert_eq!(settings.call_folder.as_deref(), Some("00000000-0000-4000-8000-000000000901"));
    assert_eq!(screen.harness.ctx.theme(), egui::Theme::Light, "the window is light again");
    assert_eq!(screen.names().len(), 7, "and the library is the same one");
}

/// A file that was cut off by a full disk, or edited by hand. Echo has to open, with the library still in its place.
#[test]
fn settings_that_cannot_be_read_do_not_keep_echo_from_opening() {
    for damaged in ["", "{\"uiLanguage\": \"ru\", \"dark\"", "[1, 2, 3]", "\u{0}\u{0}\u{0}"] {
        let home = home();
        std::fs::write(home.path().join("settings.json"), damaged).unwrap();
        let mut screen = Screen::start(home.path());
        assert_eq!(screen.names().len(), 7, "after {damaged:?}");
        // And the next change is saved as if nothing had happened.
        screen.act(Action::SetDark(false));
        assert_eq!(saved(home.path()).dark, Some(false), "after {damaged:?}");
    }
}

/// A key is typed into the settings, and it must end up in the password store of the system and nowhere else.
#[test]
fn a_key_never_reaches_the_settings_file() {
    let home = home();
    let mut screen = Screen::start(home.path());
    // Opening the section checks the connection. For a service with a key that means the password store of this
    // computer and the service itself, and a test asks neither.
    screen.app().ai.lister = |_| Ok(Vec::new());
    screen.app().settings.ai.service = Some("anthropic".into());
    screen.app().ai.key = "sk-ant-very-secret".into();
    screen.act(Action::SaveSettings);
    screen.act(Action::OpenSettings(Some(Section::Ai)));
    screen.act(Action::SaveSettings);
    let on_disk = std::fs::read_to_string(home.path().join("settings.json")).unwrap();
    assert!(on_disk.contains("\"service\": \"anthropic\""), "{on_disk}");
    assert!(!on_disk.contains("very-secret"), "{on_disk}");
    for file in std::fs::read_dir(home.path()).unwrap().flatten().filter(|file| file.path().is_file()) {
        let text = std::fs::read_to_string(file.path()).unwrap_or_default();
        assert!(!text.contains("very-secret"), "{}", file.path().display());
    }
}

/// The folder of the last call may be gone, and the app from the last call may not be running.
#[test]
fn a_remembered_choice_that_is_gone_does_no_harm() {
    let home = tempfile::tempdir().unwrap();
    let settings = Settings {
        ui_language: Some("ru".into()),
        call_folder: Some("a folder that was deleted".into()),
        call_app: Some("/Applications/Skype.app".into()),
        microphone: Some("A headset that is in a drawer".into()),
        setup_done: true,
        ..Settings::default()
    };
    settings.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    screen.click("Эфир");
    assert!(screen.has("Без проекта"), "the project falls back to none");
    assert!(screen.has("Skype"), "the app keeps its place, it may be started in a moment");
    assert!(screen.has("Начать запись"));
}
