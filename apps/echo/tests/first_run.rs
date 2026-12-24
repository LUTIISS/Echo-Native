//! A computer on which Echo has never been used: the speech model is not there yet, and it is 1.6 GB away.

mod common;

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};

use common::{Screen, connected};
use echo::app::{Action, Call, View};
use echo::settings_window::Section;
use echo::setup::{Sound, SoundCheck};
use echo_capture::{Config, Denied, Recorder};
use echo_core::download::Model;
use echo_core::tools::Tools;
use egui_kittest::kittest::Queryable as _;

const MODEL: &[u8] = b"a very small model";
/// The model of the tests is a few letters long.
const SMALL: &str = "Скачать модель распознавания (0.0 ГБ)";
const OFFER: &str = "Скачать модель распознавания (1.6 ГБ)";

/// What somebody finds at the address of the model.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    TheModel,
    NotFound,
    /// The call is taken, and then nothing comes: a network that has fallen asleep.
    Silence,
}

/// A place on this computer in the role of the server with the model, so that no test needs a network.
fn server(answer: Answer) -> (String, Arc<Mutex<Answer>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/model.bin", listener.local_addr().unwrap());
    let answer = Arc::new(Mutex::new(answer));
    let current = answer.clone();
    std::thread::spawn(move || {
        let mut waiting = Vec::new();
        for mut call in listener.incoming().flatten() {
            let mut request = [0u8; 2048];
            let _ = call.read(&mut request);
            let answer = *current.lock().unwrap();
            let _ = match answer {
                Answer::TheModel => {
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", MODEL.len());
                    call.write_all(head.as_bytes()).and_then(|()| call.write_all(MODEL))
                }
                Answer::NotFound => {
                    call.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                }
                Answer::Silence => {
                    waiting.push(call);
                    Ok(())
                }
            };
        }
    });
    (address, answer)
}

/// Echo with everything but the model, which it will look for at `address` and keep in `dir`. The mode for files is
/// open: that is where the model is offered once the first steps are put aside.
fn new_computer(dir: &Path, model: &'static Model) -> Screen {
    let mut screen = Screen::with_tools(true, Tools { model: None, ..common::installed() });
    screen.app().model_source = (model, dir.join("Модели"));
    screen.click("Медиа");
    screen
}

fn small(address: String) -> &'static Model {
    Model::for_test("ggml-test.bin", MODEL, address)
}

/// As large as the real one, for downloads that never get to their end: the screen then looks as it really does.
fn large(address: String) -> &'static Model {
    Model::made_up("ggml-test.bin", 1_624_555_275, "0".repeat(64), address)
}

#[test]
fn the_model_is_downloaded_from_the_place_for_files() {
    let dir = tempfile::tempdir().unwrap();
    let (address, _) = server(Answer::TheModel);
    let mut screen = new_computer(dir.path(), small(address));
    assert!(screen.has(SMALL), "the first thing there until the model has arrived");
    assert!(!screen.has("Выбрать файл"), "and the only one: a file would not become text yet");
    assert!(!screen.app().tools.is_ready());

    screen.click(SMALL);
    screen.wait("the download", |app| app.download.is_none());
    let model = dir.path().join("Модели").join("ggml-test.bin");
    assert_eq!(std::fs::read(&model).unwrap(), MODEL);
    assert_eq!(screen.app().tools.model.as_deref(), Some(model.as_path()));
    assert!(screen.app().tools.is_ready());
    assert!(!screen.has(SMALL) && screen.has("Выбрать файл"), "nothing is offered twice, and a file can be chosen");
    assert!(screen.app().download_problem.is_none());
    assert!(!dir.path().join("Модели").join("ggml-test.bin.part").exists());

    // From now on a file is taken.
    let film = dir.path().join("Лекция.mp4");
    std::fs::write(&film, "a film").unwrap();
    screen.drop_files(&[film]);
    assert!(matches!(screen.app().view(), View::Session(_)));
}

/// A download takes minutes and nobody watches it all the time. Why it has ended has to be there when they look.
#[test]
fn a_download_that_fails_says_why_until_the_next_try() {
    let dir = tempfile::tempdir().unwrap();
    let (address, answer) = server(Answer::NotFound);
    let mut screen = new_computer(dir.path(), large(address.clone()));
    screen.click(OFFER);
    screen.wait("the end of the try", |app| app.download.is_none());
    assert!(screen.shows("Сервер с моделью ответил ошибкой. Попробуйте позже."), "in the language of the user");
    assert!(screen.shows("curl: (22) The requested URL returned error: 404"), "and the reason for whoever is asked");
    assert!(!screen.shows("exit status"), "but not everything a program has to say");
    assert!(screen.app().tools.model.is_none());
    // Half a minute later it is still there.
    screen.harness.run_steps(120);
    assert!(screen.shows("Сервер с моделью ответил ошибкой") && screen.has(OFFER));
    screen.save("download-failed-dark");

    // The server is well again.
    *answer.lock().unwrap() = Answer::TheModel;
    screen.app().model_source.0 = small(address);
    screen.settle();
    screen.click(SMALL);
    assert!(!screen.shows("Сервер с моделью ответил ошибкой"), "a new try begins with a clean screen");
    screen.wait("the download", |app| app.download.is_none());
    assert!(screen.app().tools.is_ready() && screen.app().download_problem.is_none());
}

/// A computer without the internet: the name of the server cannot even be looked up.
#[test]
fn without_a_connection_the_user_is_told_to_check_it() {
    let dir = tempfile::tempdir().unwrap();
    // Nobody listens there: the port is given back before anybody could.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/model.bin", listener.local_addr().unwrap());
    drop(listener);
    let mut screen = new_computer(dir.path(), large(address));
    screen.click(OFFER);
    screen.wait("the end of the try", |app| app.download.is_none());
    assert!(screen.shows("Нет связи с сервером, где лежит модель"), "{:?}", screen.app().download_problem);
    assert!(screen.has(OFFER));
}

#[test]
fn a_download_can_be_stopped_and_files_wait_until_it_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let (address, _) = server(Answer::Silence);
    let mut screen = new_computer(dir.path(), large(address));
    screen.click(OFFER);
    assert!(screen.app().download.is_some());
    assert!(!screen.has(OFFER) && screen.has("Отмена"), "the progress has taken the place of the offer");
    screen.save("downloading-dark");

    let film = dir.path().join("Лекция.mp4");
    std::fs::write(&film, "a film").unwrap();
    screen.drop_files(&[film]);
    assert!(screen.shows("Модель распознавания ещё скачивается"));
    assert!(screen.app().sessions.is_empty() && screen.app().view() == View::Media);

    let begun = std::time::Instant::now();
    screen.click("Отмена");
    assert!(screen.app().download.is_none() && screen.has(OFFER));
    assert!(begun.elapsed() < std::time::Duration::from_secs(5), "stopping must not hold up the window");
    assert!(screen.app().download_problem.is_none(), "a stop that was asked for is no failure");
}

// The first steps

/// What the window says once the steps are put aside: the recordings, with none of them open.
const START: &str = "Выберите запись";
/// The modes, and what else stands around every screen. The first steps are shown without any of it.
const FRAME: [&str; 6] = ["Записи", "Эфир", "Медиа", "Настройки", "Скрыть панель", common::CHOOSER];

fn has_frame(screen: &mut Screen) -> bool {
    let shown = FRAME.map(|part| screen.has(part));
    assert!(shown.iter().all(|part| *part == shown[0]), "the frame is there as a whole or not at all: {shown:?}");
    shown[0]
}

fn listened(screen: &mut Screen) -> Option<Sound> {
    match &screen.app().sound_check {
        SoundCheck::Done(sound) => Some(sound.clone()),
        _ => None,
    }
}

/// Whether nothing of a look at the sound is left in the temporary folder of this computer. Only what has appeared
/// since `begun` counts: an earlier run that was ended by force may have left something of its own. Another test may
/// be listening at this very moment, so the folder gets a few seconds to become empty.
fn nothing_is_left(begun: std::time::SystemTime) -> bool {
    let leftovers = || {
        let files = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten();
        let checks = files.filter(|file| file.file_name().to_string_lossy().starts_with("echo-check-"));
        checks.filter(|file| file.metadata().and_then(|file| file.modified()).is_ok_and(|made| made >= begun)).count()
    };
    let start = std::time::Instant::now();
    while leftovers() > 0 && start.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    leftovers() == 0
}

#[test]
fn a_new_computer_is_led_through_three_steps() {
    let begun = std::time::SystemTime::now() - std::time::Duration::from_secs(2);
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let dir = tempfile::tempdir().unwrap();
        let (address, _) = server(Answer::TheModel);
        let mut screen = Screen::first_start(dark, Tools { model: None, ..common::installed() });
        screen.app().model_source = (large(address.clone()), dir.path().join("Модели"));
        screen.app().recorder = Recorder::start_made_up;
        screen.app().sound_check_time = std::time::Duration::from_millis(2200);
        screen.settle();
        assert!(screen.shows("Начало работы") && !screen.has(START), "the steps take the place of the start screen");
        assert!(!has_frame(&mut screen), "and there is nowhere else to go yet");
        assert!(!screen.has("Созвон по редизайну.m4a"), "the list of recordings waits as well");
        assert!(screen.shows("Модель распознавания. Превращает звук в текст прямо на этом компьютере. 1.6 ГБ"));
        assert!(screen.shows("Запись звука. Echo запишет три секунды и сразу удалит их."));
        assert!(screen.shows("Нейросеть. Подсказывает во время созвона"));
        screen.save(&format!("setup-{theme}"));

        // The model, from the same button that the start screen has later.
        screen.app().model_source.0 = small(address);
        screen.settle();
        screen.click("Скачать");
        screen.wait("the model", |app| app.download.is_none());
        assert!(screen.shows("Модель распознавания. Готова") && !screen.has("Скачать"));

        // Three seconds of sound. The system asks for its permissions now, and not when a call begins.
        screen.click("Проверить");
        assert!(screen.shows("Запись звука. Слушаю…") && !screen.has("Проверить"), "one look at a time");
        screen.save(&format!("setup-listening-{theme}"));
        screen.wait("the look at the sound", |app| !app.sound_check.is_listening());
        assert_eq!(listened(&mut screen), Some(Sound::Heard { call: true, microphone: true }));
        assert!(screen.shows("Запись звука. Микрофон и звук компьютера слышно."));
        assert!(nothing_is_left(begun), "what was recorded for it is gone");

        // A language model, for those who want one.
        screen.click("Подключить");
        assert_eq!(screen.app().settings_section, Some(Section::Ai));
        connected(&mut screen);
        screen.act(Action::OpenSettings(None));
        assert!(screen.shows("Нейросеть. Подключено: Claude"));
        screen.save(&format!("setup-done-{theme}"));

        screen.click("Начать работу");
        // Somebody new is shown around the window first. The tour has tests of its own, and here it is skipped:
        // the window is there, with its modes, at the place where a call begins.
        assert!(screen.app().settings.setup_done && screen.app().tour.is_some());
        screen.click("Пропустить");
        assert!(screen.app().tour.is_none() && screen.has("Начать запись"), "and the window is there, with its modes");
        assert!(has_frame(&mut screen) && screen.has("Созвон по редизайну.m4a"));
        assert!(!screen.shows("Начало работы"));
        screen.save(&format!("setup-finished-{theme}"));
    }
}

/// Nobody has to take a step. What is left out is offered again where it is needed.
#[test]
fn the_first_steps_can_be_put_aside_and_brought_back() {
    let home = tempfile::tempdir().unwrap();
    let russian = echo_core::settings::Settings { ui_language: Some("ru".into()), ..Default::default() };
    russian.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    screen.app().tools.model = None;
    screen.settle();
    assert!(screen.shows("Начало работы") && !has_frame(&mut screen));
    // The keys of the frame have nothing to act on either.
    screen.harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num2);
    screen.harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Backslash);
    screen.settle();
    assert!(screen.app().view() == View::Records && !screen.app().sidebar.collapsed);
    screen.click("Начать работу");
    assert!(has_frame(&mut screen));
    // The tour that follows the first steps is skipped here.
    screen.click("Пропустить");
    screen.click("Медиа");
    assert!(screen.has(OFFER), "the model is still offered, where files are turned into text");
    drop(screen);

    // The next start does not begin with them again, nor with the tour.
    let mut screen = Screen::start(home.path());
    assert!(screen.app().settings.setup_done && !screen.shows("Начало работы") && screen.has(START));
    assert!(screen.app().tour.is_none());
    // They are in the settings for whoever wants them back, and they take the whole window again.
    screen.click("Эфир");
    screen.click("Настройки");
    screen.click("О приложении");
    screen.save("settings-about-dark");
    screen.click("Открыть");
    assert!(screen.shows("Начало работы") && screen.app().settings_section.is_none());
    assert!(!has_frame(&mut screen) && !screen.has("Начать запись"));
    assert!(!echo_core::settings::Settings::load(&home.path().join("settings.json")).setup_done);
    // Put aside once more, the window is where it was left.
    screen.click("Начать работу");
    assert!(has_frame(&mut screen) && screen.has("Начать запись"));

    // While a call is recorded the steps wait: they would hide the call, and they look at its devices.
    let (_sender, receiver) = std::sync::mpsc::channel();
    screen.app().call = Some(Call::Starting(receiver));
    screen.click("Настройки");
    screen.click("О приложении");
    screen.click("Открыть");
    assert!(screen.app().settings.setup_done && screen.app().settings_section == Some(Section::About));
    screen.harness.get_by_label("Открыть").hover();
    screen.settle();
    assert!(screen.has("Недоступно, пока идёт созвон"), "and the button says why it does nothing");
}

#[test]
fn a_look_at_the_sound_that_finds_something_wrong_says_what_to_do() {
    let begun = std::time::SystemTime::now() - std::time::Duration::from_secs(2);
    let mut screen = Screen::first_start(true, common::installed());
    let check = |screen: &mut Screen, open: fn(Config) -> anyhow::Result<Recorder>, time: u64| {
        screen.app().recorder = open;
        screen.app().sound_check_time = std::time::Duration::from_millis(time);
        screen.click("Проверить");
        screen.wait("the look at the sound", |app| !app.sound_check.is_listening());
    };

    // The made-up call begins at once, and the made-up microphone more than a second later.
    check(&mut screen, Recorder::start_made_up, 700);
    assert_eq!(listened(&mut screen), Some(Sound::Heard { call: true, microphone: false }));
    assert!(screen.shows("Звук компьютера слышно, микрофон нет. Скажите что-нибудь во время проверки."));
    assert!(screen.has("Открыть настройки системы") && screen.has("Проверить"), "and another look is possible");
    screen.save("setup-sound-dark");

    check(&mut screen, |_| Err(Denied.into()), 10);
    assert!(screen.shows("Echo нельзя пользоваться микрофоном") && screen.has("Открыть настройки системы"));

    check(&mut screen, |_| Err(anyhow::anyhow!("cannot record the microphone: no input device")), 10);
    assert!(screen.shows("Запись звука. Запись не началась."));
    assert!(screen.shows("cannot record the microphone: no input device"), "the reason for whoever is asked");
    assert!(!screen.has("Открыть настройки системы"), "a permission is not what is missing");
    assert!(nothing_is_left(begun));

    // While a call is being recorded the devices are busy, and the call itself shows whether they work.
    let (_sender, receiver) = std::sync::mpsc::channel();
    screen.app().call = Some(Call::Starting(receiver));
    screen.app().sound_check = SoundCheck::NotYet;
    screen.settle();
    screen.click("Проверить");
    assert!(matches!(screen.app().sound_check, SoundCheck::NotYet));
}

/// A download that fails during the first steps is told there, where the user is looking.
#[test]
fn the_first_steps_show_a_download_on_its_way_and_one_that_failed() {
    let dir = tempfile::tempdir().unwrap();
    let (address, answer) = server(Answer::Silence);
    let mut screen = Screen::first_start(true, Tools { model: None, ..common::installed() });
    screen.app().model_source = (large(address), dir.path().join("Модели"));
    screen.settle();
    screen.click("Скачать");
    assert!(screen.shows("Скачиваю модель: 0.0 из 1.6 ГБ") && !screen.has("Скачать"));
    screen.save("setup-downloading-dark");
    screen.click("Отмена");
    assert!(screen.app().download.is_none() && screen.has("Скачать"));

    *answer.lock().unwrap() = Answer::NotFound;
    screen.click("Скачать");
    screen.wait("the end of the try", |app| app.download.is_none());
    assert!(screen.shows("Модель распознавания. Сервер с моделью ответил ошибкой. Попробуйте позже."));
    assert!(screen.shows("curl: (22)") && screen.has("Скачать"));
    screen.save("setup-download-failed-dark");

    // A computer on which a part of Echo is missing altogether: no download would help.
    screen.app().tools.ffmpeg = None;
    screen.settle();
    assert!(screen.shows("Для транскрипции не хватает: ffmpeg, модель Whisper") && !screen.has("Скачать"));
}

#[test]
fn the_first_steps_are_there_in_every_language() {
    for (language, code, _) in echo::i18n::Language::ALL {
        let mut screen = Screen::first_start(false, Tools { model: None, ..common::installed() });
        screen.app().language = language;
        screen.settle();
        screen.save(&format!("lang-{code}-steps"));
        let t = language.strings();
        for button in [&t.steps_download, &t.steps_sound_check, &t.connect_ai, &t.steps_done] {
            assert!(screen.has(button), "{code}: {button}");
        }
    }
}
