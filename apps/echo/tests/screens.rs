//! Draws the real screens without a window. The library is made up, see `fixtures/make-library.mjs`.
//!
//! `ECHO_SCREENS=<folder> cargo test -p echo --test screens` also saves them as pictures.

use std::path::{Path, PathBuf};
use std::time::Duration;

use echo::app::{Access, Action, View};
use echo::record::Live;
use echo::settings_window::Section;
use echo::{EchoApp, i18n::Language};
use echo_capture::{App, TrackStatus};
use echo_core::queue::{Event, Source};
use echo_core::settings::Settings;
use echo_core::tools::Tools;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

struct Screen {
    harness: Harness<'static, EchoApp>,
    _library: tempfile::TempDir,
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for item in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).unwrap();
        }
    }
}

/// What Whisper really said on a computer with Windows.
const FAILURE: &str = r"Whisper could not process this recording: exit code: 0xc0000409
main: processing 'C:\Users\sergey\AppData\Local\Temp\echo-5f0c\track.wav' (96512000 samples, 6032.0 sec), 8 threads, 1 processors, 5 beams + best of 5, lang = auto, task = transcribe, timestamps = 1 ...
whisper_full: VAD is enabled, processing speech segments only
whisper_vad: VAD is enabled, processing speech segments only
whisper_vad_init_from_file_with_params: loading VAD model from 'C:\Users\sergey\OneDrive\????\Echo\models\ggml-silero-v5.1.2.bin'";

impl Screen {
    fn new(dark: bool) -> Self {
        // Pretends that everything is installed. No program is run here.
        let tools = Tools {
            ffmpeg: Some("ffmpeg".into()),
            whisper: Some("whisper-cli".into()),
            model: Some("ggml-large-v3-turbo.bin".into()),
            vad: Some("silero.bin".into()),
        };
        Self::with_tools(dark, tools)
    }

    fn with_tools(dark: bool, tools: Tools) -> Self {
        let library = tempfile::tempdir().unwrap();
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library"), library.path());
        // An empty file is enough for the player to show up. It is never played here.
        let media = library.path().join(".echo/media");
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join(format!("{}.m4a", id(1))), "").unwrap();
        let settings = Settings {
            ui_language: Some("ru".into()),
            dark: Some(dark),
            library_dir: Some(library.path().to_owned()),
            ..Settings::default()
        };
        let theme = if dark { egui::Theme::Dark } else { egui::Theme::Light };
        let builder = Harness::builder().with_size([1300.0, 750.0]).with_pixels_per_point(2.0).with_theme(theme);
        let harness = builder.with_step_dt(0.25).wgpu().build_eframe(|cc| {
            let mut app = EchoApp::with_settings(&cc.egui_ctx, settings, None, tools);
            app.today = Some("2026-12-22".parse().unwrap());
            app.user = "Sergey".into();
            app.sources.frozen = true;
            app.sources.apps = [("Google Chrome", true), ("zoom.us", false), ("Telegram", false)]
                .map(|(name, is_playing)| App { id: format!("/Applications/{name}.app"), name: name.into(), is_playing })
                .to_vec();
            app.sources.microphones = vec!["MacBook Pro Microphone".into()];
            app
        });
        let mut screen = Self { harness, _library: library };
        screen.settle();
        screen
    }

    fn app(&mut self) -> &mut EchoApp {
        self.harness.state_mut()
    }

    /// Lets animations finish. Screens with a clock or a spinner never stop on their own.
    fn settle(&mut self) {
        self.harness.run_steps(6);
        let start = std::time::Instant::now();
        while self.app().is_busy() {
            assert!(start.elapsed() < Duration::from_secs(20), "the library never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.harness.run_steps(6);
    }

    fn act(&mut self, action: Action) {
        self.app().act(action);
        self.settle();
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    fn right_click(&mut self, label: &str) {
        self.harness.get_by_label(label).click_secondary();
        self.settle();
    }

    fn press(&mut self, key: egui::Key) {
        self.harness.key_press(key);
        self.settle();
    }

    fn names(&mut self) -> Vec<String> {
        self.app().entries.iter().map(|entry| entry.file_name.clone()).collect()
    }

    fn save(&mut self, name: &str) {
        let picture = self.harness.render().unwrap();
        assert_eq!((picture.width(), picture.height()), (2600, 1500));
        if let Some(dir) = std::env::var_os("ECHO_SCREENS").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            picture.save(dir.join(format!("{name}.png"))).unwrap();
        }
    }
}

fn id(number: u32) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

fn talking(elapsed: u64) -> Live {
    let mut live = Live {
        elapsed: Duration::from_secs(elapsed),
        call: Some(TrackStatus { level: 0.4, heard: true, received: 1 }),
        microphone: Some(TrackStatus { level: 0.1, heard: true, received: 1 }),
        ..Live::default()
    };
    for bar in 0..64 {
        let wave = |speed: f32, shift: f32| ((bar as f32 * speed + shift).sin().abs() * (bar as f32 * 0.31).cos().abs()).max(0.004);
        live.history[0].push_back(if bar % 23 < 15 { wave(0.9, 0.0) } else { 0.003 });
        live.history[1].push_back(if bar % 23 < 15 { 0.002 } else { wave(1.3, 2.0) * 0.5 });
    }
    live
}

#[test]
fn every_screen_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        screen.save(&format!("drop-{theme}"));
        screen.act(Action::Show(View::Entry(id(1))));
        screen.save(&format!("transcript-{theme}"));
        screen.act(Action::Show(View::Record));
        screen.save(&format!("record-{theme}"));
        screen.app().live = Some(talking(754));
        screen.settle();
        screen.save(&format!("recording-{theme}"));
        screen.app().live = Some(Live { call: Some(TrackStatus::default()), ..talking(15) });
        screen.settle();
        screen.save(&format!("recording-silent-{theme}"));
        screen.app().live = None;
        screen.act(Action::OpenSettings(Some(Section::General)));
        screen.save(&format!("settings-{theme}"));
        screen.act(Action::OpenSettings(Some(Section::System)));
        screen.save(&format!("settings-system-{theme}"));
        screen.act(Action::OpenSettings(None));
        screen.app().sidebar.collapsed = true;
        screen.settle();
        screen.save(&format!("compact-{theme}"));
    }
}

/// macOS holds a program back until the user has answered its question. A named pipe behaves just like that: whoever
/// opens it waits, and nothing is slower or more stubborn.
#[test]
#[cfg(unix)]
fn the_window_works_while_the_library_does_not_answer() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.root().to_owned();
    let stuck = library.join(".echo/00000000-0000-4000-8000-000000000001.json");
    std::fs::remove_file(&stuck).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&stuck).status().unwrap().success());
    screen.app().act(Action::OpenLibrary);
    let start = std::time::Instant::now();
    // Half a second per step on the interface clock.
    screen.harness.run_steps(12);
    assert!(start.elapsed() < Duration::from_secs(5), "the window froze");
    assert!(screen.app().is_busy());
    screen.save("opening-dark");
    assert!(screen.harness.query_by_label("Записать созвон").is_some());
    screen.harness.get_by_label("Записать созвон").click();
    screen.harness.run_steps(4);
    assert_eq!(screen.app().view, View::Record, "everything else can be used");

    // The answer arrives.
    std::fs::write(&stuck, "{}").unwrap();
    screen.settle();
    assert_eq!(screen.names().len(), 6);
}

#[test]
fn a_library_that_cannot_be_opened_says_why() {
    let mut screen = Screen::new(false);
    let file = screen.app().library.root().join("not a folder");
    std::fs::write(&file, "").unwrap();
    screen.app().library = echo_core::Library::at(file);
    screen.act(Action::OpenLibrary);
    screen.save("closed-light");
    assert!(matches!(screen.app().access, Access::Closed(_)));
    assert!(screen.harness.query_by_label("Повторить").is_some());
}

#[test]
fn a_new_computer_is_offered_the_model() {
    let mut screen = Screen::new(true);
    screen.app().tools.model = None;
    screen.settle();
    screen.save("no-model-dark");
    // Not clicked: that would download a real file into the real folder.
    assert!(screen.harness.query_by_label("Скачать модель распознавания (1.6 ГБ)").is_some());
}

#[test]
fn progress_of_a_transcription() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        let segments = screen.app().entry(&id(1)).unwrap().segments[..7].to_vec();
        let ids = ["Вебинар по аналитике.mp4", "Созвон с подрядчиком.m4a"]
            .map(|name| screen.app().add_session_for_test(name, Source::File(name.into())));
        for event in [
            Event::Started,
            Event::Fraction { fraction: 0.42, eta: Some(95) },
            Event::Language("Russian".into()),
            Event::Segments(segments),
        ] {
            screen.app().on_event(&ids[0], event);
        }
        screen.act(Action::Show(View::Session(ids[0].clone())));
        screen.save(&format!("processing-{theme}"));
        screen.app().on_event(&ids[0], Event::Failed(FAILURE.into()));
        screen.settle();
        screen.save(&format!("failed-{theme}"));
    }
}

/// `cargo test -p echo --test screens -- --ignored`. The test film shows a running counter of seconds.
#[test]
#[ignore = "needs ffmpeg and a sound device"]
fn the_picture_follows_the_sound() {
    let tools = Tools::find();
    let mut screen = Screen::with_tools(true, tools.clone());
    let film = screen.app().library.media_dir().join(format!("{}.mov", id(5)));
    let made = std::process::Command::new(tools.ffmpeg.unwrap())
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=60:size=1280x720:rate=30"])
        .args(["-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-shortest", "-pix_fmt", "yuv420p"])
        .arg(film)
        .status();
    assert!(made.unwrap().success());
    screen.act(Action::Show(View::Entry(id(5))));
    let wait = |screen: &mut Screen, seconds: u64| {
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        while std::time::Instant::now() < end {
            screen.harness.step();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&mut screen, 1);
    screen.save("video-paused");
    screen.harness.key_press(egui::Key::Space);
    wait(&mut screen, 1);
    for _ in 0..3 {
        screen.harness.key_press(egui::Key::ArrowRight);
        screen.harness.step();
    }
    wait(&mut screen, 2);
    screen.click("Увеличить видео");
    wait(&mut screen, 1);
    screen.save("video-playing");
}

#[test]
fn the_main_path_works_by_clicking() {
    let mut screen = Screen::new(true);
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(screen.app().view, View::Entry(id(1)));
    screen.click("Записать созвон");
    assert_eq!(screen.app().view, View::Record);
    screen.click("Echo");
    assert_eq!(screen.app().view, View::Drop);
    screen.click("Работа");
    screen.click("Скрыть панель");
    assert!(screen.app().sidebar.collapsed);
    screen.click("Показать панель");
    screen.click("Настройки");
    screen.click("Система");
    assert_eq!(screen.app().settings_section, Some(Section::System));
}

#[test]
fn an_entry_can_be_renamed_tagged_moved_and_deleted_from_its_menu() {
    let mut screen = Screen::new(true);
    screen.right_click("Голосовая заметка.m4a");
    screen.save("menu-dark");
    screen.click("Переименовать");
    // The old name without the extension is selected, so typing replaces just that.
    screen.harness.event(egui::Event::Text("Идея для лендинга".into()));
    screen.settle();
    screen.press(egui::Key::Enter);
    assert!(screen.names().contains(&"Идея для лендинга.m4a".to_owned()), "{:?}", screen.names());

    screen.right_click("Идея для лендинга.m4a");
    screen.click("Теги");
    // The first match is the chip above the list, the second is in the menu.
    screen.harness.get_all_by_label("важное").last().unwrap().click();
    screen.settle();
    assert_eq!(screen.app().entry(&id(3)).unwrap().tag_ids, [id(803), id(801)]);
    screen.press(egui::Key::Escape);

    screen.right_click("Идея для лендинга.m4a");
    screen.click("Переместить в папку");
    screen.harness.get_all_by_label("Учёба").last().unwrap().click();
    screen.settle();
    assert_eq!(screen.app().entry(&id(3)).unwrap().folder_id, Some(id(903)));

    screen.right_click("Идея для лендинга.m4a");
    screen.click("Удалить");
    screen.save("delete-dark");
    screen.click("Отмена");
    assert_eq!(screen.names().len(), 7, "backing out deletes nothing");
    screen.right_click("Идея для лендинга.m4a");
    screen.click("Удалить");
    screen.click("Удалить");
    assert_eq!(screen.names().len(), 6);
    assert!(screen.app().library.entry(&id(3)).is_err());
}

#[test]
fn folders_can_be_made_and_searching_narrows_the_list() {
    let mut screen = Screen::new(false);
    screen.click("Новая папка");
    screen.harness.event(egui::Event::Text("Клиенты".into()));
    screen.settle();
    screen.press(egui::Key::Enter);
    assert!(screen.app().meta.folders.iter().any(|folder| folder.name == "Клиенты"));
    assert!(screen.app().library.root().join("Клиенты").is_dir());

    screen.app().sidebar.search = "интервью".into();
    screen.settle();
    assert!(screen.harness.query_by_label("Планёрка.wav").is_none());
    assert!(screen.harness.query_by_label("Интервью с пользователем.m4a").is_some());
}

/// The whole way from a file to a text, with the real Whisper. The Mac speaks the test phrase itself.
#[test]
#[ignore = "needs a Mac with ffmpeg, whisper-cli, a model and the Milena voice"]
fn a_dropped_file_becomes_a_transcript() {
    let mut screen = Screen::with_tools(true, Tools::find());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Проверка.aiff");
    let phrase = "Мне важно, чтобы это работало одинаково на всех компьютерах.";
    let said = std::process::Command::new("say").args(["-v", "Milena", "-o"]).arg(&file).arg(phrase).status();
    assert!(said.unwrap().success());
    let sound = file.with_extension("wav");
    let ffmpeg = screen.app().tools.ffmpeg.clone().unwrap();
    std::process::Command::new(ffmpeg).args(["-v", "error", "-i"]).arg(&file).arg(&sound).status().unwrap();

    screen.act(Action::AddFiles(vec![sound]));
    let start = std::time::Instant::now();
    while !matches!(screen.app().view, View::Entry(_)) {
        assert!(start.elapsed() < Duration::from_secs(90), "took too long");
        std::thread::sleep(Duration::from_millis(50));
        screen.harness.step();
    }
    println!("done after {:?}", start.elapsed());
    let entry = screen.app().entries[0].clone();
    assert_eq!(entry.file_name, "Проверка.wav");
    assert_eq!(entry.detected_language.as_deref(), Some("Russian"));
    assert_eq!(entry.segments[0].text, phrase);
}

#[test]
fn every_language_fits_every_screen() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(false);
        screen.app().language = language;
        screen.settle();
        screen.save(&format!("lang-{code}-drop"));
        screen.act(Action::Show(View::Record));
        screen.save(&format!("lang-{code}-record"));
    }
}
