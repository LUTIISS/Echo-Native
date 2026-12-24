//! Draws the real screens without a window. The library is made up, see `fixtures/make-library.mjs`.
//!
//! `ECHO_SCREENS=<folder> cargo test -p echo --test screens` also saves them as pictures.

mod common;

use std::time::Duration;

use common::{
    ANSWER, CHOOSER, Screen, Sound, call_text, connected, id, input, knowing, projects, sum_up, talking, tell_the_model,
};
use echo::ai::State;
use echo::app::{Access, Action, MIN_SIZE, Mode, View};
use echo::record::Live;
use echo::settings_window::Section;
use echo::study::{Answer, Study, Tab};
use echo::talk::{self, Hint, Talk};
use echo::{EchoApp, i18n::Language, project_window};
use echo_ai::chat::{Model, Problem};
use echo_capture::TrackStatus;
use echo_core::live::Text;
use echo_core::model::Folder;
use echo_core::queue::{Event, Source};
use echo_core::settings::Navigation;
use echo_core::{Note, Recording, Summary};
use egui_kittest::kittest::Queryable as _;

/// What Whisper really said on a computer with Windows.
const FAILURE: &str = r"Whisper could not process this recording: exit code: 0xc0000409
main: processing 'C:\Users\matvey\AppData\Local\Temp\echo-5f0c\track.wav' (96512000 samples, 6032.0 sec), 8 threads, 1 processors, 5 beams + best of 5, lang = auto, task = transcribe, timestamps = 1 ...
whisper_full: VAD is enabled, processing speech segments only
whisper_vad: VAD is enabled, processing speech segments only
whisper_vad_init_from_file_with_params: loading VAD model from 'C:\Users\matvey\OneDrive\????\Echo\models\ggml-silero-v5.1.2.bin'";

#[test]
fn every_screen_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        // The window as it opens: the recordings, and none of them open yet.
        screen.save(&format!("records-{theme}"));
        screen.click("Медиа");
        screen.save(&format!("drop-{theme}"));
        screen.act(Action::Show(View::Entry(id(1))));
        screen.save(&format!("transcript-{theme}"));
        // Four places, and the search has gone on to the second of them.
        screen.find("перв");
        screen.press(egui::Key::Enter);
        assert!(screen.has("2 из 4"));
        screen.save(&format!("transcript-find-{theme}"));
        // The menu of the kinds of file, with the pointer on one of them.
        screen.click("Экспорт");
        screen.harness.get_by_label("Word").hover();
        screen.settle();
        screen.save(&format!("transcript-export-{theme}"));
        screen.press(egui::Key::Escape);
        assert!(!screen.has("Word"), "the menu is closed again");
        screen.click("Эфир");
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
            "Claude Opus",
        ),
        (
            "Какие задачи на мне?",
            "Две:\n\n1. Макеты и список вопросов для теста **к четвергу** [17:44]\n2. Поправить два оттенка [21:41]",
            None,
            "Claude Sonnet",
        ),
    ];
    for (question, answer, at, model) in notes {
        let note = Note { question: question.into(), answer: answer.into(), at, model: Some(model.into()) };
        library.add_note(&id(1), note).unwrap();
    }
    screen.act(Action::OpenLibrary);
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
        screen.app().mode = Mode::Live;
        screen.app().live = Some(talking(754));
        with_hints(&mut screen, text.clone(), hints(talk::State::Done));
        screen.save(&format!("call-{theme}"));
        assert!(screen.harness.query_by_label("Подсказать").is_some());
        // The call goes into no folder, so its model knows nothing but the call, and the row says so.
        assert!(screen.has("Модель: Claude Opus") && screen.has("знает только этот разговор"));

        let failed = talk::State::Failed(Problem::Said("You've hit your session limit, resets 6pm".into()));
        screen.app().live = Some(Live { call: Some(TrackStatus::default()), ..talking(754) });
        with_hints(&mut screen, text.clone(), hints(failed));
        screen.save(&format!("call-problem-{theme}"));
    }
}

/// The control bar of a call in every state it has, closed and open, in both themes.
#[test]
fn the_control_bar_of_a_call() {
    let answer = "Первая картинка грузится сразу, остальные по мере листания. Страница откроется даже быстрее, чем сейчас.\n\n\
                  - Сейчас все фотографии грузятся сразу\n- Можно спросить, какая скорость для них приемлема";
    let earlier = "Главное: цена и кнопка всегда на экране, даже когда человек листает отзывы.";
    let heard = |question: &str| talk::Kind::Heard(question.into());
    let hints = |state| {
        vec![
            Hint::for_test(heard("Что меняется для покупателя?"), 706.0, earlier, talk::State::Done),
            Hint::for_test(heard("А это не замедлит загрузку страницы?"), 748.0, answer, state),
        ]
    };
    let ok = TrackStatus { level: 0.4, heard: true, ..TrackStatus::default() };
    let lost = TrackStatus { lost: true, ..ok };
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        // The picture of a bar, without the pointer that has just clicked something in it.
        let shot = |screen: &mut Screen, name: &str| {
            screen.harness.remove_cursor();
            screen.settle();
            screen.save_any(&format!("bar-{name}-{theme}"));
        };
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        let text = call_text(&mut screen);
        screen.app().mode = Mode::Live;
        // In its second hour the time of a call is as wide as it gets.
        screen.app().live = Some(talking(3_600 + 12 * 60 + 34));
        with_hints(&mut screen, text.clone(), Vec::new());
        screen.click("Пульт поверх остальных окон");
        assert_eq!(screen.size(), egui::vec2(324.0, 48.0));
        shot(&mut screen, "closed");
        // What a pointer that rests on a part of it is told: the handle, and the button with the longest words.
        for (part, name) in [("Вернуть обычное окно", "handle"), ("Подсказать", "hint")] {
            screen.harness.get_by_label(part).hover();
            screen.harness.run_steps(8);
            screen.save_any(&format!("bar-closed-hover-{name}-{theme}"));
            screen.harness.remove_cursor();
            screen.settle();
        }
        // The ring of the keys, on the handle and on a button.
        for (part, name) in [("Вернуть обычное окно", "handle"), ("Остановить запись", "stop")]
        {
            screen.harness.get_by_label(part).focus();
            screen.settle();
            screen.save_any(&format!("bar-closed-focus-{name}-{theme}"));
        }
        screen.press(egui::Key::Escape);

        // Open, before the first hint.
        screen.click("Развернуть пульт");
        shot(&mut screen, "open-empty");
        // With hints, one of them still being written.
        screen.app().live = Some(talking(754));
        screen.app().talk.as_mut().unwrap().hints = hints(talk::State::Writing);
        shot(&mut screen, "open-hints");
        // An answer that did not come says why.
        let failed = talk::State::Failed(Problem::Said("You've hit your session limit, resets 6pm".into()));
        screen.app().talk.as_mut().unwrap().hints = hints(failed);
        shot(&mut screen, "open-failed");
        // A question is being typed.
        screen.app().talk.as_mut().unwrap().hints = hints(talk::State::Done);
        screen.harness.get_by_role(egui::accesskit::Role::TextInput).focus();
        screen.settle();
        screen.type_text("Что они сказали о сроках?");
        screen.save_any(&format!("bar-open-typing-{theme}"));
        screen.app().talk.as_mut().unwrap().question.clear();
        screen.press(egui::Key::Escape);

        // Closed, and a hint has come by itself.
        screen.click("Свернуть пульт");
        screen.app().bar.as_mut().unwrap().has_news = true;
        shot(&mut screen, "closed-news");
        screen.app().bar.as_mut().unwrap().has_news = false;
        screen.settle();

        // A side of the call is lost: the bar opens by itself, and says so. Closed again, the sign stays.
        screen.app().live = Some(Live { call: Some(ok), microphone: Some(lost), ..talking(754) });
        screen.settle();
        assert!(screen.has("Свернуть пульт"));
        shot(&mut screen, "open-lost");
        screen.click("Свернуть пульт");
        shot(&mut screen, "closed-lost");
        screen.app().live = Some(talking(754));
        screen.settle();

        // A system that shows the bar to the others whatever it is asked: the note under the switch, which is off
        // there until somebody turns it on.
        screen.app().hiding = echo::bar::Hiding::NotFromWholeScreen;
        screen.click("Развернуть пульт");
        shot(&mut screen, "open-note");
        // Everything at once is more than the highest bar holds, and the hints give way.
        screen.app().live = Some(Live { call: Some(ok), microphone: Some(lost), ..talking(754) });
        let many = (0..6).flat_map(|_| hints(talk::State::Done)).collect();
        screen.app().talk.as_mut().unwrap().hints = many;
        shot(&mut screen, "open-full");
        assert_eq!(screen.size(), egui::vec2(324.0, 520.0));
        screen.app().hiding = echo::bar::Hiding::Kept;
        screen.app().live = Some(talking(754));

        // Nobody can answer: why, and the way to the settings.
        screen.app().talk.as_mut().unwrap().problem = Some(Problem::SignedOut);
        shot(&mut screen, "open-problem");
        // A call that nobody helps with: two buttons, and only the switch under the head.
        screen.app().talk.as_mut().unwrap().problem = None;
        screen.app().settings.ai.service = None;
        shot(&mut screen, "open-plain");
        screen.click("Свернуть пульт");
        shot(&mut screen, "closed-plain");

        // The settings: what Echo asks of the system while a screen is shared. On a system that shows the bar
        // anyway, only the bar has a switch, and the note says what the others see. With both switches and without
        // the note they are among the pictures of every screen.
        screen.act(Action::OpenSettings(Some(Section::General)));
        assert!(screen.app().bar.is_none());
        screen.app().hiding = echo::bar::Hiding::NotFromWholeScreen;
        screen.settle();
        screen.save(&format!("settings-shared-screen-note-{theme}"));
    }
}

/// The open bar in every language, with everything it can say at once. The pictures are as big as the bar: the
/// settings in every language are measured in `bar.rs`, not drawn.
#[test]
fn the_control_bar_in_every_language() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        let t = language.strings();
        connected(&mut screen);
        let text = call_text(&mut screen);
        screen.app().mode = Mode::Live;
        screen.app().live = Some(talking(754));
        with_hints(&mut screen, text, Vec::new());
        screen.app().hiding = echo::bar::Hiding::NotFromWholeScreen;
        screen.click(&t.on_top);
        screen.click(&t.bar_expand);
        screen.harness.remove_cursor();
        screen.settle();
        screen.save_any(&format!("bar-open-{code}"));
        // Nobody can answer.
        screen.app().talk.as_mut().unwrap().problem = Some(Problem::SignedOut);
        screen.settle();
        screen.save_any(&format!("bar-open-problem-{code}"));
    }
}

/// The microphone of the whole system, the two choices of a running call, the question about a microphone that was
/// left off, and the keys in the settings, in both themes. The pictures of the bar are as big as the bar.
#[test]
fn the_controls_of_a_call() {
    const MUTE: &str = "Выключить микрофон для всех программ";
    const MICROPHONE: &str = "Микрофон: MacBook Pro Microphone";
    const SOURCE: &str = "Звук созвона: Весь звук компьютера";
    let answer = "Первая картинка грузится сразу, остальные по мере листания.";
    let asked = talk::Kind::Heard("А это не замедлит загрузку страницы?".into());
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let shot = |screen: &mut Screen, name: &str| {
            screen.harness.remove_cursor();
            screen.settle();
            screen.save_any(&format!("{name}-{theme}"));
        };
        let mut screen = Screen::new(dark);
        screen.sound.change(|state| state.inputs.push(input("headset", "Гарнитура")));
        connected(&mut screen);
        let text = call_text(&mut screen);
        screen.app().mode = Mode::Live;
        screen.app().live = Some(talking(754));
        with_hints(&mut screen, text, vec![Hint::for_test(asked.clone(), 748.0, answer, talk::State::Done)]);
        screen.wait("the system has named its microphones", |app| app.microphone.known.is_some());

        // The screen of a call: the two choices and the microphone in its header, and their menus.
        screen.save(&format!("call-controls-{theme}"));
        screen.click(MICROPHONE);
        screen.save(&format!("call-menu-microphone-{theme}"));
        screen.press(egui::Key::Escape);
        screen.click(SOURCE);
        screen.save(&format!("call-menu-sound-{theme}"));
        screen.press(egui::Key::Escape);
        // The bar: the microphone on, its two rows, and each of the two lists.
        screen.click("Пульт поверх остальных окон");
        screen.click("Развернуть пульт");
        shot(&mut screen, "bar-rows");
        screen.click(MICROPHONE);
        shot(&mut screen, "bar-list-microphone");
        screen.click(SOURCE);
        shot(&mut screen, "bar-list-sound");
        screen.press(egui::Key::Escape);

        // Off: the crossed sign on the tone of a warning, closed and open.
        screen.click(MUTE);
        screen.click("Свернуть пульт");
        shot(&mut screen, "bar-closed-muted");
        // Everything that a call can have to say at once: the system has changed the microphone, its silence is
        // a volume that was turned down, and a change of the source has failed.
        screen.sound.change(|state| state.inputs[0].mute = echo::microphone::MuteControl::Volume);
        screen.app().microphone.was_brought_back = true;
        let failed = echo::app::Follow::Source(None);
        screen.app().call_problem = Some((failed, "the app has quit".into()));
        screen.click("Развернуть пульт");
        screen.wait("the system has said what the microphone can do", |app| app.microphone.is_off_by_volume());
        shot(&mut screen, "bar-open-said");
        screen.click("Вернуть обычное окно");
        screen.save(&format!("call-said-{theme}"));
        screen.app().call_problem = None;

        // A microphone that the system cannot switch off: the button is there, and faint.
        let mut screen = Screen::new(dark);
        screen.sound.change(|state| state.inputs[0].mute = echo::microphone::MuteControl::Missing);
        screen.app().mode = Mode::Live;
        screen.app().live = Some(talking(754));
        screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
        screen.wait("the system has said what the microphone can do", |app| app.microphone.known.is_some());
        screen.click("Пульт поверх остальных окон");
        shot(&mut screen, "bar-closed-no-switch");

        // After a start: a microphone that Echo switched off is still off.
        let home = tempfile::tempdir().unwrap();
        let settings = echo_core::settings::Settings {
            ui_language: Some("ru".into()),
            dark: Some(dark),
            setup_done: true,
            ..Default::default()
        };
        settings.save(&home.path().join("settings.json")).unwrap();
        let sound = std::sync::Arc::new(Sound::default());
        sound.change(|state| {
            state.inputs =
                vec![echo::microphone::Input { is_default: true, ..input("built-in", "MacBook Pro Microphone") }];
            (state.off, state.noted) = (vec!["built-in".into()], vec!["built-in".into()]);
        });
        let mut screen = Screen::start_with(home.path(), sound);
        screen.wait_for("the question", |screen| screen.has("Микрофон остался выключенным"));
        screen.save(&format!("microphone-left-off-{theme}"));
        screen.click("Оставить выключенным");

        // The settings: the keys, and the same with two of them in the hands of another program.
        screen.act(Action::OpenSettings(Some(Section::Keys)));
        screen.save(&format!("settings-keys-{theme}"));
        screen.app().keys.taken = vec![echo::hotkey::Key::Record, echo::hotkey::Key::Bar];
        screen.settle();
        screen.save(&format!("settings-keys-taken-{theme}"));
    }
}

/// The text and the hints of a call without a recorder. The call goes where the form says, and its model, the
/// stand-in for Claude Code, is told what is known there before the first hint: connecting stops an answer that
/// is being written, as it does in a real call.
fn with_hints(screen: &mut Screen, text: Text, hints: Vec<Hint>) {
    let talk = Talk::for_test(text, Vec::new(), None);
    let talk = match screen.app().settings.call_folder.clone() {
        Some(folder) => knowing(screen, talk, &folder),
        None => talk,
    };
    screen.app().talk = Some(talk);
    tell_the_model(screen);
    screen.app().talk.as_mut().unwrap().hints = hints;
    screen.settle();
}

/// The folder "Работа" as the mockup of the call has it: a project with twelve documents, and six recordings that
/// have been summed up and are remembered there.
fn a_project_of_some_months(screen: &mut Screen, documents: &std::path::Path) {
    for number in 1..=12 {
        std::fs::write(documents.join(format!("Документ {number}.txt")), "Прототип: 12 рабочих дней").unwrap();
    }
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.to_owned()]).unwrap();
    for entry in [2, 3, 4, 7] {
        library.move_to_folder(&id(entry), Some(&id(901))).unwrap();
    }
    sum_up(screen, &[1, 2, 3, 4, 6, 7]);
    screen.act(Action::Choose(Some(id(901))));
    // The documents are counted on a thread of their own, and the number appears when it is known.
    screen.wait_for("the documents to be counted", |screen| screen.said_of(CHOOSER).contains("12 документов"));
}

/// The row under the head of the hints in every state it has: which model writes them, and what it knows.
#[test]
fn the_hints_name_the_model_that_writes_them_and_what_it_knows() {
    const MODEL: &str = "Модель: Claude Opus";
    const KNOWS: &str = "знает 12 документов и 6 созвонов";
    let model = |id: &str, name: &str| Model { id: id.into(), name: name.into() };
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let documents = tempfile::tempdir().unwrap();
        let mut screen = Screen::new(dark);
        a_project_of_some_months(&mut screen, documents.path());
        screen.app().mode = Mode::Live;
        in_a_call(&mut screen);
        // What the row says is what the chooser says about the same project.
        assert!(screen.has(MODEL) && screen.has(KNOWS));
        assert_eq!(screen.said_of(CHOOSER), "Работа, 12 документов · 6 записей");
        screen.save(&format!("hints-model-{theme}"));
        // The words lead to the window of the project, and say so to a pointer that rests on them.
        screen.harness.get_by_label(KNOWS).hover();
        screen.settle();
        assert!(screen.shows("Документы и память проекта"));
        screen.save(&format!("hints-model-link-{theme}"));
        // The keys: the ring around the button, and around the words.
        screen.harness.get_by_label(MODEL).focus();
        screen.settle();
        screen.save(&format!("hints-model-focus-{theme}"));
        screen.harness.get_by_label(KNOWS).focus();
        screen.settle();
        screen.save(&format!("hints-model-link-focus-{theme}"));

        // The menu of the models, with the pointer on another one.
        screen.click(MODEL);
        screen.harness.get_by_label("Sonnet").hover();
        screen.settle();
        screen.save(&format!("hints-models-{theme}"));
        screen.press(egui::Key::Escape);

        // The smallest window: the words do not fit next to the model, and stand under it.
        screen.harness.set_size(MIN_SIZE);
        screen.settle();
        screen.save_any(&format!("hints-model-small-{theme}"));
        screen.click(MODEL);
        screen.save_any(&format!("hints-models-small-{theme}"));
        screen.press(egui::Key::Escape);
        screen.harness.set_size(echo::app::SIZE);
        screen.settle();

        // A connection with one model: its name, and nothing to open.
        screen.app().ai.state = State::Ready(vec![model("opus", "Opus")]);
        screen.settle();
        screen.save(&format!("hints-model-alone-{theme}"));
        // The list of models was never asked for, and is on its way now.
        screen.app().ai.state = State::Checking;
        screen.settle();
        screen.click("Модель: Claude opus");
        assert!(screen.has("Список моделей загружается…"));
        screen.save(&format!("hints-models-loading-{theme}"));
        screen.press(egui::Key::Escape);
        // It could not be had: nobody is signed in to the program of the subscription.
        screen.app().ai.lister = |_| Err(Problem::SignedOut.into());
        screen.app().ai.state = State::Broken(Problem::SignedOut);
        screen.settle();
        screen.click("Модель: Claude opus");
        screen.wait_for("the reason", |screen| screen.has("Нужно войти в Claude Code"));
        screen.save(&format!("hints-models-broken-{theme}"));
        screen.press(egui::Key::Escape);
        // A service with hundreds of models, and one of them with a long name: typing narrows the list down.
        let mut models: Vec<Model> =
            (0..300).map(|n| model(&format!("vendor/model-{n}"), &format!("Model {n}"))).collect();
        models.push(model("vendor/long", "Claude Opus 5.5 (self-moderated, extended thinking, preview of December)"));
        screen.app().ai.state = State::Ready(models);
        screen.app().settings.ai.models.entry("claude".into()).or_default().hints = Some("vendor/model-29".into());
        tell_the_model(&mut screen);
        screen.click("Модель: Claude Model 29");
        screen.type_text("model 29");
        screen.save(&format!("hints-models-long-{theme}"));
        screen.press(egui::Key::Escape);
        // A name that is longer than the panel is cut, and the words stand under it.
        screen.app().settings.ai.models.entry("claude".into()).or_default().hints = Some("vendor/long".into());
        tell_the_model(&mut screen);
        screen.save(&format!("hints-model-long-name-{theme}"));

        // A call that goes into no folder: there is no project to show, so the words are no link.
        screen.app().settings.ai.models.clear();
        connected(&mut screen);
        screen.app().settings.call_folder = None;
        in_a_call(&mut screen);
        assert!(screen.has("знает только этот разговор"));
        screen.save(&format!("hints-model-no-project-{theme}"));
    }
}

/// A call with text and hints that goes on while its screen is not the open one.
fn in_a_call(screen: &mut Screen) {
    connected(screen);
    let text = call_text(screen);
    let hint = Hint::for_test(
        talk::Kind::Heard("Что меняется для покупателя?".into()),
        706.0,
        "Главное: цена и кнопка всегда на экране.",
        talk::State::Done,
    );
    screen.app().live = Some(talking(754));
    with_hints(screen, text, vec![hint]);
}

/// Two files in work, as "Медиа" lists them: one that is being written down, and one that has failed.
fn files_in_work(screen: &mut Screen) -> [String; 2] {
    let ids = ["Вебинар по аналитике.mp4", "Созвон с подрядчиком.m4a"]
        .map(|name| screen.app().add_session_for_test(name, Source::File(name.into())));
    for event in [Event::Started, Event::Fraction { fraction: 0.42, eta: Some(95) }] {
        screen.app().on_event(&ids[0], event);
    }
    screen.app().on_event(&ids[1], Event::Failed(FAILURE.into()));
    screen.settle();
    ids
}

/// The folder "Работа" as a project with two documents that can be read, and what the made-up library needs for
/// the numbers of the chooser: summaries, and one recording that was taken out of the memory.
fn a_project_with_documents(screen: &mut Screen, documents: &std::path::Path) {
    std::fs::write(documents.join("Предложение.txt"), "Прототип: 12 рабочих дней").unwrap();
    std::fs::write(documents.join("Бриф.md"), "Заказчик: Марина").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.to_owned()]).unwrap();
    sum_up(screen, &[1, 5, 6]);
    screen.act(Action::Remember(id(6), false));
}

/// The frame of the window with the navigation on the left: the modes, the project chooser, the files in work,
/// and the strip of a call that goes on while another mode is open.
#[test]
fn the_frame_with_the_navigation_on_the_left() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let documents = tempfile::tempdir().unwrap();
        let mut screen = Screen::new(dark);
        a_project_with_documents(&mut screen, documents.path());
        screen.act(Action::Choose(Some(id(901))));
        // The documents are counted on a thread of their own, and the number appears when it is known.
        screen.wait_for("the documents to be counted", |screen| screen.said_of(CHOOSER).contains("2 документа"));
        assert_eq!(screen.said_of(CHOOSER), "Работа, 2 документа · 2 записи");

        screen.open_chooser();
        screen.harness.get_by_label("Учёба").hover();
        screen.settle();
        assert_eq!(screen.said_of("Работа"), "2 документа · 2 записи, 1 в памяти");
        screen.save(&format!("chooser-{theme}"));
        screen.right_click("Учёба");
        screen.harness.get_by_label("Переименовать").hover();
        screen.settle();
        screen.save(&format!("chooser-folder-{theme}"));
        screen.press(egui::Key::Escape);

        screen.click("Медиа");
        files_in_work(&mut screen);
        screen.save(&format!("media-{theme}"));

        // A call goes on: its screen, and then the strip above every other mode.
        in_a_call(&mut screen);
        screen.click("Записи");
        assert!(screen.has("Идёт созвон · Работа"));
        screen.save(&format!("strip-records-{theme}"));
        screen.click("Созвон по редизайну.m4a");
        screen.save(&format!("strip-{theme}"));
        screen.click("Медиа");
        screen.save(&format!("strip-media-{theme}"));
        screen.click("Эфир");
        assert!(!screen.has("Идёт созвон · Работа"), "the screen of the call says it all itself");
        screen.save(&format!("live-{theme}"));

        // The smallest window.
        screen.harness.set_size(MIN_SIZE);
        screen.settle();
        screen.save_any(&format!("small-call-{theme}"));
        screen.click("Записи");
        screen.save_any(&format!("small-strip-{theme}"));
        screen.open_chooser();
        screen.save_any(&format!("small-chooser-{theme}"));
    }
}

/// The same window with the navigation at the top: the modes are tabs in a bar, and the project chooser stands
/// in that bar.
#[test]
fn the_frame_with_the_navigation_at_the_top() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let documents = tempfile::tempdir().unwrap();
        let mut screen = Screen::top(dark);
        screen.save(&format!("top-records-{theme}"));
        a_project_with_documents(&mut screen, documents.path());
        screen.click("Созвон по редизайну.m4a");
        screen.save(&format!("top-transcript-{theme}"));

        screen.act(Action::Choose(Some(id(901))));
        // The documents are counted on a thread of their own, and the number appears when it is known.
        screen.wait_for("the documents to be counted", |screen| screen.said_of(CHOOSER).contains("2 документа"));
        screen.open_chooser();
        screen.harness.get_by_label("Учёба").hover();
        screen.settle();
        screen.save(&format!("top-chooser-{theme}"));
        screen.press(egui::Key::Escape);

        screen.click("Медиа");
        screen.save(&format!("top-drop-{theme}"));
        let files = files_in_work(&mut screen);
        screen.save(&format!("top-media-{theme}"));
        screen.act(Action::Show(View::Session(files[0].clone())));
        screen.save(&format!("top-processing-{theme}"));

        screen.click("Эфир");
        screen.save(&format!("top-record-{theme}"));
        in_a_call(&mut screen);
        screen.save(&format!("top-call-{theme}"));
        screen.click("Записи");
        screen.save(&format!("top-strip-{theme}"));
        screen.app().sidebar.collapsed = true;
        screen.settle();
        screen.save(&format!("top-compact-{theme}"));
        screen.app().sidebar.collapsed = false;

        // The smallest window.
        screen.harness.set_size(MIN_SIZE);
        screen.settle();
        screen.save_any(&format!("top-small-strip-{theme}"));
        screen.click("Эфир");
        screen.save_any(&format!("top-small-call-{theme}"));
        screen.open_chooser();
        screen.save_any(&format!("top-small-chooser-{theme}"));
    }
}

/// The modes and what stands around them, in the four languages and both places.
#[test]
fn the_frame_in_every_language() {
    for (language, code, _) in Language::ALL {
        for (navigation, place) in [(Navigation::Left, "left"), (Navigation::Top, "top")] {
            let mut screen = Screen::with_navigation(true, common::installed(), navigation);
            screen.app().language = language;
            in_a_call(&mut screen);
            screen.act(Action::Choose(Some(id(902))));
            screen.act(Action::Show(View::Entry(id(1))));
            screen.save(&format!("lang-{code}-frame-{place}"));
            screen.harness.set_size(MIN_SIZE);
            screen.settle();
            screen.save_any(&format!("lang-{code}-frame-{place}-small"));
        }
    }
}

/// The screen of a call in the four languages and both places of the navigation, at the smallest window: the row
/// with the model and what it knows has the least room there.
#[test]
fn the_call_in_every_language() {
    for (language, code, _) in Language::ALL {
        for (navigation, place) in [(Navigation::Left, "left"), (Navigation::Top, "top")] {
            let documents = tempfile::tempdir().unwrap();
            let mut screen = Screen::with_navigation(false, common::installed(), navigation);
            a_project_of_some_months(&mut screen, documents.path());
            screen.app().language = language;
            screen.app().mode = Mode::Live;
            in_a_call(&mut screen);
            screen.save(&format!("lang-{code}-call-{place}"));
            screen.harness.set_size(MIN_SIZE);
            screen.settle();
            screen.save_any(&format!("lang-{code}-call-{place}-small"));
        }
    }
}

#[test]
fn a_call_before_anything_is_said_or_connected() {
    let mut screen = Screen::new(true);
    screen.app().mode = Mode::Live;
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
        // Here the menu of the kinds of file begins with the summary alone.
        screen.click("Экспорт");
        screen.harness.get_by_label("Только итоги").hover();
        screen.settle();
        screen.save(&format!("summary-export-{theme}"));
        screen.press(egui::Key::Escape);
        // Checking a task changes the text of the summary, here and on disk.
        // The box comes after the text that names it.
        screen.harness.get_all_by_label_contains("Поправить два оттенка").last().unwrap().click();
        screen.settle();
        let saved = screen.app().library.entry(&id(1)).unwrap().summary.unwrap().text;
        assert!(saved.contains("- [x] Поправить два оттенка"), "{saved}");
        // The tab says how many notes are kept.
        screen.click("Вопросы 2");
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

/// A recording in a project: the switch for the memory at the right end of its title row, and the list on the left
/// saying which recordings the project remembers.
#[test]
fn a_recording_in_a_project_says_whether_the_project_remembers_it() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        // "Работа" with "Созвоны" inside it, and "Учёба". The interview joins the two recordings of the first one.
        projects(&mut screen, &[901, 903]);
        screen.act(Action::Move(vec![id(2)], Some(id(901))));
        sum_up(&mut screen, &[1, 2, 5]);
        screen.act(Action::Remember(id(2), false));
        screen.act(Action::Show(View::Entry(id(1))));
        assert!(screen.has("В памяти проекта"));
        screen.save(&format!("transcript-memory-{theme}"));
        // What the switch means, for the pointer that rests on it.
        screen.harness.get_by_label("В памяти проекта").hover();
        screen.settle();
        assert!(screen.shows("в следующих созвонах проекта «Работа»"));
        screen.save(&format!("transcript-memory-hint-{theme}"));

        // The smallest window, right after a call: its text is still being made exact.
        let call = screen.app().entry(&id(1)).unwrap().as_ref().clone();
        let session = screen.app().add_session_for_test("Созвон по редизайну", Source::File("call.m4a".into()));
        for event in [Event::Started, Event::Saved(Box::new(call)), Event::Fraction { fraction: 0.4, eta: None }] {
            screen.app().on_event(&session, event);
        }
        screen.harness.set_size(echo::app::MIN_SIZE);
        screen.settle();
        assert!(screen.has("Уточняю текст 40%") && screen.has("В памяти проекта"));
        screen.save_any(&format!("transcript-memory-small-{theme}"));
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
    screen.folder_commands("Работа");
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
    assert_eq!(summary.text, ANSWER);
    assert_eq!(summary.model, "Claude Opus");
    assert!(screen.harness.query_by_label("Собрать заново").is_some());

    screen.click("Вопросы");
    screen.click("Какие задачи на мне?");
    screen.wait("the answer", |app| !app.library.entry(&id(1)).unwrap().notes.is_empty());
    assert_eq!(screen.app().library.entry(&id(1)).unwrap().notes[0].question, "Какие задачи на мне?");
    // Nothing keeps running for a recording that nobody looks at.
    screen.act(Action::Show(View::Records));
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
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(entry.id.clone()), Tab::Summary));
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
    assert_eq!(screen.said_of(CHOOSER), "Все записи", "what is in the library is not known yet");
    assert!(screen.harness.query_by_label("Эфир").is_some());
    screen.harness.get_by_label("Эфир").click();
    screen.harness.run_steps(4);
    assert_eq!(screen.app().view(), View::Live, "everything else can be used");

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
    // Nobody has seen what is in it, so the chooser does not say that it is empty.
    assert_eq!(screen.said_of(CHOOSER), "Все записи");
}

#[test]
fn a_new_computer_is_offered_the_model() {
    let mut screen = Screen::new(true);
    screen.app().tools.model = None;
    // The model is offered where files are turned into text.
    screen.click("Медиа");
    screen.save("no-model-dark");
    // Not clicked: that would download a real file into the real folder.
    assert!(screen.harness.query_by_label("Скачать модель распознавания (1.6 ГБ)").is_some());
    assert!(!screen.has("Выбрать файл"), "one thing to do at a time");

    // A call can be recorded all the same. Only its text has to wait, and the switch says why it stays off.
    screen.click("Эфир");
    screen.save("record-no-model-dark");
    let switch = "Живой текст и подсказки. Сначала скачайте модель распознавания";
    for chosen in [true, false] {
        screen.app().settings.live_text = chosen;
        screen.click(switch);
        assert_eq!(screen.app().settings.live_text, chosen, "a switch that cannot be turned on changes nothing");
    }
    screen.app().settings.live_text = true;
    assert!(screen.harness.query_by_label("Начать запись").is_some());
    screen.app().tools.model = Some("ggml-large-v3-turbo.bin".into());
    screen.settle();
    assert!(screen.harness.query_by_label("Живой текст и подсказки").is_some());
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
    let tools = common::real_tools();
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
    assert_eq!(screen.app().view(), View::Records, "the window opens with the recordings");
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(screen.app().view(), View::Entry(id(1)));
    screen.click("Эфир");
    assert_eq!(screen.app().view(), View::Live);
    screen.click("Медиа");
    assert_eq!(screen.app().view(), View::Media);
    screen.click("Записи");
    assert_eq!(screen.app().view(), View::Entry(id(1)), "the recording is still open there");
    screen.choose("Учёба");
    assert_eq!(screen.listed(), ["Лекция. Сетки и ритм.mov"]);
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
    screen.open_chooser();
    screen.click("Новая папка");
    screen.harness.event(egui::Event::Text("Клиенты".into()));
    screen.settle();
    screen.press(egui::Key::Enter);
    assert!(screen.app().meta.folders.iter().any(|folder| folder.name == "Клиенты"));
    assert!(screen.app().library.root().join("Клиенты").is_dir());

    // The new folder is the chosen one, and it is empty. The search is tried on all recordings.
    screen.act(Action::Choose(None));
    screen.app().sidebar.search = "интервью".into();
    screen.settle();
    assert!(screen.harness.query_by_label("Планёрка.wav").is_none());
    assert!(screen.harness.query_by_label("Интервью с пользователем.m4a").is_some());
}

/// The whole way from a file to a text, with the real Whisper. The Mac speaks the test phrase itself.
#[test]
#[ignore = "needs a Mac with ffmpeg, whisper-cli, a model and the Milena voice"]
fn a_dropped_file_becomes_a_transcript() {
    let mut screen = Screen::with_tools(true, common::real_tools());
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
    while !matches!(screen.app().view(), View::Entry(_)) {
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
        screen.save(&format!("lang-{code}-records"));
        screen.act(Action::Show(View::Media));
        screen.save(&format!("lang-{code}-drop"));
        screen.act(Action::Show(View::Live));
        screen.save(&format!("lang-{code}-record"));
    }
}

#[path = "common/season.rs"]
mod season;

/// "Обзор" in both themes: a library without a summary, then a season of work with its numbers, its chart and its
/// tasks, a bar under the pointer, a task that was just ticked, the three periods, one project, a week in which
/// nothing was recorded, a wide window, the smallest one, more months than the chart shows, and a library without
/// recordings.
#[test]
fn the_overview_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        screen.app().overview.zone = Some(season::moscow());
        screen.act(Action::Switch(Mode::Overview));
        season::counted(&mut screen);
        screen.save(&format!("overview-no-summaries-{theme}"));

        season::season(&mut screen);
        season::counted(&mut screen);
        screen.save(&format!("overview-{theme}"));
        // What a bar tells a pointer that rests on it.
        screen.harness.get_by_label_contains("Пн, 21 декабря").hover();
        screen.settle();
        assert_eq!(screen.harness.query_all_by_label_contains("Пн, 21 декабря").count(), 2);
        screen.save(&format!("overview-bar-{theme}"));
        // A task that was ticked here stays where it is, with a line through it.
        {
            let boxes = screen.harness.query_all_by_role(egui::accesskit::Role::CheckBox);
            let label = |task: &egui_kittest::Node<'_>| egui_kittest::kittest::NodeT::accesskit_node(task).label();
            let mut tasks = boxes.filter(|task| label(task).is_some_and(|label| label.contains("Отправить Марине")));
            tasks.next().expect("the task is listed").click();
        }
        season::counted(&mut screen);
        screen.save(&format!("overview-ticked-{theme}"));
        for (period, name) in [("7 дней", "week"), ("Всё время", "all-time")] {
            screen.click(period);
            season::counted(&mut screen);
            screen.save(&format!("overview-{name}-{theme}"));
        }
        // One project, with the folder inside it. The rows by project have nothing to compare there.
        screen.act(Action::Choose(Some(id(901))));
        screen.click("30 дней");
        season::counted(&mut screen);
        assert!(screen.has("Обзор: Работа") && !screen.has("По проектам"));
        screen.save(&format!("overview-project-{theme}"));
        // A folder whose last recording is older than a week.
        screen.act(Action::Choose(Some(id(903))));
        screen.click("7 дней");
        season::counted(&mut screen);
        assert!(screen.shows("За последние 7 дней записей нет"));
        screen.save(&format!("overview-nothing-in-period-{theme}"));

        // With the list put away the four tiles stand in one row.
        screen.act(Action::Choose(None));
        screen.click("30 дней");
        screen.app().sidebar.collapsed = true;
        season::counted(&mut screen);
        screen.save(&format!("overview-wide-{theme}"));
        screen.app().sidebar.collapsed = false;
        // The smallest window: the tasks stand under the numbers, and are reached by scrolling.
        screen.harness.set_size(MIN_SIZE);
        season::counted(&mut screen);
        screen.save_any(&format!("overview-small-{theme}"));
        screen.harness.get_by_label("за всё время").scroll_to_me();
        screen.harness.run_steps(4);
        screen.harness.get_by_label_contains("Пекарня: знакомство, ").scroll_to_me();
        screen.settle();
        screen.save_any(&format!("overview-small-tasks-{theme}"));

        // More than two years of recordings: the chart says that it leaves the older months out. In the narrowest
        // column that the numbers get beside the tasks, the legend gives the row of the title up to those words.
        screen.harness.set_size(egui::vec2(1238.0, echo::app::SIZE.y));
        season::add(&mut screen, [season::file(242, "Давняя лекция.mp4", "2023-05-05T10:00:00.000Z", 7200.0)]);
        season::counted(&mut screen);
        screen.click("Всё время");
        season::counted(&mut screen);
        assert!(screen.has("показаны последние 24 месяца"));
        // Back from the tasks to the top of the numbers.
        screen.harness.get_by_label_contains("Записи: ").scroll_to_me();
        screen.settle();
        screen.save_any(&format!("overview-months-cut-{theme}"));

        // A library in which nothing was recorded yet.
        screen.harness.set_size(echo::app::SIZE);
        let library = screen.app().library.clone();
        for entry in library.entries() {
            library.delete(&entry.id).unwrap();
        }
        screen.act(Action::OpenLibrary);
        season::counted(&mut screen);
        assert!(screen.has("Записать созвон"));
        screen.save(&format!("overview-empty-{theme}"));
    }
}

/// "Обзор" in the four languages and both places of the navigation, in a window of the usual size and in the
/// smallest one. The dark theme has the navigation on the left here, and the light one has it at the top.
#[test]
fn the_overview_in_every_language() {
    for (language, code, _) in Language::ALL {
        for (navigation, place) in [(Navigation::Left, "left"), (Navigation::Top, "top")] {
            let mut screen = Screen::with_navigation(navigation == Navigation::Left, common::installed(), navigation);
            screen.app().language = language;
            screen.app().overview.zone = Some(season::moscow());
            season::season(&mut screen);
            screen.act(Action::Switch(Mode::Overview));
            season::counted(&mut screen);
            screen.save(&format!("lang-{code}-overview-{place}"));
            screen.harness.set_size(MIN_SIZE);
            season::counted(&mut screen);
            screen.save_any(&format!("lang-{code}-overview-{place}-small"));
        }
    }
}

/// A conversation about the project "Работа" as it was left the day before: two questions with their answers,
/// who wrote them, and the recordings whose places the model was given.
fn a_conversation(screen: &mut Screen) {
    use echo_core::chat::{Conversation, Source, Turn};
    let source = |entry: u32, name: &str, created: &str, at: f64| Source {
        entry: id(entry),
        name: name.into(),
        created_at: created.into(),
        at,
    };
    let first = Turn {
        question: "Что решили по карточке товара?".into(),
        answer: "Берём **первый вариант**: цена и кнопка всегда на экране, даже когда человек листает отзывы. \
                 Второй проверим на маленькой группе пользователей.\n\n\
                 - Макеты и список вопросов для теста будут к четвергу.\n\
                 - Галерея листается прямо в карточке, а по нажатию открывается крупно."
            .into(),
        model: Some("Claude Opus".into()),
        asked_at: "2026-12-21T12:05:00.000Z".into(),
        sources: vec![source(1, "Созвон по редизайну", "2026-12-22T09:30:00.000Z", 946.0)],
        ..Turn::default()
    };
    let second = Turn {
        question: "А что мешает выпустить раньше?".into(),
        answer: "Две вещи:\n\n1. Контраст серых подписей проходит проверку не везде, два оттенка надо поправить.\n\
                 2. На планёрке договорились сначала закрыть задачи прошлого спринта."
            .into(),
        model: Some("Claude Sonnet".into()),
        asked_at: "2026-12-21T12:07:00.000Z".into(),
        sources: vec![
            source(1, "Созвон по редизайну", "2026-12-22T09:30:00.000Z", 1182.0),
            source(6, "Планёрка", "2026-12-07T08:00:00.000Z", 120.0),
        ],
        ..Turn::default()
    };
    let conversation = Conversation { turns: vec![first, second], ..Conversation::default() };
    screen.app().library.save_conversation(Some(&id(901)), &conversation).unwrap();
}

/// Waits until the conversation about the chosen folder is on the screen, with what its model knows.
fn chat_is_open(screen: &mut Screen) {
    screen.settle();
    screen.wait("the conversation", |app| {
        let scope = app.sidebar.folder.clone();
        app.access == Access::Open && app.chat.thread(&scope).is_some() && !app.chat.is_busy()
    });
}

/// "Чат" in both themes: without a model, with nothing asked yet, a conversation that was kept, an answer that is
/// being written and one that failed, a question of several lines, and the smallest window.
#[test]
fn the_chat_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        screen.app().chat.now = || "2026-12-22T12:00:00.000Z".to_owned();
        screen.act(Action::Switch(Mode::Chat));
        chat_is_open(&mut screen);
        screen.save(&format!("chat-no-model-{theme}"));

        connected(&mut screen);
        projects(&mut screen, &[901]);
        sum_up(&mut screen, &[1, 6]);
        screen.act(Action::Choose(Some(id(901))));
        chat_is_open(&mut screen);
        assert!(screen.has("Что решили в прошлый раз?"));
        screen.save(&format!("chat-empty-{theme}"));

        // The conversation of yesterday is on the disk: another start of Echo finds it.
        a_conversation(&mut screen);
        screen.act(Action::OpenLibrary);
        chat_is_open(&mut screen);
        assert!(screen.shows("Берём первый вариант"));
        screen.save(&format!("chat-{theme}"));

        // The stand-in begins this answer and never ends it.
        screen.act(Action::AskChat("Tell me a long story about the prototype".into()));
        screen.wait("the first words", |app| {
            let thread = app.chat.thread(&Some(id(901)));
            thread.and_then(|thread| thread.asking.as_ref()).is_some_and(|asking| asking.text == "Once")
        });
        screen.save(&format!("chat-writing-{theme}"));
        screen.act(Action::StopChat);
        // And this one it refuses, the way a used-up subscription does.
        screen.act(Action::AskChat("What is my limit?".into()));
        screen.wait("the refusal", |app| {
            let thread = app.chat.thread(&Some(id(901)));
            thread.and_then(|thread| thread.asking.as_ref()).is_some_and(|asking| asking.problem.is_some())
        });
        screen.save(&format!("chat-failed-{theme}"));

        // The models of the connection are listed above the button, which stands at the foot of the screen.
        screen.click("Модель для ответов: Claude Opus");
        screen.harness.get_by_label("Sonnet").hover();
        screen.settle();
        screen.save(&format!("chat-models-{theme}"));
        screen.press(egui::Key::Escape);

        // A question of several lines makes its field higher.
        screen.harness.get_all_by_role(egui::accesskit::Role::MultilineTextInput).last().unwrap().focus();
        screen.settle();
        screen.type_text("Сравни два варианта карточки:\nчто говорили про цену,\nа что про фотографии?");
        screen.save(&format!("chat-typing-{theme}"));
        screen.harness.set_size(MIN_SIZE);
        chat_is_open(&mut screen);
        screen.save_any(&format!("chat-small-{theme}"));

        // The model cannot be reached: the reason stands above the field. And a conversation without any model
        // can still be read.
        screen.harness.set_size(egui::vec2(1300.0, 750.0));
        screen.act(Action::NewChat);
        screen.click("Начать новый");
        chat_is_open(&mut screen);
        a_conversation(&mut screen);
        screen.act(Action::OpenLibrary);
        chat_is_open(&mut screen);
        screen.app().ai.state = State::Broken(Problem::SignedOut);
        screen.settle();
        screen.save(&format!("chat-unreachable-{theme}"));
        screen.app().settings.ai.service = None;
        screen.settle();
        screen.save(&format!("chat-read-only-{theme}"));
    }
}

/// "Чат" in the four languages and both places of the navigation, in a window of the usual size and in the
/// smallest one. The dark theme has the navigation on the left here, and the light one has it at the top.
#[test]
fn the_chat_in_every_language() {
    for (language, code, _) in Language::ALL {
        for (navigation, place) in [(Navigation::Left, "left"), (Navigation::Top, "top")] {
            let mut screen = Screen::with_navigation(navigation == Navigation::Left, common::installed(), navigation);
            screen.app().language = language;
            connected(&mut screen);
            projects(&mut screen, &[901]);
            sum_up(&mut screen, &[1, 6]);
            screen.act(Action::Choose(Some(id(901))));
            screen.act(Action::Switch(Mode::Chat));
            chat_is_open(&mut screen);
            screen.save(&format!("lang-{code}-chat-{place}-empty"));
            a_conversation(&mut screen);
            screen.act(Action::OpenLibrary);
            chat_is_open(&mut screen);
            screen.save(&format!("lang-{code}-chat-{place}"));
            screen.harness.set_size(MIN_SIZE);
            chat_is_open(&mut screen);
            screen.save_any(&format!("lang-{code}-chat-{place}-small"));
        }
    }
}

#[path = "common/talks.rs"]
mod talks;

/// Puts made-up calls into the library behind the back of the window, each with an empty file where its sound would
/// be, so that the player is there. Nothing is ever played.
fn add_calls(screen: &mut Screen, calls: Vec<echo_core::Entry>) {
    let library = screen.app().library.clone();
    for call in &calls {
        library.add(call).unwrap();
        let ending = call.file_extension.as_deref().unwrap_or("m4a");
        std::fs::write(library.media_dir().join(format!("{}.{ending}", call.id)), "").unwrap();
    }
    screen.act(Action::OpenLibrary);
    screen.wait("the library", |app| app.access == Access::Open);
}

/// "Разбор" in both themes: a call that was tense, with one kind of moments chosen and with the sound standing in
/// its middle, a calm one, one without a single moment, one that is being analysed, one with a single side, one
/// that nobody has looked at, the same without a model, the smallest window, and the narrow page beside a video.
#[test]
fn the_analysis_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        let day = "2026-12-22T10:00:00.000Z";
        let reading = talks::tense(305, "Созвон в разборе", day);
        talks::the_model_finds(
            "Созвон в разборе",
            &format!("{}\n(stay)", talks::answer(&reading, &talks::TENSE_MOMENTS[..4])),
        );
        add_calls(
            &mut screen,
            vec![
                talks::analysed(talks::tense(301, "Созвон о сроках", day), &talks::TENSE_MOMENTS),
                talks::analysed(talks::calm(302, "Сверка каталога", day), &talks::CALM_MOMENTS),
                talks::analysed(talks::calm(303, "Короткая сверка", day), &[]),
                talks::one_sided(304, "Заметки вслух", day),
                reading,
                talks::tense(306, "Созвон без разбора", day),
                talks::analysed(talks::tense(307, "Созвон о правках", day), &talks::TENSE_MOMENTS[..6]),
                echo_core::Entry {
                    file_name: "Созвон с видео.mov".into(),
                    file_extension: Some("mov".into()),
                    ..talks::analysed(talks::tense(308, "Созвон с видео", day), &talks::TENSE_MOMENTS)
                },
            ],
        );
        screen.app().tab = Tab::Analysis;
        screen.act(Action::Show(View::Entry(id(301))));
        screen.save(&format!("analysis-tense-{theme}"));
        assert!(screen.shows("Напряжённо") && screen.shows("Из чего сложилось"));
        // Only the moments of tension, and the sound stands where one of them is.
        screen.click("Напряжение 5");
        screen.app().transcript.play_made_up(228.0);
        screen.settle();
        screen.save(&format!("analysis-tense-filtered-{theme}"));
        screen.harness.set_size(MIN_SIZE);
        screen.settle();
        screen.save_any(&format!("analysis-small-{theme}"));
        // The whole page at once, in a window that is high enough for it.
        screen.click("Все 11");
        screen.harness.set_size(egui::vec2(1300.0, 2100.0));
        screen.settle();
        screen.save_any(&format!("analysis-whole-{theme}"));
        screen.harness.set_size(egui::vec2(1300.0, 750.0));

        screen.act(Action::Show(View::Entry(id(302))));
        screen.save(&format!("analysis-calm-{theme}"));
        screen.act(Action::Show(View::Entry(id(303))));
        assert!(screen.shows("Напряжённых мест нет"));
        screen.save(&format!("analysis-no-moments-{theme}"));
        screen.act(Action::Show(View::Entry(id(304))));
        screen.save(&format!("analysis-one-side-{theme}"));
        // People who want different things and work on it: the middle of the scale.
        screen.act(Action::Show(View::Entry(id(307))));
        assert!(screen.shows("Разногласия"));
        screen.save(&format!("analysis-working-{theme}"));
        // A file has no sides: one lane, and no tiles.
        screen.act(Action::Show(View::Entry(id(2))));
        screen.save(&format!("analysis-file-{theme}"));
        // Beside a large video the page is at its narrowest: the cards under each other, the tiles two in a row.
        screen.harness.set_size(egui::vec2(MIN_SIZE.x, 1500.0));
        screen.act(Action::Show(View::Entry(id(308))));
        screen.click("Увеличить видео");
        screen.save_any(&format!("analysis-beside-video-{theme}"));
        screen.harness.set_size(egui::vec2(1300.0, 750.0));
        screen.settle();

        // A model is looking at this one: four moments are there, and the answer goes on.
        screen.act(Action::Show(View::Entry(id(305))));
        screen.act(Action::Analyze(id(305)));
        screen.wait("four moments", |app| {
            app.studies
                .get(&id(305))
                .and_then(|study| study.analysis.as_ref())
                .is_some_and(|reading| reading.moments.len() == 4)
        });
        screen.save(&format!("analysis-reading-{theme}"));

        screen.act(Action::Show(View::Entry(id(306))));
        screen.save(&format!("analysis-none-{theme}"));
        screen.app().settings.ai.service = None;
        screen.settle();
        screen.save(&format!("analysis-no-model-{theme}"));
    }
}

/// The overview of a season of work in which a model has looked at five calls: the card under the chart says how
/// tense they were, day by day, on average, and which were the most tense.
#[test]
fn the_overview_says_how_tense_the_calls_were_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        screen.app().overview.zone = Some(season::moscow());
        season::season(&mut screen);
        let at = |day: u32| format!("2026-12-{day:02}T10:00:00.000Z");
        add_calls(
            &mut screen,
            vec![
                talks::analysed(talks::tense(301, "Созвон о сроках", &at(21)), &talks::TENSE_MOMENTS),
                talks::analysed(talks::calm(302, "Сверка каталога", &at(22)), &talks::CALM_MOMENTS),
                talks::analysed(talks::tense(303, "Созвон о правках", &at(15)), &talks::TENSE_MOMENTS[..6]),
                talks::analysed(talks::calm(304, "Короткая сверка", &at(9)), &[]),
                talks::analysed(talks::tense(305, "Созвон с заказчиком", &at(3)), &talks::TENSE_MOMENTS[4..9]),
                // Three on the first of the thirty days: side by side, next to the names of the scale.
                talks::analysed(
                    talks::tense(306, "Первый созвон", "2026-11-23T10:00:00.000Z"),
                    &talks::TENSE_MOMENTS[..6],
                ),
                talks::analysed(talks::calm(307, "Второй созвон", "2026-11-23T12:00:00.000Z"), &talks::CALM_MOMENTS),
                talks::analysed(
                    talks::tense(308, "Третий созвон", "2026-11-23T14:00:00.000Z"),
                    &talks::TENSE_MOMENTS[..3],
                ),
            ],
        );
        screen.harness.set_size(egui::vec2(1300.0, 1150.0));
        screen.act(Action::Switch(Mode::Overview));
        season::counted(&mut screen);
        assert!(screen.shows("Самые напряжённые"));
        screen.save_any(&format!("overview-tension-{theme}"));
    }
}
