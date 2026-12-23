//! Draws the real screens without a window. The library is made up, see `fixtures/make-library.mjs`.
//!
//! `ECHO_SCREENS=<folder> cargo test -p echo --test screens` also saves them as pictures.

use std::path::{Path, PathBuf};
use std::time::Duration;

use echo::ai::State;
use echo::app::{Access, Action, Before, View};
use echo::record::Live;
use echo::settings_window::Section;
use echo::study::{Answer, Study, Tab};
use echo::talk::{self, Hint, Talk};
use echo::{EchoApp, i18n::Language, project_window};
use echo_ai::chat::{Model, Problem};
use echo_capture::{App, TrackStatus};
use echo_core::live::Text;
use echo_core::model::Folder;
use echo_core::queue::{Event, Source};
use echo_core::settings::Settings;
use echo_core::tools::Tools;
use echo_core::{Note, Recording, Summary};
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

/// Stands in for Claude Code, so that no test uses anybody's subscription. It answers every message in two pieces.
#[cfg(unix)]
const CLAUDE: &str = r##"#!/bin/sh
[ "$1" = auth ] && { echo '{"loggedIn": true}'; exit; }
say() { printf '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"%s"}}}\n' "$1"; }
while read -r line; do
    say '## Кратко\nВсё '
    say 'решили. [00:01]\n- [ ] Сделать макеты'
    echo '{"type":"result","is_error":false}'
done
"##;

/// The same for Windows, where npm installs Claude Code as a .cmd file that starts the real program.
#[cfg(windows)]
const CLAUDE_CMD: &str = "@echo off\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0claude.ps1\" %*\r\n";
#[cfg(windows)]
const CLAUDE: &str = r##"[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
if ($args[0] -eq 'auth') { [Console]::Out.WriteLine('{"loggedIn": true}'); exit }
function Say($text) {
    [Console]::Out.WriteLine('{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"' + $text + '"}}}')
}
while ($null -ne [Console]::In.ReadLine()) {
    Say '## Кратко\nВсё '
    Say 'решили. [00:01]\n- [ ] Сделать макеты'
    [Console]::Out.WriteLine('{"type":"result","is_error":false}')
}
"##;

fn use_stand_ins() {
    echo_ai::program::STAND_INS.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(dir.join("claude"), CLAUDE).unwrap();
            std::fs::set_permissions(dir.join("claude"), PermissionsExt::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        {
            std::fs::write(dir.join("claude.cmd"), CLAUDE_CMD).unwrap();
            // Without this mark PowerShell reads a script in the code page of the system.
            std::fs::write(dir.join("claude.ps1"), format!("\u{feff}{CLAUDE}")).unwrap();
        }
        dir
    });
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
            live: Some("whisper-live".into()),
            model: Some("ggml-large-v3-turbo.bin".into()),
            vad: Some("silero.bin".into()),
        };
        Self::with_tools(dark, tools)
    }

    fn with_tools(dark: bool, tools: Tools) -> Self {
        use_stand_ins();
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
                .map(|(name, is_playing)| App {
                    id: format!("/Applications/{name}.app"),
                    name: name.into(),
                    is_playing,
                })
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

    /// Goes on drawing until something has happened on another thread.
    fn wait(&mut self, what: &str, mut happened: impl FnMut(&mut EchoApp) -> bool) {
        let start = std::time::Instant::now();
        while !happened(self.app()) {
            assert!(start.elapsed() < Duration::from_secs(20), "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.harness.step();
        }
        self.settle();
    }

    fn names(&mut self) -> Vec<String> {
        self.app().entries.iter().map(|entry| entry.file_name.clone()).collect()
    }

    fn save(&mut self, name: &str) {
        let picture = self.save_any(name);
        assert_eq!((picture.width(), picture.height()), (2600, 1500));
    }

    /// Also for windows of another size.
    fn save_any(&mut self, name: &str) -> image::RgbaImage {
        let picture = self.harness.render().unwrap();
        if let Some(dir) = std::env::var_os("ECHO_SCREENS").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            picture.save(dir.join(format!("{name}.png"))).unwrap();
        }
        picture
    }
}

fn id(number: u32) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

fn talking(elapsed: u64) -> Live {
    let mut live = Live {
        elapsed: Duration::from_secs(elapsed),
        call: Some(TrackStatus { level: 0.4, heard: true, ..TrackStatus::default() }),
        microphone: Some(TrackStatus { level: 0.1, heard: true, ..TrackStatus::default() }),
        ..Live::default()
    };
    for bar in 0..64 {
        let wave = |speed: f32, shift: f32| {
            ((bar as f32 * speed + shift).sin().abs() * (bar as f32 * 0.31).cos().abs()).max(0.004)
        };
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
        let lost = Some(TrackStatus { heard: true, lost: true, ..TrackStatus::default() });
        screen.app().live = Some(Live { microphone: lost, ..talking(15) });
        screen.settle();
        screen.save(&format!("recording-lost-{theme}"));
        screen.app().live = None;
        // Windows does not let Echo use the microphone.
        (screen.app().sources.error, screen.app().sources.is_denied) = (Some("denied".into()), true);
        screen.settle();
        screen.save(&format!("record-denied-{theme}"));
        assert!(screen.harness.query_by_label("Открыть настройки системы").is_some());
        (screen.app().sources.error, screen.app().sources.is_denied) = (None, false);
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

const SUMMARY: &str = "## Кратко
Обсудили редизайн карточки товара. В релиз берём первый вариант, второй проверим на небольшой группе.

## Решения
- Берём первый вариант: цена и кнопка всегда на экране. [15:46]
- Галерея листается прямо в карточке. [09:51]

## Задачи
- [x] Я готовлю макеты и **список вопросов** для теста к четвергу. [17:44]
- [ ] Поправить два оттенка серых подписей и пройти проверку контраста. [21:41]
- [ ] Разработка: неделя, ещё два дня на проверку. [23:39]

## Открытые вопросы
- Не решили, кто набирает группу для теста второго варианта. [15:46, 25:37]";

/// The state of an entry after a call in which everything has worked.
fn with_summary(screen: &mut Screen) {
    let library = screen.app().library.clone();
    let summary =
        Summary { text: SUMMARY.into(), model: "Claude Opus".into(), created_at: "2026-12-22T17:05:00Z".into() };
    library.set_summary(&id(1), summary).unwrap();
    let notes = [
        (
            "А что с фотографиями?",
            "Галерея теперь листается прямо в карточке.\n\n- Открывается крупно по нажатию\n- Картинки грузятся по одной",
            Some(571.0),
        ),
        (
            "Какие задачи на мне?",
            "Две:\n\n1. Макеты и список вопросов для теста **к четвергу** [17:44]\n2. Поправить два оттенка [21:41]",
            None,
        ),
    ];
    for (question, answer, at) in notes {
        library.add_note(&id(1), Note { question: question.into(), answer: answer.into(), at }).unwrap();
    }
    screen.act(Action::OpenLibrary);
}

fn connected(screen: &mut Screen) {
    let models = [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];
    let app = screen.app();
    app.settings.ai.service = Some("claude".into());
    app.ai.state = State::Ready(models.map(|(id, name)| Model { id: id.into(), name: name.into() }).to_vec());
}

fn call_text(screen: &mut Screen) -> Text {
    let mut phrases = screen.app().entry(&id(1)).unwrap().segments[..8].to_vec();
    for (index, phrase) in phrases.iter_mut().enumerate() {
        phrase.start_time = 690.0 + index as f64 * 8.0;
    }
    let drafts = [String::new(), "Тогда берём первый вариант, а второй давайте".to_owned()];
    Text { is_ready: true, phrases, drafts, ..Text::default() }
}

#[test]
fn a_call_with_text_and_hints() {
    let answer = "Первая картинка грузится сразу, остальные по мере листания. Страница откроется даже быстрее, чем сейчас.\n\n\
                  - Сейчас все фотографии грузятся сразу\n- Можно спросить, какая скорость для них приемлема";
    let earlier = "Главное: цена и кнопка всегда на экране, даже когда человек листает отзывы.";
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        let text = call_text(&mut screen);
        let heard = |question: &str| talk::Kind::Heard(question.into());
        let hints = |state| {
            vec![
                Hint::for_test(heard("Что меняется для покупателя?"), 706.0, earlier, talk::State::Done),
                Hint::for_test(heard("А это не замедлит загрузку страницы?"), 748.0, answer, state),
            ]
        };
        screen.app().view = View::Record;
        screen.app().live = Some(talking(754));
        screen.app().talk = Some(Talk::for_test(text.clone(), hints(talk::State::Done), None));
        screen.settle();
        screen.save(&format!("call-{theme}"));
        assert!(screen.harness.query_by_label("Подсказать").is_some());

        let failed = talk::State::Failed(Problem::Said("You've hit your session limit, resets 6pm".into()));
        screen.app().talk = Some(Talk::for_test(text.clone(), hints(failed), None));
        screen.app().live = Some(Live { call: Some(TrackStatus::default()), ..talking(754) });
        screen.settle();
        screen.save(&format!("call-problem-{theme}"));

        screen.app().talk = Some(Talk::for_test(text.clone(), hints(talk::State::Writing), None));
        screen.app().mini = Some(Before { size: echo::app::SIZE, position: None, maximized: false });
        screen.harness.set_size(egui::vec2(400.0, 620.0));
        screen.settle();
        screen.save_any(&format!("call-mini-{theme}"));
    }
}

#[test]
fn a_call_before_anything_is_said_or_connected() {
    let mut screen = Screen::new(true);
    screen.app().view = View::Record;
    screen.app().live = Some(talking(2));
    screen.app().talk = Some(Talk::for_test(Text::default(), Vec::new(), None));
    screen.settle();
    screen.save("call-empty-dark");
    screen.click("Подключить");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
    screen.save("settings-ai-none-dark");
}

#[test]
fn a_recording_can_be_summed_up_and_questioned() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        with_summary(&mut screen);
        screen.act(Action::Show(View::Entry(id(1))));
        screen.click("Итоги");
        assert_eq!(screen.app().tab, Tab::Summary);
        screen.save(&format!("summary-{theme}"));
        // Checking a task changes the text of the summary, here and on disk.
        // The box comes after the text that names it.
        screen.harness.get_all_by_label_contains("Поправить два оттенка").last().unwrap().click();
        screen.settle();
        let saved = screen.app().library.entry(&id(1)).unwrap().summary.unwrap().text;
        assert!(saved.contains("- [x] Поправить два оттенка"), "{saved}");
        screen.click("Вопросы");
        screen.save(&format!("questions-{theme}"));
        let note = screen.app().entry(&id(1)).unwrap().notes[0].clone();
        screen.act(Action::DeleteNote(id(1), note));
        assert_eq!(screen.app().library.entry(&id(1)).unwrap().notes.len(), 1);

        // On its way.
        let study = Study::for_test(Answer::for_test("", &SUMMARY[..SUMMARY.floor_char_boundary(420)], None));
        screen.app().studies.insert(id(1), study);
        screen.click("Итоги");
        screen.save(&format!("summary-writing-{theme}"));
    }
}

#[test]
fn without_a_summary_there_is_one_thing_to_do() {
    let mut screen = Screen::new(false);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Итоги");
    screen.save("summary-none-light");
    assert!(screen.harness.query_by_label("Подключить").is_some());
    connected(&mut screen);
    screen.settle();
    assert!(screen.harness.query_by_label("Собрать итоги").is_some());
    screen.click("Вопросы");
    screen.save("questions-none-light");
    let problem = Some(Problem::SignedOut);
    let study = Study::for_test(Answer::for_test("", "", problem));
    screen.app().studies.insert(id(1), study);
    screen.click("Итоги");
    screen.save("summary-problem-light");
}

#[test]
fn every_way_to_connect_a_model() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::OpenSettings(Some(Section::Ai)));
    // Opening the section checks the connection, and the answer must not arrive in the middle of the next steps.
    screen.wait("the check", |app| !app.ai.is_checking());
    screen.save("settings-ai-ready-dark");
    screen.app().ai.state = State::Broken(Problem::SignedOut);
    screen.settle();
    screen.save("settings-ai-signed-out-dark");
    assert!(screen.harness.query_by_label("Войти").is_some());
    screen.app().settings.ai.service = Some("custom".into());
    screen.app().ai.state = State::Broken(Problem::WrongKey("Incorrect API key provided: sk-12***89".into()));
    screen.settle();
    screen.save("settings-ai-key-dark");

    // A service with hundreds of models: typing narrows them down.
    let models = (0..300).map(|n| Model { id: format!("vendor/model-{n}"), name: format!("Model {n}") }).collect();
    screen.app().settings.ai.service = Some("open-router".into());
    screen.app().ai.state = State::Ready(models);
    screen.settle();
    screen.harness.get_all_by_label("Выбрать...").next().unwrap().click();
    screen.settle();
    screen.harness.event(egui::Event::Text("model 29".into()));
    screen.settle();
    screen.save("settings-ai-models-dark");
    screen.click("Model 293");
    let chosen = screen.app().settings.ai.models["open-router"].clone();
    assert_eq!((chosen.hints.as_deref(), chosen.summary), (Some("vendor/model-293"), None));
}

#[test]
fn a_folder_becomes_a_project() {
    let mut screen = Screen::new(true);
    let documents = tempfile::tempdir().unwrap();
    std::fs::write(documents.path().join("Предложение.txt"), "Прототип: 12 рабочих дней").unwrap();
    std::fs::write(documents.path().join("Скан.pdf"), "not a pdf").unwrap();
    screen.right_click("Работа");
    screen.click("Проект и документы...");
    screen.save("project-empty-dark");
    let (library, ctx) = (screen.app().library.clone(), screen.harness.ctx.clone());
    let window = screen.app().project_window.as_mut().unwrap();
    window.folder.about = "Приложение для пекарни «Колос». Заказчик Марина, решения принимает она.".into();
    window.add(vec![documents.path().to_owned(), documents.path().join("Предложение.txt")], &library, &ctx);
    let start = std::time::Instant::now();
    while screen.app().project_window.as_ref().unwrap().is_reading() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
        screen.harness.step();
    }
    screen.settle();
    screen.save("project-dark");
    assert!(
        screen.harness.query_by_label_contains("Скан.pdf").is_none(),
        "the names of documents are painted, not labels"
    );
    screen.click("Готово");
    let folder: Folder = screen.app().meta.folder(&id(901)).unwrap().clone();
    assert!(folder.is_project() && folder.documents.len() == 2);

    let mut screen = Screen::new(false);
    let folder = Folder {
        documents: vec!["/Документы/Пекарня".into(), "/Документы/Бриф.docx".into()], ..folder
    };
    screen.app().project_window = Some(project_window::for_test(folder, Some((12, 40))));
    screen.settle();
    screen.save("project-reading-light");
}

#[test]
fn a_click_makes_a_summary_and_a_question_gets_an_answer() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Итоги");
    screen.click("Собрать итоги");
    screen.wait("the summary", |app| app.library.entry(&id(1)).unwrap().summary.is_some());
    let entry = screen.app().library.entry(&id(1)).unwrap();
    let summary = entry.summary.unwrap();
    assert_eq!(summary.text, "## Кратко\nВсё решили. [00:01]\n- [ ] Сделать макеты");
    assert_eq!(summary.model, "Claude Opus");
    assert!(screen.harness.query_by_label("Собрать заново").is_some());

    screen.click("Вопросы");
    screen.click("Какие задачи на мне?");
    screen.wait("the answer", |app| !app.library.entry(&id(1)).unwrap().notes.is_empty());
    assert_eq!(screen.app().library.entry(&id(1)).unwrap().notes[0].question, "Какие задачи на мне?");
    // Nothing keeps running for a recording that nobody looks at.
    screen.act(Action::Show(View::Drop));
    assert!(screen.app().studies.is_empty());
}

/// The text is there at once when a call ends, and its summary is written while the exact text is still being made.
#[test]
fn a_call_ends_with_its_summary() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let library = screen.app().library.clone();
    let dir = echo_core::library::new_recording_dir(&library, "Созвон").unwrap();
    let call = Recording {
        created_at: "2026-12-22T10:00:00.000Z".into(),
        segments: call_text(&mut screen).phrases,
        ..Recording::new(dir, "Созвон")
    };
    let entry = call.entry();
    library.add(&entry).unwrap();
    let session = screen.app().add_session_for_test("Созвон", Source::Call(call));
    screen.act(Action::Show(View::Session(session.clone())));
    screen.app().on_event(&session, Event::Started);
    screen.app().on_event(&session, Event::Saved(Box::new(entry.clone())));
    screen.app().on_event(&session, Event::Fraction { fraction: 0.4, eta: None });
    assert_eq!((screen.app().view.clone(), screen.app().tab), (View::Entry(entry.id.clone()), Tab::Summary));
    screen.wait("the summary", |app| app.library.entry(&entry.id).unwrap().summary.is_some());
    screen.save("call-finished-dark");

    // The exact transcript arrives. It must not take the summary away, and no second one is written.
    let exact = library.entry(&entry.id).unwrap();
    screen.app().on_event(&session, Event::Done(Box::new(exact)));
    screen.settle();
    assert!(screen.app().studies.values().all(|study| study.summary.is_none()));
    assert!(screen.app().sessions.is_empty() && screen.app().entry(&entry.id).unwrap().summary.is_some());
}

/// During a call the browser covers Echo, and then nothing is drawn at all. The work has to go on.
#[test]
fn a_covered_window_goes_on_working() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let ctx = screen.harness.ctx.clone();
    let library = screen.app().library.clone();
    let mut entry = library.entry(&id(1)).unwrap();
    entry.summary = None;
    library.add(&entry).unwrap();
    let app = screen.app();
    let session = app.add_session_for_test("Созвон", Source::File("call.m4a".into()));
    app.on_event(&session, Event::Saved(Box::new(entry)));
    let start = std::time::Instant::now();
    while library.entry(&id(1)).unwrap().summary.is_none() {
        assert!(start.elapsed() < Duration::from_secs(20), "nobody has written a summary");
        app.work(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_running_call_goes_along_with_the_settings() {
    let mut screen = Screen::new(true);
    let text = call_text(&mut screen);
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(text, Vec::new(), None));
    fn hints(app: &mut EchoApp) -> Vec<(talk::Kind, talk::State)> {
        // There is no recorder here that would keep the call going.
        let talk = app.talk.as_mut().unwrap();
        talk.update(Duration::from_secs(760), true, true);
        talk.hints.iter().map(|hint| (hint.kind.clone(), hint.state.clone())).collect()
    }
    let hear = |app: &mut EchoApp, question: &str| {
        let phrase = echo_core::Segment {
            id: question.into(),
            start_time: 755.0,
            end_time: 757.0,
            text: question.into(),
            speaker: Some(echo_core::Speaker::Others),
        };
        app.talk.as_mut().unwrap().hear(echo_core::live::Event::Phrase(phrase), Duration::from_secs(757), true);
    };
    hear(screen.app(), "А сколько это будет стоить?");
    assert!(hints(screen.app()).is_empty(), "nobody is connected yet");

    // Connected in the middle of the call. The others ask something while my own question is being answered.
    connected(&mut screen);
    screen.act(Action::SaveSettings);
    assert!(screen.app().talk.as_ref().unwrap().is_connected());
    let mine = talk::Kind::Aside("Что они сказали о сроках?".into());
    screen.app().act(Action::Help(mine.clone()));
    screen.harness.step();
    hear(screen.app(), "А когда вы сможете начать?");
    screen.wait("both answers", |app| {
        let hints = hints(app);
        hints.len() == 2 && hints.iter().all(|(_, state)| *state == talk::State::Done)
    });
    let theirs = talk::Kind::Heard("А когда вы сможете начать?".into());
    assert_eq!(hints(screen.app()).into_iter().map(|(kind, _)| kind).collect::<Vec<_>>(), [mine.clone(), theirs]);

    // Switched off. From now on nothing leaves the computer.
    screen.app().settings.ai.service = None;
    screen.act(Action::SaveSettings);
    assert!(!screen.app().talk.as_ref().unwrap().is_connected());
    hear(screen.app(), "А что с поддержкой после запуска?");
    assert_eq!(hints(screen.app()).len(), 2);

    // Connected again. The new answer belongs to the new question, not to the first one.
    connected(&mut screen);
    screen.act(Action::SaveSettings);
    screen.act(Action::Help(talk::Kind::Now));
    screen.wait("the third answer", |app| hints(app).last().unwrap().1 == talk::State::Done);
    assert_eq!(hints(screen.app()).len(), 3);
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
