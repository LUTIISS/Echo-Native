//! "Чат", the fifth mode: a conversation with a model about a project, a folder or all recordings, without a call.
//! The stand-in for Claude Code answers. What goes to the model with a question is searched for in
//! `echo_core::chat`, which has tests of its own.

mod common;
#[path = "common/season.rs"]
mod season;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{ANSWER, CHOOSER, Screen, call_text, connected, id, is, sum_up, talking, tell_the_model};
use echo::EchoApp;
use echo::ai::{self, Purpose, State};
use echo::app::{Access, Action, Dialog, MIN_SIZE, Mode, View};
use echo::chat::{Scope, Thread};
use echo::i18n::{Language, fill};
use echo::settings_window::Section;
use echo::study::Tab;
use echo::talk::{self, Kind, Talk};
use echo_ai::chat::Problem;
use echo_core::chat::{Conversation, Place, Turn};
use echo_core::settings::{Navigation, Settings};
use echo_core::{Entry, Note, Segment, Speaker};
use egui::accesskit::Role;
use egui::{Key, Modifiers, Rect, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use season::{add, call, in_folder, with_notes};

const BOTH: [Navigation; 2] = [Navigation::Left, Navigation::Top];

/// The conversation about the folder that is chosen, once it was read from the disk.
fn thread(app: &EchoApp) -> Option<&Thread> {
    app.chat.thread(&app.sidebar.folder.clone())
}

/// The questions that have their answers, the oldest first.
fn turns(app: &EchoApp) -> Vec<(String, String)> {
    let turns = thread(app).map(|thread| thread.conversation.turns.clone()).unwrap_or_default();
    turns.into_iter().map(|turn| (turn.question, turn.answer)).collect()
}

/// The answer to the last question that has one.
fn last_answer(app: &EchoApp) -> String {
    turns(app).pop().expect("a question was answered").1
}

/// Opens the mode and waits until the conversation about the chosen folder is on the screen, with what its model
/// knows. The clock of the test stands at noon of the day that the desk calls today, so the day is the same
/// wherever the test runs.
fn open_chat(screen: &mut Screen) {
    screen.app().chat.now = || "2026-12-22T12:00:00.000Z".to_owned();
    screen.click("Чат");
    opened(screen);
}

fn opened(screen: &mut Screen) {
    screen.settle();
    screen.wait("the conversation", |app| {
        let scope = app.sidebar.folder.clone();
        app.access == Access::Open && app.chat.thread(&scope).is_some() && !app.chat.is_busy()
    });
}

/// Types a question into the field at the foot of the screen and sends it with Enter.
fn type_question(screen: &mut Screen, question: &str) {
    field(screen).focus();
    screen.settle();
    screen.type_text(question);
    screen.press(Key::Enter);
}

/// The field for a question.
fn field(screen: &Screen) -> egui_kittest::Node<'_> {
    screen.harness.get_all_by_role(Role::MultilineTextInput).last().expect("the field for a question")
}

/// What stands in the field for a question.
fn typed(screen: &Screen) -> String {
    field(screen).accesskit_node().value().unwrap_or_default()
}

/// Asks about the chosen folder and waits for the end of the answer. Returns the answer.
fn ask(screen: &mut Screen, question: &str) -> String {
    screen.act(Action::AskChat(question.into()));
    answered(screen);
    last_answer(screen.app())
}

/// Waits until nothing is being answered any more, and nothing is being written to the disk.
fn answered(screen: &mut Screen) {
    screen.wait("the answer", |app| !app.chat.is_busy());
}

/// Whether the question that was asked last could not be answered, and why.
fn problem(app: &EchoApp) -> Option<Problem> {
    thread(app)?.asking.as_ref()?.problem.clone()
}

/// What the disk holds of the conversation about a folder, or about all recordings.
fn on_disk(screen: &mut Screen, scope: &Scope) -> Conversation {
    screen.app().library.conversation(scope.as_deref())
}

/// What the head of the chat says about its model: what it knows, and what is searched for it.
fn knows(screen: &mut Screen) -> String {
    let scope = screen.app().sidebar.folder.clone();
    screen.wait("what the model knows", |app| app.chat.knowledge(&scope).is_some());
    let said = |node: egui_kittest::Node<'_>| {
        let node = node.accesskit_node();
        node.label().or_else(|| node.value()).unwrap_or_default()
    };
    let is_about_knowing = |words: &String| ["знает", "ищет"].iter().any(|word| words.starts_with(word));
    let links = screen.harness.query_all_by_role(Role::Link).map(said);
    let labels = screen.harness.query_all_by_role(Role::Label).map(said);
    links.chain(labels).find(is_about_knowing).unwrap_or_default()
}

/// What is read aloud under the answers: who wrote each of them, and when.
fn written(screen: &Screen) -> Vec<String> {
    let labels = screen.harness.query_all_by_role(Role::Label);
    let said = labels.map(|node| node.accesskit_node().value().unwrap_or_default());
    said.filter(|said| said.starts_with("Claude ") && said.contains(" · ")).collect()
}

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

fn key(screen: &mut Screen, key: Key) {
    screen.harness.key_press_modifiers(Modifiers::COMMAND, key);
    screen.settle();
}

/// Which mode says that it is the open one, to whoever listens to the screen.
fn open_mode(screen: &Screen) -> Vec<String> {
    let tabs = screen.harness.query_all_by_role(Role::Tab);
    let open = tabs.filter(|tab| tab.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True));
    open.map(|tab| tab.accesskit_node().label().unwrap_or_default()).collect()
}

/// The folder "Работа" as a project with two documents that can be read and one that cannot. Three of its
/// recordings have been summed up: two lie in "Созвоны" inside it, and the interview joins them in the project.
fn a_project(screen: &mut Screen, documents: &Path) {
    for (name, text) in [("Предложение.txt", "Прототип: 12 рабочих дней"), ("Бриф.md", "Заказчик: Марина")]
    {
        std::fs::write(documents.join(name), text).unwrap();
    }
    std::fs::write(documents.join("Скан.pdf"), "not a pdf").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.to_owned()]).unwrap();
    library.move_to_folder(&id(2), Some(&id(901))).unwrap();
    sum_up(screen, &[1, 2, 6]);
}

// The mode

#[test]
fn the_chat_is_the_fifth_mode_in_the_rail_in_the_tabs_and_by_its_key() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        connected(&mut screen);
        // After the four that were there before it: under them in the rail, and to their right in the bar.
        let modes = ["Записи", "Эфир", "Медиа", "Обзор", "Чат"].map(|mode| place(&screen, mode));
        let follows = |pair: &[Rect]| match navigation {
            Navigation::Left => pair[0].bottom() <= pair[1].top() && pair[0].left() == pair[1].left(),
            Navigation::Top => pair[0].right() <= pair[1].left() && pair[0].top() == pair[1].top(),
        };
        assert!(modes.windows(2).all(follows), "{navigation:?}: {modes:?}");
        if navigation == Navigation::Top {
            assert!(modes[4].right() + 16.0 <= place(&screen, CHOOSER).left() + 0.5, "the chooser follows the modes");
        }

        open_chat(&mut screen);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Chat, vec!["Чат".to_owned()]));
        assert!(screen.has("Чат: Все записи"));
        // The list of recordings and the project chooser stay, as in every mode.
        assert!(screen.has("Голосовая заметка.m4a") && screen.has(CHOOSER), "{navigation:?}");

        // Its key is the next one in the row of the keys of the modes.
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Records);
        key(&mut screen, Key::Num5);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Chat, vec!["Чат".to_owned()]));
        // A digit alone is a digit, and behind the settings nothing changes.
        screen.press(Key::Num2);
        assert_eq!(screen.app().view(), View::Chat);
        key(&mut screen, Key::Num1);
        screen.click("Настройки");
        key(&mut screen, Key::Num5);
        assert_eq!(screen.app().view(), View::Records, "{navigation:?}: behind the settings");
        screen.act(Action::OpenSettings(None));
        // A recording that is clicked in the list opens among the recordings, and the chat keeps its place.
        key(&mut screen, Key::Num5);
        screen.click("Голосовая заметка.m4a");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Entry(id(3)), vec!["Записи".to_owned()]));

        // A call goes on: its strip lies above the chat as above every other mode, and leads to the call.
        screen.app().live = Some(talking(754));
        key(&mut screen, Key::Num5);
        opened(&mut screen);
        let (strip, head) = (place(&screen, "Идёт созвон"), place(&screen, "Чат: Все записи"));
        assert!(strip.bottom() <= head.top(), "{navigation:?}: {strip:?} {head:?}");
        assert!(screen.has("Остановить") && screen.has("Пульт поверх остальных окон"));
        screen.click("Идёт созвон");
        assert_eq!(screen.app().view(), View::Live);
    }
}

#[test]
fn a_question_typed_into_the_chat_is_answered_without_a_call() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    assert_eq!((screen.app().mode, screen.app().view()), (Mode::Chat, View::Chat));
    // Nothing was asked yet: the screen says what this is for, and offers three questions to begin with.
    assert!(screen.shows("Спросите что угодно") && screen.shows("получает подходящие места из их текста"));
    for question in ["Что решили в прошлый раз?", "Какие задачи ещё открыты?", "Что подготовить к следующему созвону?"]
    {
        assert!(screen.has(question), "{question}");
    }
    assert!(!screen.has("Новый разговор"), "there is nothing yet that a new conversation would take the place of");

    type_question(&mut screen, "Что решили по карточке товара?");
    assert_eq!(typed(&screen), "", "what was sent has left the field");
    answered(&mut screen);
    assert_eq!(turns(screen.app()), [("Что решили по карточке товара?".to_owned(), ANSWER.to_owned())]);
    // The question and its answer are on the screen, the answer as Markdown, and the first questions are gone.
    assert!(screen.shows("Что решили по карточке товара?") && screen.shows("Всё решили."));
    assert!(screen.has("Кратко") && !screen.shows("## Кратко"), "a heading is a heading");
    // Nothing in an answer can be clicked. A moment is the words that were written: no recording is open that it
    // could lead to. And the box of a task says whether the task is done, and cannot be ticked.
    assert!(screen.shows("Всё решили. [00:01]"));
    let task = screen.harness.get_all_by_role(Role::CheckBox).next().expect("the box of the task");
    let task = task.accesskit_node();
    assert_eq!((task.label().as_deref(), task.is_disabled()), (Some("Сделать макеты"), true));
    assert_eq!(task.toggled(), Some(egui::accesskit::Toggled::False), "it is still to do");
    assert!(!screen.has("Что решили в прошлый раз?") && !screen.shows("Спросите что угодно"));
    assert!(screen.has("Новый разговор"));
    // No call was begun for this.
    assert!(screen.app().call.is_none() && screen.app().talk.is_none());

    // One of the first questions is a question like any other.
    screen.click("Новый разговор");
    screen.click("Начать новый");
    screen.click("Какие задачи ещё открыты?");
    answered(&mut screen);
    assert_eq!(turns(screen.app()), [("Какие задачи ещё открыты?".to_owned(), ANSWER.to_owned())]);
}

/// A conversation is a column that a wide window does not fill. What is offered before the first question
/// belongs to the field at the foot of that column, and not to the middle of the screen.
#[test]
fn the_first_questions_stand_above_the_middle_of_the_field_in_a_window_of_any_width() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    for width in [MIN_SIZE.x, 1300.0, 2200.0] {
        screen.harness.set_size(vec2(width, 800.0));
        opened(&mut screen);
        // The foot: the model, the field and the button that sends, from one edge of the column to the other.
        let left = place(&screen, "Модель для ответов: Claude Opus").left();
        let right = place(&screen, "Отправить").right();
        let middle = (left + right) / 2.0;
        let first = ["Что решили в прошлый раз?", "Какие задачи ещё открыты?", "Что подготовить к следующему созвону?"];
        for question in first {
            let button = place(&screen, question);
            assert!((button.center().x - middle).abs() < 4.0, "{width}: {question} {button:?}, {left} to {right}");
            assert!(left <= button.left() && button.right() <= right, "{width}: {question} {button:?}");
        }
        let title = screen.harness.get_by_label("Спросите что угодно").rect();
        assert!((title.center().x - middle).abs() < 4.0, "{width}: {title:?}, {left} to {right}");
    }
    // In the widest of them the column ends long before the window does.
    assert!(place(&screen, "Отправить").right() < 2200.0 - 400.0);
}

#[test]
fn enter_sends_a_question_and_shift_with_enter_begins_a_new_line_in_a_field_that_grows() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    let one_line = field(&screen).rect();
    // What stands in the middle of the screen moves up as the foot under it grows.
    let middle = |screen: &Screen| place(screen, "Что решили в прошлый раз?").center().y;
    let at_first = middle(&screen);
    field(&screen).focus();
    screen.settle();
    screen.type_text("Сравни два варианта:");
    screen.harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
    screen.settle();
    screen.type_text("что говорили про цену?");
    assert_eq!(typed(&screen), "Сравни два варианта:\nчто говорили про цену?");
    assert!(turns(screen.app()).is_empty() && thread(screen.app()).unwrap().asking.is_none(), "nothing was sent");
    // The field has grown upwards by a line: its first line stands higher, and its last one no lower than before.
    let two_lines = field(&screen).rect();
    assert!(two_lines.top() < one_line.top() - 5.0, "{one_line:?} {two_lines:?}");
    assert!(two_lines.bottom() <= one_line.bottom() + 0.5, "{one_line:?} {two_lines:?}");
    assert!(middle(&screen) < at_first - 5.0, "the screen above it has given the room");
    // A question of many lines does not push the rest off the screen: after six the field stops growing, and
    // what was typed is scrolled in it.
    let mut moved = Vec::new();
    for _ in 0..12 {
        screen.harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
        screen.settle();
        moved.push(at_first - middle(&screen));
    }
    assert!(moved[0] < moved[2] && moved[2] < moved[3], "three, five and six lines: {moved:?}");
    assert_eq!(moved[11], moved[3], "fourteen lines take no more room than six: {moved:?}");
    assert!(moved[11] < 60.0, "{moved:?}");

    screen.press(Key::Enter);
    answered(&mut screen);
    let asked = turns(screen.app());
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0, "Сравни два варианта:\nчто говорили про цену?", "as it was typed, without the empty lines");
    assert_eq!(typed(&screen), "");
    assert!((field(&screen).rect().height() - one_line.height()).abs() < 1.0, "the field is one line high again");
    // The button at its end sends as well, and an empty field sends nothing.
    screen.click("Отправить");
    assert_eq!(turns(screen.app()).len(), 1);
    field(&screen).focus();
    screen.settle();
    screen.type_text("А что про фотографии?");
    screen.click("Отправить");
    answered(&mut screen);
    assert_eq!(turns(screen.app()).len(), 2);
}

// What the model remembers, and what it is told

#[test]
fn the_second_question_is_asked_in_the_conversation_of_the_first() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 1");
    ask(&mut screen, "Что решили по карточке товара?");
    // The program that answered the first question answers the third: it has heard the others.
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 3");
    // It is a model for answers: it was told how to answer in a chat, and it has no tools.
    let instructions = ask(&mut screen, "stand-in, which instructions");
    assert!(instructions.starts_with("You answer the questions of a person about their own work"), "{instructions}");
    // Another model has not heard the conversation. It is told what was asked and answered so far.
    screen.click("Модель для ответов: Claude Opus");
    screen.click("Sonnet");
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 1", "a new program for the new model");
    let told = ask(&mut screen, "А что дальше? stand-in, say it back");
    assert!(told.contains("А что дальше?") && !told.contains("# What was said"), "it remembers by itself: {told}");
    screen.click("Модель для ответов: Claude Sonnet");
    screen.click("Haiku");
    let told = ask(&mut screen, "И напоследок? stand-in, say it back");
    assert!(told.starts_with("# What was said in this conversation before"), "{told}");
    assert!(told.contains("I asked: Что решили по карточке товара?\nYou answered: ## Кратко\nВсё решили."), "{told}");
    let order = ["I asked: stand-in, which turn\nYou answered: turn 1", "You answered: turn 3", "А что дальше?"];
    let found: Vec<usize> = order.iter().map(|words| told.find(words).expect(words)).collect();
    assert!(found.windows(2).all(|pair| pair[0] < pair[1]), "in the order in which it was said: {told}");
    assert!(told.ends_with("И напоследок? stand-in, say it back"), "and the new question comes last: {told}");
}

#[test]
fn the_model_of_a_project_is_told_its_documents_and_what_it_remembers_the_newest_first() {
    let documents = tempfile::tempdir().unwrap();
    let mut screen = Screen::new(true);
    connected(&mut screen);
    a_project(&mut screen, documents.path());
    screen.choose("Работа");
    open_chat(&mut screen);
    assert!(screen.has("Чат: Работа"));
    assert_eq!(knows(&mut screen), "знает 2 документа и 3 созвона · ищет в тексте 3 записей");

    let told = ask(&mut screen, "С чего начать? stand-in, say it back");
    assert!(told.starts_with("# Project: Работа\n\nРедизайн карточки товара\n"), "{told}");
    let parts = [
        "# Documents of the project",
        "Заказчик: Марина",
        "Прототип: 12 рабочих дней",
        "# Notes from earlier calls of this project, the newest first",
        "## Созвон по редизайну, 2026-12-22\n## Кратко\nИтоги записи 1",
        "## Интервью с пользователем, 2026-12-22\n## Кратко\nИтоги записи 2",
        "## Планёрка, 2026-12-07\n## Кратко\nИтоги записи 6",
        "С чего начать? stand-in, say it back",
    ];
    let found: Vec<usize> =
        parts.iter().map(|part| told.find(part).unwrap_or_else(|| panic!("{part}: {told}"))).collect();
    assert!(found.windows(2).all(|pair| pair[0] < pair[1]), "{found:?}: {told}");
    assert!(!told.contains("not a pdf") && !told.contains("Итоги записи 5"), "{told}");

    // The words about what it knows lead to the window of the project, where its documents are.
    let words = knows(&mut screen);
    assert_eq!(screen.harness.get_by_label(&words).accesskit_node().role(), Role::Link);
    screen.click(&words);
    let shown = screen.app().project_window.as_ref().map(|window| window.folder.id.clone());
    assert_eq!(shown, Some(id(901)));
    screen.click("Готово");

    // A recording that was taken out of the memory of the project is not shown to its model here either.
    let library = screen.app().library.clone();
    library.set_in_project_memory(&id(6), false).unwrap();
    screen.act(Action::OpenLibrary);
    opened(&mut screen);
    assert_eq!(knows(&mut screen), "знает 2 документа и 2 созвона · ищет в тексте 2 записей");
    // What the model knows has changed. So the next question goes to a new one, which is told what is known
    // now, and what was said in the conversation before.
    let told = ask(&mut screen, "А дальше? stand-in, say it back");
    let (known, said) = told.split_once("# What was said in this conversation before").expect("it is told again");
    assert!(known.starts_with("# Project: Работа") && known.contains("Итоги записи 2"), "{known}");
    assert!(!known.contains("Итоги записи 6") && !known.contains("Планёрка"), "{known}");
    assert!(said.starts_with("\n\nI asked: С чего начать? stand-in, say it back\nYou answered: # Project:"), "{said}");
    // Nor is the text of that recording searched. Before it was taken out, its name alone would have found it.
    screen.click("Новый разговор");
    screen.click("Начать новый");
    answered(&mut screen);
    let about_it = "Что было на планёрке? stand-in, say it back";
    let told = ask(&mut screen, about_it);
    assert!(told.starts_with("# Project: Работа") && told.ends_with(about_it), "{told}");
    assert!(!told.contains("(Places from the recordings") && !told.contains("Планёрка,"), "{told}");
    library.set_in_project_memory(&id(6), true).unwrap();
    screen.act(Action::OpenLibrary);
    opened(&mut screen);
    let told = ask(&mut screen, "И всё же, что было на планёрке? stand-in, say it back");
    assert!(told.contains("## Recording: Планёрка, 2026-12-07"), "{told}");
}

/// A document of a project that is too long to be told whole is known by its beginning, and with every question
/// the model gets the passages of it that fit: as during a call.
#[test]
fn a_document_that_is_too_long_to_be_told_whole_is_searched_for_the_question() {
    let documents = tempfile::tempdir().unwrap();
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // Three thousand points that say the same, and one in the middle that says something else.
    let point = |number: usize| match number {
        1500 => "Гарантия на прототип: 36 месяцев, считая со дня приёмки.\n\n".to_owned(),
        _ => format!("Пункт {number}. Стороны согласуют макеты до начала работ и записывают замечания.\n\n"),
    };
    let contract: String = (0..3000).map(point).collect();
    assert!(contract.len() > 300_000, "{} bytes", contract.len());
    std::fs::write(documents.path().join("Договор.txt"), &contract).unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.path().to_owned()]).unwrap();
    screen.act(Action::OpenLibrary);
    screen.choose("Работа");
    open_chat(&mut screen);
    assert!(knows(&mut screen).starts_with("знает 1 документ"), "{}", knows(&mut screen));

    let told = ask(&mut screen, "Какая гарантия на прототип? stand-in, say it back");
    let (known, with_question) = told.split_once("(From the documents of the project:").expect("passages");
    assert!(known.contains("## Договор.txt\nПункт 0. Стороны согласуют макеты"), "the beginning is known");
    assert!(!known.contains("Гарантия на прототип: 36 месяцев"), "the middle is not");
    assert!(with_question.contains("Гарантия на прототип: 36 месяцев, считая со дня приёмки."), "{with_question}");
    assert!(with_question.ends_with("Какая гарантия на прототип? stand-in, say it back"));
    assert!(with_question.len() < 10_000, "{} bytes with the question", with_question.len());
    assert!(told.len() < contract.len() * 2 / 3, "{} bytes of {}", told.len(), contract.len());
}

#[test]
fn a_plain_folder_all_recordings_and_a_folder_with_nothing_each_tell_their_model_what_they_have() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    sum_up(&mut screen, &[1, 2, 5, 6]);
    let library = screen.app().library.clone();
    let empty = library.create_folder("Пустая", None).unwrap().id;
    screen.act(Action::OpenLibrary);

    // A folder that is no project and lies in none remembers its own recordings, as it does for a call.
    screen.choose("Учёба");
    open_chat(&mut screen);
    assert!(screen.has("Чат: Учёба"));
    assert_eq!(knows(&mut screen), "знает 1 созвон · ищет в тексте 1 записи");
    let told = ask(&mut screen, "Что было на лекции? stand-in, say it back");
    assert!(!told.contains("# Project:"), "{told}");
    assert!(told.starts_with("# Notes from earlier calls of this project, the newest first"), "{told}");
    assert!(told.contains("## Лекция. Сетки и ритм, 2026-12-10\n## Кратко\nИтоги записи 5"), "{told}");
    assert!(!told.contains("Итоги записи 1"), "what lies in another folder is not told: {told}");

    // All recordings: the notes of every recording that has some, the newest first, and no project.
    screen.act(Action::Choose(None));
    opened(&mut screen);
    assert!(screen.has("Чат: Все записи"));
    assert_eq!(knows(&mut screen), "знает 4 созвона · ищет в тексте 7 записей");
    // They are no project and have no window: the words say something and lead nowhere.
    let words = knows(&mut screen);
    assert_eq!(screen.harness.get_by_label(&words).accesskit_node().role(), Role::Label);
    let told = ask(&mut screen, "Что нового? stand-in, say it back");
    let notes = ["Итоги записи 1", "Итоги записи 2", "Итоги записи 5", "Итоги записи 6"];
    let found: Vec<usize> =
        notes.iter().map(|part| told.find(part).unwrap_or_else(|| panic!("{part}: {told}"))).collect();
    assert!(found.windows(2).all(|pair| pair[0] < pair[1]), "22, 22, 10 and 7 December: {told}");
    assert!(!told.contains("# Project:") && !told.contains("# Documents"), "{told}");
    // Each of the three has a conversation of its own.
    assert_eq!(turns(screen.app()).len(), 1);

    // A folder without anything: its model knows only what it is told, and is told nothing but the question.
    screen.act(Action::Choose(Some(empty.clone())));
    opened(&mut screen);
    assert!(screen.has("Чат: Пустая"));
    assert_eq!(knows(&mut screen), "знает только то, что вы расскажете");
    assert_eq!(ask(&mut screen, "С чего начать? stand-in, say it back"), "С чего начать? stand-in, say it back");
    assert_eq!(on_disk(&mut screen, &Some(empty)).turns.len(), 1);
    assert_eq!(on_disk(&mut screen, &Some(id(903))).turns.len(), 1);
    assert_eq!(on_disk(&mut screen, &None).turns.len(), 1);
}

// The places of the recordings

/// A call of an hour with 600 lines, six seconds apart, in the folder "Учёба". One of them has a word that no
/// other line of the library has.
fn long_call(screen: &mut Screen) -> Entry {
    let text = |number: usize| match number {
        437 => "Строка 437: здесь выросла ежевика, целый куст.".to_owned(),
        _ => format!("Строка {number}: говорим о планах на неделю."),
    };
    let line = |number: usize| Segment {
        id: format!("line {number}"),
        start_time: number as f64 * 6.0,
        end_time: number as f64 * 6.0 + 5.0,
        text: text(number),
        speaker: Some(if number.is_multiple_of(2) { Speaker::Others } else { Speaker::Me }),
    };
    let call = call(251, "Долгий созвон.m4a", "2026-12-20T12:00:00.000Z", 3600.0, 50.0);
    let call = in_folder(Entry { segments: (0..600).map(line).collect(), ..call }, &id(903));
    // An empty file where the sound would be, so that the player with its timeline is there. Nothing is played.
    let media = screen.app().library.media_dir().join(format!("{}.m4a", call.id));
    std::fs::write(media, "").unwrap();
    add(screen, [call.clone()]);
    call
}

/// How far the player is into the recording, from 0 to 1.
fn position(screen: &Screen) -> Option<f64> {
    screen.harness.get_by_label("Место в записи").accesskit_node().numeric_value()
}

/// The buttons under the answers that lead to recordings, from the top.
fn sources(screen: &Screen) -> Vec<String> {
    let buttons = screen.harness.query_all_by_role(Role::Button);
    let mut found: Vec<(f32, f32, String)> = buttons
        .map(|button| (button.rect().top(), button.rect().left(), button.accesskit_node().label().unwrap_or_default()))
        .filter(|(.., label)| label.contains(" · ") && (label.ends_with("2026") || label.ends_with("2023")))
        .collect();
    found.sort_by(|one, other| one.0.total_cmp(&other.0).then(one.1.total_cmp(&other.1)));
    found.into_iter().map(|(.., label)| label).collect()
}

#[test]
fn a_question_takes_the_places_of_the_recordings_that_fit_it_to_the_model() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    long_call(&mut screen);
    open_chat(&mut screen);
    let told = ask(&mut screen, "Где выросла ежевика? stand-in, say it back");
    assert!(told.starts_with("(Places from the recordings that may have to do with this."), "{told}");
    // The recording by its name and its day, and the lines around the one that was asked about, with their moments.
    assert!(told.contains("## Recording: Долгий созвон, 2026-12-20\n"), "{told}");
    assert!(told.contains("[43:42] Me: Строка 437: здесь выросла ежевика, целый куст."), "{told}");
    assert!(told.contains("[43:36] Others: Строка 436") || told.contains("[43:48] Others: Строка 438"), "{told}");
    assert!(told.len() < 14_000, "{} bytes of an hour of talk", told.len());
    assert!(!told.contains("Строка 100:") && !told.contains("Строка 599:"), "only what fits the question: {told}");
    assert!(told.ends_with("Где выросла ежевика? stand-in, say it back"), "{told}");

    // And a question that fits nothing takes nothing along.
    let nothing = "Кто выиграл чемпионат? stand-in, say it back";
    assert_eq!(ask(&mut screen, nothing), nothing);

    // A question that fits several recordings takes places of each, under the name of each. The made-up library
    // says the same in most of its recordings, so the folder with the lecture and the long call is asked about.
    screen.choose("Учёба");
    opened(&mut screen);
    let told = ask(&mut screen, "Что с контрастом серых подписей и где ежевика? stand-in, say it back");
    assert!(told.contains("## Recording: Лекция. Сетки и ритм, 2026-12-10\n"), "{told}");
    assert!(told.contains("Отлично. И ещё вопрос по доступности: контраст у серых подписей"), "{told}");
    assert!(told.contains("## Recording: Долгий созвон, 2026-12-20\n") && told.contains("ежевика"), "{told}");
    assert_eq!(told.matches("## Recording:").count(), 2, "each recording is named once: {told}");

    // Only the recordings of the chosen folder are searched.
    screen.choose("Работа");
    opened(&mut screen);
    let told = ask(&mut screen, "Что с контрастом серых подписей и где ежевика? stand-in, say it back");
    assert!(told.contains("## Recording: Созвон по редизайну") && !told.contains("ежевика, целый куст"), "{told}");
    assert!(!told.contains("## Recording: Лекция"), "{told}");
}

#[test]
fn under_an_answer_stand_the_recordings_that_were_searched_and_each_opens_at_its_place_without_playing() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let call = long_call(&mut screen);
    screen.choose("Учёба");
    open_chat(&mut screen);
    ask(&mut screen, "Кто выиграл чемпионат?");
    assert!(sources(&screen).is_empty() && !screen.shows("Из записей:"), "nothing was found, nothing is named");
    ask(&mut screen, "Что с контрастом серых подписей и где ежевика?");
    // The recordings by name and day, the one whose place fits best first.
    assert!(screen.shows("Из записей:"));
    assert_eq!(sources(&screen), ["Лекция. Сетки и ритм · 10.12.2026", "Долгий созвон · 20.12.2026"]);
    let kept = on_disk(&mut screen, &Some(id(903)));
    let places: Vec<(&str, f64)> =
        kept.turns[1].sources.iter().map(|source| (source.entry.as_str(), source.at)).collect();
    let lecture = screen.app().entry(&id(5)).unwrap().clone();
    let asked_about = lecture.segments.iter().find(|line| line.text.contains("контраст")).unwrap().start_time;
    assert_eq!(places, [(id(5).as_str(), asked_about), (call.id.as_str(), 2622.0)]);

    // A click opens the recording at the line that fits the question, far below the beginning, lit, and silent.
    screen.app().tab = Tab::Summary;
    screen.click("Долгий созвон · 20.12.2026");
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(call.id.clone()), Tab::Text));
    let line = screen.harness.get_by_label_contains("ежевика").rect();
    let (top, bottom) = (place(&screen, "Текст").bottom(), place(&screen, "Место в записи").top());
    assert!(top <= line.top() && line.bottom() <= bottom, "the line can be seen as a whole: {line:?}");
    assert!(!screen.shows("Строка 0:"), "and the beginning of the call cannot");
    assert!(screen.picture().dots(line.expand2(vec2(40.0, 4.0)), is(0x333333)) > 500, "the line is lit");
    let stands = position(&screen).unwrap();
    assert!((stands - 2622.0 / 3600.0).abs() < 1e-6, "{stands}");
    assert!(screen.has("Слушать") && !screen.has("Пауза"), "nothing has begun to play");

    // The chat is where it was left, and the other recording opens at its own place.
    screen.click("Чат");
    opened(&mut screen);
    assert_eq!(turns(screen.app()).len(), 2);
    screen.click("Лекция. Сетки и ритм · 10.12.2026");
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(5)), Tab::Text));
    let line = screen.harness.get_by_label_contains("контраст у серых подписей").rect();
    assert!(screen.picture().dots(line.expand2(vec2(40.0, 4.0)), is(0x333333)) > 500, "the line is lit");

    // A recording that was renamed since is called by its new name, and one that is gone can be opened no more.
    let library = screen.app().library.clone();
    library.rename(&id(5), "Сетки").unwrap();
    library.delete(&call.id).unwrap();
    screen.act(Action::OpenLibrary);
    screen.click("Чат");
    opened(&mut screen);
    assert_eq!(sources(&screen), ["Сетки · 10.12.2026", "Долгий созвон · 20.12.2026"]);
    let gone = screen.harness.get_by_label("Долгий созвон · 20.12.2026");
    assert!(gone.accesskit_node().is_disabled(), "the name stays, as a word about the past");
}

// What is kept

#[test]
fn a_conversation_is_there_after_a_restart_and_its_model_is_told_what_was_said() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    screen.choose("Работа");
    open_chat(&mut screen);
    ask(&mut screen, "Что решили по карточке товара?");
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 2");
    // Before the window is closed the conversation is on the disk, in the library, next to its recordings.
    let file = home.path().join("library/.echo/chats").join(format!("{}.json", id(901)));
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["turns"][0]["question"], "Что решили по карточке товара?");
    assert_eq!(written["turns"][0]["answer"], ANSWER);
    assert_eq!(written["turns"][0]["model"], "Claude Opus");
    assert_eq!(written["turns"][0]["askedAt"], "2026-12-22T12:00:00.000Z");
    assert_eq!(written["turns"].as_array().unwrap().len(), 2);
    let others: Vec<_> =
        std::fs::read_dir(file.parent().unwrap()).unwrap().flatten().map(|file| file.file_name()).collect();
    assert_eq!(others.len(), 1, "nothing else is left lying around: {others:?}");
    drop(screen);

    // The next start of Echo: the same folder shows the conversation, and another folder has none.
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    open_chat(&mut screen);
    assert!(turns(screen.app()).is_empty() && screen.has("Что решили в прошлый раз?"), "all recordings: nothing yet");
    screen.choose("Работа");
    opened(&mut screen);
    let before = turns(screen.app());
    assert_eq!(before.len(), 2);
    assert_eq!(before[0], ("Что решили по карточке товара?".to_owned(), ANSWER.to_owned()));
    assert!(screen.shows("Что решили по карточке товара?") && screen.shows("Всё решили.") && screen.shows("turn 2"));
    assert_eq!(written_by(&screen), ["Claude Opus", "Claude Opus"]);
    // The program of the model is a new one. It is told what was asked and answered before it was started.
    let told = ask(&mut screen, "А сроки? stand-in, say it back");
    assert!(
        told.starts_with("# What was said in this conversation before\n\nI asked: Что решили по карточке"),
        "{told}"
    );
    assert!(told.contains("You answered: ## Кратко\nВсё решили.") && told.contains("You answered: turn 2"), "{told}");
    assert!(told.ends_with("А сроки? stand-in, say it back"), "{told}");
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 2", "and from there on it remembers by itself");
    assert_eq!(on_disk(&mut screen, &Some(id(901))).turns.len(), 4);
}

#[test]
fn an_answer_that_is_being_written_when_echo_ends_is_kept_as_far_as_it_has_come() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    open_chat(&mut screen);
    ask(&mut screen, "Что решили по карточке товара?");
    // The stand-in begins this answer and never ends it, and one that has not said a word waits in another folder.
    screen.act(Action::AskChat("Tell me a long story".into()));
    screen.wait("the first words", |app| {
        thread(app).unwrap().asking.as_ref().is_some_and(|asking| asking.text == "Once")
    });
    screen.choose("Работа");
    screen.wait("the conversation about the folder", |app| thread(app).is_some());
    screen.act(Action::AskChat("stand-in, keep silent".into()));
    screen.wait("the question at the model", |app| thread(app).unwrap().is_answering());
    // The window is closed, or the computer is shut down.
    eframe::App::on_exit(screen.app());
    drop(screen);

    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    open_chat(&mut screen);
    let kept = [("Что решили по карточке товара?", ANSWER), ("Tell me a long story", "Once")]
        .map(|(question, answer)| (question.to_owned(), answer.to_owned()));
    assert_eq!(turns(screen.app()), kept, "what was written is there, like an answer that was stopped");
    assert_eq!(written_by(&screen), ["Claude Opus", "Claude Opus"]);
    // A question without a word of an answer is not kept, and leaves no file behind.
    screen.choose("Работа");
    opened(&mut screen);
    assert!(turns(screen.app()).is_empty() && screen.has("Что решили в прошлый раз?"));
    let files: Vec<_> = std::fs::read_dir(home.path().join("library/.echo/chats")).unwrap().flatten().collect();
    assert_eq!(files.len(), 1, "{files:?}");
}

#[test]
fn a_question_that_comes_before_the_conversation_was_read_does_not_take_the_place_of_what_was_kept() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let library = screen.app().library.clone();
    let old = Turn {
        question: "Что решили?".into(), answer: "Берём первый вариант.".into(), ..Turn::default()
    };
    library.save_conversation(None, &Conversation { turns: vec![old], ..Conversation::default() }).unwrap();
    // Nobody has looked at the chat since Echo was started, so the file was not read yet.
    assert!(thread(screen.app()).is_none());
    screen.app().chat.now = || "2026-12-22T12:00:00.000Z".to_owned();
    let told = ask(&mut screen, "А сроки? stand-in, say it back");
    let questions: Vec<String> = on_disk(&mut screen, &None).turns.into_iter().map(|turn| turn.question).collect();
    assert_eq!(questions, ["Что решили?", "А сроки? stand-in, say it back"], "the old one first, and nothing lost");
    // And the model was told what the file held.
    assert!(told.contains("I asked: Что решили?\nYou answered: Берём первый вариант."), "{told}");
}

/// Who wrote the answers on the screen, from the top.
fn written_by(screen: &Screen) -> Vec<String> {
    written(screen).into_iter().map(|said| said.split(" · ").next().unwrap_or_default().to_owned()).collect()
}

#[test]
fn a_new_conversation_takes_the_place_of_the_old_one_after_a_question_about_what_is_lost() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    ask(&mut screen, "Что решили по карточке товара?");
    assert_eq!(on_disk(&mut screen, &None).turns.len(), 1);

    // The old one has something to lose, so Echo asks first, and "no" keeps everything.
    screen.click("Новый разговор");
    assert!(screen.shows("Начать новый разговор?") && screen.shows("Вопросы и ответы этого разговора будут удалены."));
    screen.click("Отмена");
    assert_eq!((turns(screen.app()).len(), on_disk(&mut screen, &None).turns.len()), (1, 1));
    screen.click("Новый разговор");
    screen.press(Key::Escape);
    assert_eq!(turns(screen.app()).len(), 1, "Escape is a no as well");

    screen.click("Новый разговор");
    screen.click("Начать новый");
    answered(&mut screen);
    assert!(turns(screen.app()).is_empty() && screen.has("Что решили в прошлый раз?"), "the screen begins anew");
    assert!(!screen.has("Новый разговор") && !screen.shows("Всё решили."));
    let file = screen.app().library.root().join(".echo/chats/all-recordings.json");
    assert!(!file.exists(), "the old conversation is gone from the disk as well");
    // The model of the new conversation has heard nothing of the old one.
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 1");
    let told = ask(&mut screen, "С чего начать? stand-in, say it back");
    assert!(!told.contains("карточке товара"), "{told}");

    // A conversation whose only question has failed has nothing to lose: it is replaced without a question.
    screen.click("Новый разговор");
    screen.click("Начать новый");
    answered(&mut screen);
    screen.act(Action::AskChat("What is my limit?".into()));
    screen.wait("the refusal", |app| problem(app).is_some());
    screen.click("Новый разговор");
    assert!(!screen.shows("Начать новый разговор?") && thread(screen.app()).unwrap().asking.is_none());
    assert!(screen.has("Что решили в прошлый раз?"));
}

#[test]
fn a_folder_that_is_deleted_takes_its_conversation_along_even_in_the_middle_of_an_answer() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let library = screen.app().library.clone();
    let folder = library.create_folder("Пустая", None).unwrap().id;
    screen.act(Action::OpenLibrary);
    screen.act(Action::Choose(Some(folder.clone())));
    open_chat(&mut screen);
    ask(&mut screen, "С чего начать?");
    let file = library.root().join(".echo/chats").join(format!("{folder}.json"));
    assert!(file.exists());
    // The stand-in writes this answer in two pieces, some time apart, and the folder is deleted in between.
    screen.act(Action::AskChat("stand-in, slow story".into()));
    screen.wait("the first piece", |app| {
        thread(app).is_some_and(|thread| thread.asking.as_ref().is_some_and(|asking| asking.text == "One"))
    });
    screen.act(Action::Ask(Dialog::DeleteFolder(folder.clone())));
    screen.click("Удалить");
    screen.wait("the folder to be gone", |app| app.meta.folder(&folder).is_none());
    assert!(!file.exists(), "the conversation is gone with its folder");
    // The chat is about all recordings now, and nothing is left that could write the file again.
    answered(&mut screen);
    assert_eq!(screen.app().sidebar.folder, None);
    opened(&mut screen);
    assert!(screen.has("Чат: Все записи") && turns(screen.app()).is_empty());
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 1");
    assert!(!file.exists(), "and the answer that was on its way has not brought it back");
}

// The buttons of an answer

#[test]
fn an_answer_can_be_stopped_while_it_is_written_and_copied_afterwards() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    // The stand-in begins this answer and never ends it.
    screen.act(Action::AskChat("Tell me a long story".into()));
    screen.wait("the first words", |app| {
        thread(app).unwrap().asking.as_ref().is_some_and(|asking| asking.text == "Once")
    });
    assert!(screen.shows("Tell me a long story") && screen.shows("Once") && screen.has("Остановить ответ"));
    assert!(!screen.has("Скопировать"), "an answer that is not finished is not copied");
    // While it is written the next question waits in its field.
    type_question(&mut screen, "А короче?");
    assert_eq!(typed(&screen), "А короче?");
    assert_eq!(thread(screen.app()).unwrap().asking.as_ref().unwrap().question, "Tell me a long story");

    screen.click("Остановить ответ");
    answered(&mut screen);
    // What was written so far is an answer that is kept, with who wrote it.
    assert_eq!(turns(screen.app()), [("Tell me a long story".to_owned(), "Once".to_owned())]);
    assert_eq!(on_disk(&mut screen, &None).turns[0].answer, "Once");
    assert!(!screen.has("Остановить ответ") && written_by(&screen) == ["Claude Opus"]);
    let copied = screen.copied_after(|screen| screen.harness.get_by_label("Скопировать").click());
    assert_eq!(copied.as_deref(), Some("Once"));

    // The question that waited is sent now, and its answer is copied as it was written, signs and all.
    field(&screen).focus();
    screen.settle();
    screen.press(Key::Enter);
    answered(&mut screen);
    assert_eq!(turns(screen.app()).len(), 2);
    let copied = screen.copied_after(|screen| screen.harness.get_all_by_label("Скопировать").last().unwrap().click());
    assert_eq!(copied.as_deref(), Some(ANSWER));

    // An answer that is stopped before its first word leaves nothing behind.
    screen.act(Action::AskChat("stand-in, keep silent".into()));
    screen.wait("the question at the model", |app| thread(app).unwrap().is_answering());
    screen.settle();
    screen.click("Остановить ответ");
    answered(&mut screen);
    assert_eq!(turns(screen.app()).len(), 2);
    assert!(thread(screen.app()).unwrap().asking.is_none() && !screen.shows("keep silent"));
}

#[test]
fn a_question_that_fails_says_why_and_is_asked_again_with_one_click() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    // The program of the subscription ends in the middle of the first answer.
    screen.act(Action::AskChat("Please crash now".into()));
    screen.wait("the end of the program", |app| problem(app).is_some());
    assert_eq!(problem(screen.app()), Some(Problem::Ended));
    assert!(screen.shows("Please crash now") && screen.has("Повторить") && !screen.has("Остановить ответ"));
    assert!(turns(screen.app()).is_empty() && on_disk(&mut screen, &None).turns.is_empty(), "a failure is not kept");
    // The next question is answered by a new program, and the question that failed is gone from the screen.
    assert_eq!(ask(&mut screen, "А теперь?"), ANSWER);
    assert!(!screen.shows("Please crash now") && !screen.has("Повторить"));
    // An answer without a word is no answer either.
    screen.act(Action::AskChat("stand-in, say nothing".into()));
    screen.wait("the empty answer", |app| problem(app).is_some());
    assert_eq!(problem(screen.app()), Some(Problem::Empty));
    assert!(screen.shows("Модель ничего не ответила") && screen.has("Повторить"));

    // The stand-in refuses this one the way a used-up subscription does, unless Sonnet is asked.
    screen.act(Action::AskChat("stand-in, used up unless sonnet".into()));
    screen.wait("the refusal", |app| problem(app).is_some_and(|problem| problem != Problem::Empty));
    assert_eq!(problem(screen.app()), Some(Problem::Said("You have hit your limit".into())));
    assert!(screen.shows("You have hit your limit"), "in the words of the service");
    assert!(!screen.shows("say nothing"), "one question that failed at a time");
    assert_eq!(turns(screen.app()).len(), 1, "a refusal is not kept");
    // The same again changes nothing.
    screen.click("Повторить");
    answered_or_failed(&mut screen);
    assert!(problem(screen.app()).is_some() && turns(screen.app()).len() == 1);
    // Another model is chosen for the answers, and the button asks the same question once more.
    screen.click("Модель для ответов: Claude Opus");
    screen.click("Sonnet");
    screen.click("Повторить");
    answered(&mut screen);
    assert_eq!(last_answer(screen.app()), "Sonnet has room");
    assert_eq!(turns(screen.app()).len(), 2);
    assert!(!screen.has("Повторить") && !screen.shows("You have hit your limit"));
    assert_eq!(written_by(&screen), ["Claude Opus", "Claude Sonnet"]);
    assert_eq!(on_disk(&mut screen, &None).turns.len(), 2);
}

/// Waits until the question that was asked last has its answer, or is known to have none.
fn answered_or_failed(screen: &mut Screen) {
    screen.settle();
    screen.wait("the answer or the failure", |app| {
        let asking = thread(app).and_then(|thread| thread.asking.as_ref());
        asking.is_none_or(|asking| asking.problem.is_some()) && !app.chat.is_busy()
    });
}

// Without an answer

#[test]
fn every_state_in_which_nobody_can_answer_says_so_and_what_to_do() {
    let mut screen = Screen::new(true);
    // No model is connected: the screen says who answers here, and leads to the settings.
    screen.click("Чат");
    opened(&mut screen);
    assert!(screen.shows("На вопросы отвечает нейросеть. Сейчас она не подключена."));
    assert!(screen.harness.query_all_by_role(Role::MultilineTextInput).next().is_none(), "nothing can be asked");
    assert!(!screen.has("Что решили в прошлый раз?") && !screen.shows("знает"));
    screen.click("Подключить");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
    screen.act(Action::OpenSettings(None));

    // A model is connected and cannot be reached: the reason stands above the field, in the words of the settings.
    connected(&mut screen);
    screen.app().ai.state = State::Broken(Problem::SignedOut);
    opened(&mut screen);
    assert!(screen.shows("Нужно войти в Claude Code"));
    assert!(screen.harness.query_all_by_role(Role::MultilineTextInput).next().is_some(), "a question may be tried");
    let (warning, question) = (screen.harness.get_by_label_contains("Нужно войти").rect(), field(&screen).rect());
    assert!(warning.bottom() <= question.top(), "{warning:?} {question:?}");
    screen.click_last("Настройки");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
    screen.act(Action::OpenSettings(None));
    connected(&mut screen);
    opened(&mut screen);
    assert!(!screen.shows("Нужно войти"));

    // The library is still being read, or cannot be read at all.
    screen.app().access = Access::Opening(None);
    screen.settle();
    assert!(screen.has("Открываю библиотеку…") && !screen.has("Чат: Все записи"));
    screen.app().access = Access::Closed("нет доступа к папке".into());
    screen.settle();
    assert!(screen.has("Echo не может открыть библиотеку") && screen.has("нет доступа к папке"));
    screen.app().access = Access::Open;
    opened(&mut screen);
    assert!(screen.has("Чат: Все записи") && screen.has("Что решили в прошлый раз?"));

    // The model is taken away after something was answered: the conversation can still be read, nothing can be
    // asked, and the way to a model stands where the field was.
    ask(&mut screen, "Что решили по карточке товара?");
    screen.app().settings.ai.service = None;
    screen.settle();
    assert!(screen.shows("Что решили по карточке товара?") && screen.shows("Всё решили.") && screen.has("Скопировать"));
    assert!(screen.shows("На вопросы отвечает нейросеть. Сейчас она не подключена."));
    assert!(screen.harness.query_all_by_role(Role::MultilineTextInput).next().is_none(), "nothing can be asked");
    assert!(!screen.has("Модель для ответов: Claude Opus") && !screen.shows("знает"));
    let (answer, words) = (place(&screen, "Скопировать"), screen.harness.get_by_label_contains("не подключена").rect());
    assert!(answer.bottom() <= words.top(), "the words stand under the conversation: {answer:?} {words:?}");
    screen.click("Подключить");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
}

// Beside other things

#[test]
fn an_answer_goes_on_while_another_mode_is_looked_at() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    // Two pieces, some time apart.
    screen.act(Action::AskChat("stand-in, slow story".into()));
    screen.click("Записи");
    assert_eq!(screen.app().view(), View::Records);
    screen.click("Голосовая заметка.m4a");
    answered(&mut screen);
    assert_eq!(screen.app().view(), View::Entry(id(3)), "nobody was pulled back to the chat");
    // The answer is whole and on the disk, and the chat shows it when somebody comes back.
    assert_eq!(on_disk(&mut screen, &None).turns[0].answer, "OneTwo");
    screen.click("Чат");
    opened(&mut screen);
    assert!(screen.shows("OneTwo") && screen.shows("stand-in, slow story"));

    // Nor does it wait for the folder that it is about to stay chosen.
    screen.act(Action::AskChat("stand-in, slow story".into()));
    screen.choose("Работа");
    answered(&mut screen);
    assert!(turns(screen.app()).is_empty(), "the conversation about the project is another one");
    assert_eq!(on_disk(&mut screen, &None).turns.len(), 2);
    screen.act(Action::Choose(None));
    opened(&mut screen);
    assert_eq!(turns(screen.app()).len(), 2);
}

/// During a call the browser covers Echo, and then nothing is drawn at all: only the work between two pictures
/// goes on. An answer that was asked for before is written and kept all the same.
#[test]
fn an_answer_goes_on_while_the_window_is_covered() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    // Two pieces, some time apart.
    screen.act(Action::AskChat("stand-in, slow story".into()));
    let ctx = screen.harness.ctx.clone();
    let library = screen.app().library.clone();
    let start = Instant::now();
    while library.conversation(None).turns.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20), "nobody has kept the answer");
        screen.app().work(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(library.conversation(None).turns[0].answer, "OneTwo");
    // The window is seen again, and shows what was written meanwhile.
    screen.settle();
    assert!(screen.shows("OneTwo") && screen.has("Скопировать"));
}

/// A call with text and hints on the screen, without a recorder, connected to the stand-in for Claude Code.
fn a_call(screen: &mut Screen) {
    let text = call_text(screen);
    screen.app().mode = Mode::Live;
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(text, Vec::new(), None));
    screen.settle();
    tell_the_model(screen);
}

fn hints(app: &mut EchoApp) -> Vec<(talk::State, String)> {
    let talk = app.talk.as_mut().unwrap();
    talk.update(Duration::from_secs(760), true, true);
    talk.hints.iter().map(|hint| (hint.state.clone(), hint.answer.clone())).collect()
}

#[test]
fn a_chat_and_a_call_that_is_being_recorded_do_not_disturb_each_other() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    a_call(&mut screen);
    // The call is asked for a hint that is never finished, and the chat is asked meanwhile.
    screen.act(Action::Help(Kind::Aside("Tell me a long story".into())));
    screen.wait("the first words of the hint", |app| hints(app).last().is_some_and(|(_, answer)| answer == "Once"));
    open_chat(&mut screen);
    assert_eq!(ask(&mut screen, "stand-in, which turn"), "turn 1", "the chat has a program of its own");
    assert_eq!(ask(&mut screen, "Что решили по карточке товара?"), ANSWER);
    // The hint is still being written, and the call still has its model.
    assert_eq!(hints(screen.app()).last().unwrap(), &(talk::State::Writing, "Once".to_owned()));
    assert!(screen.app().talk.as_ref().unwrap().is_connected() && screen.app().live.is_some());
    // An answer of the chat that is stopped stops no hint, and a hint that is stopped stops no answer.
    screen.act(Action::AskChat("Tell me a long story".into()));
    screen.wait("the first words", |app| {
        thread(app).unwrap().asking.as_ref().is_some_and(|asking| asking.text == "Once")
    });
    screen.act(Action::StopHint);
    assert!(thread(screen.app()).unwrap().is_answering(), "the answer goes on");
    screen.act(Action::Help(Kind::Aside("Tell me a long story".into())));
    screen.wait("the next hint", |app| hints(app).last().is_some_and(|(state, _)| *state == talk::State::Writing));
    screen.click("Остановить ответ");
    answered(&mut screen);
    assert_eq!(hints(screen.app()).last().unwrap().0, talk::State::Writing, "the hint goes on");
    assert_eq!(turns(screen.app()).len(), 3);
    // The model for answers is chosen in the chat. The call keeps the model for hints.
    screen.click("Модель для ответов: Claude Opus");
    screen.click("Haiku");
    assert_eq!(ai::model(&screen.app().settings, Purpose::Hints).as_deref(), Some("opus"));
    assert_eq!(
        screen.app().talk.as_ref().unwrap().connection().unwrap().model,
        None,
        "the call was not connected anew"
    );
    assert_eq!(hints(screen.app()).last().unwrap().0, talk::State::Writing);
    // The same button under the head of the hints chooses the model for hints, and the answers keep theirs.
    screen.click("Идёт созвон");
    assert_eq!(screen.app().view(), View::Live);
    screen.click("Модель: Claude Opus");
    screen.click("Sonnet");
    assert!(screen.has("Модель: Claude Sonnet"));
    assert_eq!(ai::model(&screen.app().settings, Purpose::Hints).as_deref(), Some("sonnet"));
    assert_eq!(ai::model(&screen.app().settings, Purpose::Answers).as_deref(), Some("haiku"));
    key(&mut screen, Key::Num5);
    opened(&mut screen);
    assert!(screen.has("Модель для ответов: Claude Haiku"));
}

// The model for answers

/// Which model the stand-in was started with for the last answer.
fn model_of(answer: &str) -> &str {
    answer.split_once("--model\n").map_or("", |(_, rest)| rest.lines().next().unwrap_or_default())
}

fn notes(app: &EchoApp) -> Vec<Note> {
    app.library.entry(&id(1)).unwrap().notes
}

#[test]
fn the_model_for_answers_is_chosen_in_the_chat_and_at_the_questions_of_a_recording_and_kept() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let saved = || Settings::load(&home.path().join("settings.json"));
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    open_chat(&mut screen);
    // Nobody has chosen anything: the model for hints answers, which is the one that the service begins with.
    assert!(screen.has("Модель для ответов: Claude Opus"));
    let arguments = ask(&mut screen, "stand-in, which arguments");
    assert_eq!(model_of(&arguments), "opus", "{arguments}");
    // Another model for hints is another model for answers, as long as the answers have none of their own.
    ai::choose(&mut screen.app().settings, Purpose::Hints, "sonnet".into());
    screen.act(Action::SaveSettings);
    assert!(screen.has("Модель для ответов: Claude Sonnet"));
    assert_eq!(model_of(&ask(&mut screen, "stand-in, which arguments")), "sonnet");

    // Chosen in the chat: the list is above the button, the model in use is marked, and only the answers change.
    screen.click("Модель для ответов: Claude Sonnet");
    let offered = ["Opus", "Sonnet", "Haiku"];
    let marked =
        |screen: &Screen| offered.map(|model| screen.harness.get_by_label(model).accesskit_node().is_selected());
    assert_eq!(marked(&screen), [None, Some(true), None]);
    let (list, button) = (place(&screen, "Haiku"), place(&screen, "Модель для ответов: Claude Sonnet"));
    assert!(list.bottom() <= button.top(), "the button stands at the foot of the screen: {list:?} {button:?}");
    screen.click("Haiku");
    assert!(screen.has("Модель для ответов: Claude Haiku") && !screen.has("Sonnet"), "a choice closes the list");
    let models = saved().ai.models["claude"].clone();
    assert_eq!(
        (models.answers.as_deref(), models.hints.as_deref(), models.summary.as_deref()),
        (Some("haiku"), Some("sonnet"), None)
    );
    assert_eq!(model_of(&ask(&mut screen, "stand-in, which arguments")), "haiku");
    assert_eq!(written_by(&screen), ["Claude Opus", "Claude Sonnet", "Claude Haiku"], "each answer says who wrote it");

    // The questions about a recording are answers too: the same model, named next to their field, chosen there.
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");
    assert!(screen.has("Модель для ответов: Claude Haiku"));
    screen.act(Action::AskAbout(id(1), "stand-in, which arguments".into()));
    screen.wait("the answer", |app| notes(app).len() == 1);
    assert_eq!(model_of(&notes(screen.app())[0].answer), "haiku");
    screen.click("Модель для ответов: Claude Haiku");
    assert_eq!(marked(&screen), [None, None, Some(true)]);
    screen.click("Opus");
    assert_eq!(saved().ai.models["claude"].answers.as_deref(), Some("opus"));
    assert_eq!(saved().ai.models["claude"].hints.as_deref(), Some("sonnet"), "the hints keep theirs");
    screen.act(Action::AskAbout(id(1), "stand-in, which arguments".into()));
    screen.wait("the answer", |app| notes(app).len() == 2);
    assert_eq!(model_of(&notes(screen.app())[1].answer), "opus");
    // Each answer about the recording says who wrote it, on the screen and in its file.
    let by: Vec<Option<String>> = notes(screen.app()).into_iter().map(|note| note.model).collect();
    assert_eq!(by, [Some("Claude Haiku".to_owned()), Some("Claude Opus".to_owned())]);
    assert!(screen.shows("Claude Haiku") && screen.shows("Claude Opus"));
    drop(screen);

    // The next start of Echo finds the choice, in the chat and at the recording.
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    assert_eq!(ai::model(&screen.app().settings, Purpose::Answers).as_deref(), Some("opus"));
    assert_eq!(ai::model(&screen.app().settings, Purpose::Hints).as_deref(), Some("sonnet"));
    open_chat(&mut screen);
    assert!(screen.has("Модель для ответов: Claude Opus"));
    assert_eq!(model_of(&ask(&mut screen, "stand-in, which arguments")), "opus");
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы 2");
    assert!(screen.has("Модель для ответов: Claude Opus"));
    assert!(screen.has("Claude Haiku") && screen.has("Claude Opus"), "who wrote which answer is still there");
}

/// How much of the arrow of a button is painted above and under its middle, in a narrow strip through its tip.
/// An arrow that points up has its tip above the middle. The arrow is only painted, so the picture is asked.
fn tip(screen: &mut Screen, button: &str) -> (usize, usize) {
    let button = place(screen, button);
    // The arrow is the last thing in the button, 12 points wide, with 10 points of air after it.
    let middle = egui::pos2(button.right() - 16.0, button.center().y);
    // In the dark theme the ground of the button is dark, and the arrow is light.
    let is_painted = |[red, ..]: [u8; 3]| red > 0x60;
    let picture = screen.picture();
    let above = Rect::from_min_max(middle - vec2(1.0, 6.0), middle + vec2(1.0, 0.0));
    let under = Rect::from_min_max(middle - vec2(1.0, 0.0), middle + vec2(1.0, 6.0));
    (picture.dots(above, is_painted), picture.dots(under, is_painted))
}

#[test]
fn the_arrow_of_the_model_points_to_where_its_list_opens() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // At the foot of the chat the list opens above the button, and the arrow says so.
    open_chat(&mut screen);
    let (above, under) = tip(&mut screen, "Модель для ответов: Claude Opus");
    assert!(above > 0 && above > 3 * under, "the chat: {above} above, {under} under");
    screen.click("Модель для ответов: Claude Opus");
    let (list, button) = (place(&screen, "Haiku"), place(&screen, "Модель для ответов: Claude Opus"));
    assert!(list.bottom() <= button.top(), "{list:?} {button:?}");
    screen.press(Key::Escape);
    // The same next to the question about a recording, which stands at the foot of its screen as well.
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");
    let (above, under) = tip(&mut screen, "Модель для ответов: Claude Opus");
    assert!(above > 0 && above > 3 * under, "the questions: {above} above, {under} under");
    // Under the head of the hints of a call there is room, and the list opens under the button.
    a_call(&mut screen);
    let (above, under) = tip(&mut screen, "Модель: Claude Opus");
    assert!(under > 0 && under > 3 * above, "the hints: {above} above, {under} under");
    screen.click("Модель: Claude Opus");
    let (list, button) = (place(&screen, "Haiku"), place(&screen, "Модель: Claude Opus"));
    assert!(button.bottom() <= list.top(), "{list:?} {button:?}");
}

#[test]
fn the_settings_have_a_model_for_answers_next_to_those_for_hints_and_summaries() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::OpenSettings(Some(Section::Ai)));
    for row in ["Модель для подсказок", "Модель для итогов", "Модель для ответов"]
    {
        assert!(screen.shows(row), "{row}");
    }
    let rows = ["Модель для подсказок", "Модель для итогов", "Модель для ответов"]
        .map(|row| screen.harness.query_all_by_label_contains(row).next().expect(row).rect().center().y);
    assert!(rows[0] < rows[1] && rows[1] < rows[2], "{rows:?}");
    // Nobody has chosen anything, so each of the three shows the model that the service begins with.
    let shown: Vec<f32> = screen.harness.get_all_by_label("Opus").map(|row| row.rect().center().y).collect();
    assert_eq!(shown.len(), 3, "{shown:?}");
    assert!(shown.iter().zip(rows).all(|(model, row)| (model - row).abs() < 12.0), "{shown:?} {rows:?}");
    // Chosen in its row, it is the model of the next answer, and of nothing else.
    let lowest =
        |one: &egui_kittest::Node<'_>, other: &egui_kittest::Node<'_>| one.rect().top().total_cmp(&other.rect().top());
    screen.harness.get_all_by_label("Opus").max_by(lowest).unwrap().click();
    screen.settle();
    screen.click("Haiku");
    let models = screen.app().settings.ai.models["claude"].clone();
    assert_eq!(
        (models.answers.as_deref(), models.hints.as_deref(), models.summary.as_deref()),
        (Some("haiku"), None, None)
    );
    screen.act(Action::OpenSettings(None));
    open_chat(&mut screen);
    assert!(screen.has("Модель для ответов: Claude Haiku"));
}

#[test]
fn a_connection_with_a_single_model_names_it_next_to_the_field_and_offers_no_list() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let only = echo_ai::chat::Model { id: "opus".into(), name: "Opus".into() };
    screen.app().ai.state = State::Ready(vec![only]);
    open_chat(&mut screen);
    let name = screen.harness.get_by_label("Модель для ответов: Claude Opus");
    assert_eq!(name.accesskit_node().role(), Role::Label, "words, and no button");
    let (name, question) = (name.rect(), field(&screen).rect());
    assert!(name.right() <= question.left() && name.center().y > question.top() && name.center().y < question.bottom());
}

#[test]
fn answers_of_an_older_version_have_no_author_and_are_shown_as_before() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // A conversation and a note as a version wrote them that did not know who answers.
    let library = screen.app().library.clone();
    let old = Turn {
        question: "Что решили?".into(), answer: "Берём первый вариант.".into(), ..Turn::default()
    };
    library.save_conversation(None, &Conversation { turns: vec![old], ..Conversation::default() }).unwrap();
    let note =
        Note {
            question: "Какие задачи на мне?".into(), answer: "Макеты к четвергу.".into(), at: None, model: None
        };
    library.add_note(&id(1), note).unwrap();
    screen.act(Action::OpenLibrary);

    open_chat(&mut screen);
    assert!(screen.shows("Что решили?") && screen.shows("Берём первый вариант."));
    assert!(written(&screen).is_empty() && !screen.shows("Claude Opus ·"), "nobody is named, and no day is made up");
    assert!(screen.has("Скопировать"), "it can still be copied");
    // The next answer says who wrote it, and the old one stays as it is, on the screen and on the disk.
    ask(&mut screen, "А сроки?");
    assert_eq!(written_by(&screen), ["Claude Opus"]);
    let kept = on_disk(&mut screen, &None);
    assert_eq!((kept.turns[0].model.clone(), kept.turns[1].model.clone()), (None, Some("Claude Opus".to_owned())));

    screen.act(Action::Show(View::Entry(id(1))));
    // The tab says how many answers it keeps.
    screen.click("Вопросы 1");
    assert!(screen.shows("Макеты к четвергу.") && !screen.has("Claude Opus"), "nobody is named at the old answer");
    screen.act(Action::AskAbout(id(1), "О чём не договорились?".into()));
    screen.wait("the answer", |app| notes(app).len() == 2);
    assert_eq!(notes(screen.app())[1].model.as_deref(), Some("Claude Opus"));
    assert!(screen.has("Claude Opus"), "quietly, under the question");
}

// A large library

static GATE: AtomicBool = AtomicBool::new(false);

/// Searches like the real thing, once the test lets it.
fn slow(recordings: &[&Entry], question: &str, room: usize) -> Vec<Place> {
    let start = Instant::now();
    while !GATE.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(2));
    }
    echo_core::chat::places(recordings, question, room)
}

/// Two thousand calls of a hundred lines each, one on every evening of the last five and a half years, and each
/// with a summary.
fn two_thousand() -> Vec<Arc<Entry>> {
    use jiff::ToSpan as _;
    let today: jiff::civil::Date = "2026-12-22".parse().unwrap();
    let recording = |number: u32| {
        let day = today.saturating_sub(i64::from(number).days());
        let name = format!("Созвон {number}.m4a");
        let call = call(10_000 + number, &name, &format!("{day}T15:00:00.000Z"), 1800.0, 40.0);
        let line = |index: usize| Segment {
            id: format!("{number} {index}"),
            start_time: index as f64 * 18.0,
            end_time: index as f64 * 18.0 + 10.0,
            text: match (number, index) {
                (1234, 77) => "Строка 77: тут говорили про ежевику и только тут.".to_owned(),
                _ => format!("Строка {index}: говорим о планах на неделю и о том, кто что делает."),
            },
            speaker: Some(if index % 5 < 2 { Speaker::Me } else { Speaker::Others }),
        };
        let call = Entry { segments: (0..100).map(line).collect(), ..call };
        Arc::new(with_notes(call, &format!("## Кратко\nИтоги созвона {number}.")))
    };
    (0..2000).map(recording).collect()
}

#[test]
fn a_library_of_two_thousand_recordings_does_not_hold_up_the_window_when_a_question_is_asked() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    open_chat(&mut screen);
    screen.app().chat.searcher = slow;
    screen.app().entries = two_thousand();
    let scope = None;
    screen.wait("what the model knows", |app| app.chat.knowledge(&scope).is_some_and(|known| known.searched == 2000));
    assert!(knows(&mut screen).ends_with("ищет в тексте 2000 записей"), "{}", knows(&mut screen));

    // The question is asked, and the search takes as long as the test likes. The window goes on drawing.
    screen.app().act(Action::AskChat("Где говорили про ежевику?".into()));
    let start = Instant::now();
    screen.harness.run_steps(30);
    assert!(start.elapsed() < Duration::from_secs(10), "thirty pictures took {:?}", start.elapsed());
    assert!(thread(screen.app()).unwrap().is_answering() && screen.shows("Где говорили про ежевику?"));
    assert!(turns(screen.app()).is_empty(), "nothing is answered before the recordings were searched");
    // The window can be used meanwhile: another mode opens at once.
    screen.click("Обзор");
    assert_eq!(screen.app().view(), View::Overview);
    screen.click("Чат");

    GATE.store(true, Ordering::SeqCst);
    answered(&mut screen);
    assert_eq!(turns(screen.app()).len(), 1);
    // One recording of two thousand had the word, and it is the one under the answer.
    assert_eq!(sources(&screen), ["Созвон 1234 · 06.08.2023"]);
    let kept = on_disk(&mut screen, &None);
    assert_eq!((kept.turns[0].sources.len(), kept.turns[0].sources[0].at), (1, 77.0 * 18.0));

    // Without anything in its way the search of two thousand recordings is a matter of a moment.
    screen.app().chat.searcher = echo_core::chat::places;
    let start = Instant::now();
    let told = ask(&mut screen, "Что говорили про ежевику и планы? stand-in, say it back");
    assert!(start.elapsed() < Duration::from_secs(15), "the answer took {:?}", start.elapsed());
    assert!(told.contains("## Recording: Созвон 1234, 2023-08-06") && told.contains("про ежевику"), "{told}");
    // However much there is to find, what goes to the model stays small, and comes from few recordings.
    assert!(told.matches("## Recording:").count() <= 5 && told.len() < 250_000, "{} bytes", told.len());
    assert!(sources(&screen).len() <= 6);
}

// The smallest window, and the four languages

/// Fails if two of these lie on each other, or if one of them leaves the window.
fn apart(what: &str, parts: &[(String, Rect)], window: egui::Vec2) {
    let window = Rect::from_min_size(egui::Pos2::ZERO, window);
    for (index, (name, rect)) in parts.iter().enumerate() {
        assert!(rect.width() > 0.0 && rect.height() > 0.0, "{what}: {name} has no size: {rect:?}");
        assert!(window.contains_rect(*rect), "{what}: {name} leaves the window: {rect:?}");
        for (other, place) in &parts[index + 1..] {
            // Edges may touch. Half a point is what the rounding of a position can add.
            assert!(
                !rect.shrink(0.5).intersects(place.shrink(0.5)),
                "{what}: {name} {rect:?} lies on {other} {place:?}"
            );
        }
    }
}

fn parts(screen: &Screen, labels: &[&str]) -> Vec<(String, Rect)> {
    labels.iter().map(|label| ((*label).to_owned(), place(screen, label))).collect()
}

#[test]
fn in_the_smallest_window_nothing_of_the_chat_lies_on_anything_else_in_any_language() {
    for navigation in BOTH {
        for (language, code, _) in Language::ALL {
            let what = format!("{navigation:?} {code}");
            // The dark theme with the navigation on the left, and the light one with it at the top.
            let dark = navigation == Navigation::Left;
            let mut screen = Screen::with_navigation(dark, common::installed(), navigation);
            screen.app().language = language;
            screen.app().chat.now = || "2026-12-22T12:00:00.000Z".to_owned();
            let t = language.strings();
            connected(&mut screen);
            common::projects(&mut screen, &[901]);
            sum_up(&mut screen, &[1, 6]);
            // A call goes on meanwhile, so the strip takes its part of the window as well.
            screen.app().live = Some(talking(3_600 + 754));
            screen.harness.set_size(MIN_SIZE);
            screen.act(Action::Choose(Some(id(901))));
            // The time of the call makes its tab wider, and the tabs after it move along.
            screen.settle();
            screen.click(&t.mode_chat);
            opened(&mut screen);

            let modes = [t.mode_records.as_str(), &t.mode_live, &t.mode_media, &t.mode_overview, &t.mode_chat];
            let theme = if dark { &t.light_mode } else { &t.dark_mode };
            let tools = [t.hide_sidebar.as_str(), &t.open_library, theme, &t.settings, &t.choose_project];
            // The strip names the folder that the call goes into, which is the one that was chosen.
            let running = format!("{} · Работа", t.call_running);
            let strip = [running.as_str(), &t.on_top, &t.stop];
            let about = fill(&t.named_value, &[("name", &t.mode_chat), ("value", "Работа")]);
            let model = fill(&t.answers_model, &[("name", "Claude Opus")]);
            let knows = knows_in(&mut screen, language);
            // Nothing was asked yet: the head, what the model knows, the first questions, and the foot.
            let first = [t.chat_suggest_decided.as_str(), &t.chat_suggest_tasks, &t.chat_suggest_prepare];
            let foot = [model.as_str(), &t.send];
            let mut all = parts(
                &screen,
                &[&modes[..], &tools[..], &strip[..], &[about.as_str(), &knows][..], &first[..], &foot[..]].concat(),
            );
            all.push(("the field".to_owned(), field(&screen).rect()));
            apart(&format!("{what}, nothing asked"), &all, MIN_SIZE);
            if navigation == Navigation::Top {
                // In the bar the fifth tab leaves the project chooser its air, and room to be read.
                let (tab, chooser) = (place(&screen, &t.mode_chat), place(&screen, &t.choose_project));
                assert!(tab.right() + 16.0 <= chooser.left() + 0.5, "{what}: {tab:?} {chooser:?}");
                assert!(chooser.width() >= 120.0, "{what}: the chooser can be read: {chooser:?}");
            }

            // A conversation: the question, the recordings under its answer, who wrote it, and the way to a new one.
            let question = "Что с контрастом серых подписей?";
            ask(&mut screen, question);
            let by = written(&screen).pop().expect("who wrote the answer");
            let from = sources(&screen);
            // Two recordings of the project say the same, so both stand under the answer, side by side.
            assert_eq!(from.len(), 2, "{what}: {from:?}");
            let turn = [question, &t.chat_from, &from[0], &from[1], &by, &t.copy_hint];
            let head = [about.as_str(), &knows, &t.chat_new];
            let mut all =
                parts(&screen, &[&modes[..], &tools[..], &strip[..], &head[..], &turn[..], &foot[..]].concat());
            all.push(("the field".to_owned(), field(&screen).rect()));
            apart(&format!("{what}, a conversation"), &all, MIN_SIZE);
            // The head is one row, with the way to a new conversation at its end, and the foot is another.
            let (about, new) = (place(&screen, &about), place(&screen, &t.chat_new));
            assert!(about.right() < new.left() && (about.center().y - new.center().y).abs() < 6.0, "{what}");
            let (model, field, send) = (place(&screen, &model), field(&screen).rect(), place(&screen, &t.send));
            assert!(
                model.right() <= field.left() && field.right() <= send.left(),
                "{what}: {model:?} {field:?} {send:?}"
            );
            assert!(
                place(&screen, &t.copy_hint).bottom() <= field.top(),
                "{what}: the conversation ends above the foot"
            );
        }
    }
}

/// What the head says about the model of the chat, in any language.
fn knows_in(screen: &mut Screen, language: Language) -> String {
    let scope = screen.app().sidebar.folder.clone();
    screen.wait("what the model knows", |app| app.chat.knowledge(&scope).is_some());
    let t = language.strings();
    let begins = fill(&t.knows, &[("what", "")]);
    let said = |node: egui_kittest::Node<'_>| node.accesskit_node().label().unwrap_or_default();
    let found = screen.harness.query_all_by_role(Role::Link).map(said).find(|said| said.starts_with(begins.trim()));
    found.expect("the words about what the model knows")
}
