//! A finished recording on the screen: with text, without it, and without its sound.

mod common;

use common::{ANSWER, Screen, connected, id, is};
use echo::EchoApp;
use echo::app::{Action, MIN_SIZE, View};
use echo::i18n::Language;
use echo::study::Tab;
use echo_ai::chat::Problem;
use echo_core::queue::{Event, Source};
use echo_core::tools::Tools;
use echo_core::{Note, Segment, Speaker};
use egui::{Key, Modifiers, Rect};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

/// A recording whose sound is in the library and whose text was never made, as after a call on a new computer.
fn without_text(screen: &mut Screen) -> String {
    let library = screen.app().library.clone();
    let mut entry = library.entry(&id(3)).unwrap();
    entry.id = echo_core::model::new_id();
    entry.file_name = "Созвон без текста.m4a".into();
    entry.created_at = "2026-12-22T11:00:00.000Z".into();
    (entry.segments, entry.transcription_duration, entry.summary) = (Vec::new(), None, None);
    library.add(&entry).unwrap();
    std::fs::write(library.media_dir().join(format!("{}.m4a", entry.id)), "").unwrap();
    screen.act(Action::OpenLibrary);
    entry.id
}

#[test]
fn a_recording_without_text_offers_to_make_it() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    screen.click("Созвон без текста.m4a");
    assert!(screen.shows("Текста пока нет") && screen.shows("Звук сохранён"));
    assert!(!screen.has("Итоги"), "there is nothing to sum up yet");

    screen.click("Сделать текст");
    assert!(matches!(screen.app().view, View::Session(_)), "the work is shown");
    assert_eq!(screen.app().sessions[0].name, "Созвон без текста.m4a");
    assert!(screen.app().entry(&entry).is_some(), "and the recording stays in the list meanwhile");
}

#[test]
fn without_the_model_the_button_says_what_is_missing() {
    let mut screen = Screen::with_tools(true, Tools { model: None, ..common::installed() });
    without_text(&mut screen);
    screen.click("Созвон без текста.m4a");
    screen.click("Сделать текст");
    assert!(screen.shows("Сначала скачайте модель распознавания"));
    assert!(screen.app().sessions.is_empty());
    assert!(screen.has("Скачать модель распознавания (1.6 ГБ)"), "and the way out is on the screen");
}

#[test]
fn a_recording_in_which_nobody_spoke_says_so() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    let library = screen.app().library.clone();
    let mut silent = library.entry(&entry).unwrap();
    silent.transcription_duration = Some(4.2);
    library.add(&silent).unwrap();
    screen.act(Action::OpenLibrary);
    screen.click("Созвон без текста.m4a");
    assert!(screen.shows("В этой записи не нашлось речи"));
    assert!(!screen.shows("Текста пока нет"));
}

#[test]
fn a_recording_whose_sound_is_gone_can_still_be_read() {
    let mut screen = Screen::new(true);
    // Only the first recording of the made-up library has a file with sound.
    screen.click("Интервью с пользователем.m4a");
    assert!(screen.shows("Медиафайл недоступен"));
    assert!(!screen.has("Слушать"), "nothing to play, so no player");
    let words = screen.app().entry(&id(2)).unwrap().segments[0].text.trim().to_owned();
    assert!(screen.shows(&words[..words.floor_char_boundary(20)]), "the text is there");

    screen.click("Созвон по редизайну.m4a");
    assert!(!screen.shows("Медиафайл недоступен") && screen.has("Слушать"));
}

/// Whoever looks at the summary of one recording and opens another one sees that one's own parts.
#[test]
fn every_recording_opens_with_parts_that_it_has() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");
    assert_eq!(screen.app().tab, Tab::Questions);
    screen.act(Action::Show(View::Entry(entry)));
    assert!(screen.shows("Текста пока нет"), "a recording without text has no questions to show");
    // Deleted while it is open, from another place.
    let library = screen.app().library.clone();
    let open = screen.app().view.clone();
    let View::Entry(open) = open else { panic!("an entry is open") };
    library.delete(&open).unwrap();
    screen.act(Action::OpenLibrary);
    assert_eq!(screen.app().view, View::Drop);
}

fn problem(app: &EchoApp) -> Option<Problem> {
    app.studies.get(&id(1))?.asked.as_ref()?.problem.clone()
}

fn notes(app: &EchoApp) -> Vec<(String, String)> {
    let entry = app.library.entry(&id(1)).unwrap();
    entry.notes.into_iter().map(|note| (note.question, note.answer)).collect()
}

/// The stand-in for Claude Code refuses a question with "limit" in it, and ends when it reads "crash".
#[test]
fn a_question_that_fails_says_why_and_the_next_one_is_answered() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");

    // Typed and sent with Enter, the way it is done by hand. The search field comes first, this one last.
    screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    screen.settle();
    screen.type_text("What is my limit?");
    screen.press(egui::Key::Enter);
    screen.wait("the refusal", |app| problem(app).is_some());
    assert_eq!(problem(screen.app()), Some(Problem::Said("You have hit your limit".into())));
    assert!(screen.shows("You have hit your limit"), "in the words of the service");
    assert!(notes(screen.app()).is_empty(), "a refusal is not an answer worth keeping");

    screen.act(Action::AskAbout(id(1), "Какие задачи на мне?".into()));
    screen.wait("the answer", |app| !notes(app).is_empty());
    assert_eq!(notes(screen.app()), [("Какие задачи на мне?".to_owned(), ANSWER.to_owned())]);

    // The program of the subscription ends in the middle of the conversation.
    screen.act(Action::AskAbout(id(1), "Please crash now".into()));
    screen.wait("the end of the program", |app| problem(app).is_some());
    assert_eq!(notes(screen.app()).len(), 1);
    screen.act(Action::AskAbout(id(1), "О чём не договорились?".into()));
    screen.wait("the next answer", |app| notes(app).len() == 2);
    assert_eq!(notes(screen.app())[1].0, "О чём не договорились?");
}

/// Somebody asks a second question before the first one is answered. Only the newest counts.
#[test]
fn a_new_question_takes_the_place_of_one_that_is_still_being_answered() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    // The stand-in begins this answer and never ends it.
    screen.act(Action::AskAbout(id(1), "Tell me a long story".into()));
    screen.wait("the first words", |app| {
        app.studies.get(&id(1)).and_then(|study| study.asked.as_ref()).is_some_and(|answer| answer.text == "Once")
    });
    screen.act(Action::AskAbout(id(1), "Какие задачи на мне?".into()));
    screen.wait("the answer", |app| !notes(app).is_empty());
    assert_eq!(notes(screen.app()), [("Какие задачи на мне?".to_owned(), ANSWER.to_owned())]);
    assert!(problem(screen.app()).is_none());
}

// The search inside a recording

const FIELD: &str = "Найти в записи";
/// The ground under a found word in the dark and in the light theme, and under the one at which the search stands.
const FOUND: [u32; 2] = [0x5c4a00, 0xfff1a6];
const CURRENT: u32 = 0xf5d90a;
const ON_CURRENT: u32 = 0x111111;

/// Any yellow, pale or deep: the marks on the timeline are the only thing of that color down there.
fn is_mark([red, _, blue]: [u8; 3]) -> bool {
    red > 100 && red - red.min(blue) > 80
}

/// The field itself, by the words that stand in it while it is empty.
fn field(screen: &Screen) -> Option<egui_kittest::Node<'_>> {
    screen.harness.query_by(|node| node.data().placeholder() == Some(FIELD))
}

fn has_field(screen: &Screen) -> bool {
    field(screen).is_some()
}

/// What is in the search field.
fn typed(screen: &Screen) -> String {
    field(screen).expect("the search field is there").value().unwrap_or_default()
}

/// Where something with this name is on the screen.
fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

/// Where the line of the text with these words is.
fn line(screen: &Screen, words: &str) -> Rect {
    screen.harness.get_by_label_contains(words).rect()
}

/// How far the player is into the recording, from 0 to 1.
fn position(screen: &Screen) -> Option<f64> {
    screen.harness.get_by_label("Место в записи").accesskit_node().numeric_value()
}

fn shift_enter(screen: &mut Screen) {
    screen.harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
    screen.settle();
}

/// A call of an hour with 600 lines. Three of them have a word that no other line has.
fn long_call(screen: &mut Screen) -> String {
    let library = screen.app().library.clone();
    let mut entry = library.entry(&id(1)).unwrap();
    entry.id = echo_core::model::new_id();
    entry.file_name = "Долгий созвон.m4a".into();
    entry.created_at = "2026-12-22T12:00:00.000Z".into();
    entry.audio_duration = Some(3600.0);
    let text = |number: usize| match number {
        // Pasted from a file name of a Mac: "й" is "и" and a sign after it.
        250 => "Строка 250: Сергеи\u{306} расскажет подробнее.".to_owned(),
        300 => "Строка 300: Ёлку поставим в углу.".to_owned(),
        437 => "Строка 437: здесь выросла ежевика.".to_owned(),
        _ => format!("Строка {number}: говорим о планах на неделю."),
    };
    let line = |number: usize| Segment {
        id: format!("line {number}"),
        start_time: number as f64 * 6.0,
        end_time: number as f64 * 6.0 + 5.0,
        text: text(number),
        speaker: Some(if number.is_multiple_of(2) { Speaker::Others } else { Speaker::Me }),
    };
    entry.segments = (0..600).map(line).collect();
    library.add(&entry).unwrap();
    // An empty file where the sound would be, so that the player with its timeline is there. Nothing is played.
    std::fs::write(library.media_dir().join(format!("{}.m4a", entry.id)), "").unwrap();
    screen.act(Action::OpenLibrary);
    screen.act(Action::Show(View::Entry(entry.id.clone())));
    entry.id
}

/// Whether a line can be seen as a whole, between the tabs and the player.
fn is_in_view(screen: &Screen, words: &str) -> bool {
    let (top, bottom) = (place(screen, "Текст").bottom(), place(screen, "Место в записи").top());
    screen
        .harness
        .query_by_label_contains(words)
        .is_some_and(|line| top <= line.rect().top() && line.rect().bottom() <= bottom)
}

#[test]
fn typing_into_the_search_counts_the_places_and_marks_them_in_the_text_and_on_the_timeline() {
    for (dark, found) in [(true, FOUND[0]), (false, FOUND[1])] {
        let mut screen = Screen::new(dark);
        screen.act(Action::Show(View::Entry(id(1))));
        assert!(has_field(&screen) && typed(&screen).is_empty());
        let track = place(&screen, "Место в записи");
        assert_eq!(screen.picture().dots(track, is_mark), 0, "nothing is looked for, so nothing is marked");

        // The looking glass at the left end of the field is not written over: the words begin after it.
        screen.find("");
        let field = place(&screen, FIELD);
        let glass = Rect::from_min_size(field.min, egui::vec2(26.0, field.height())).shrink(3.0);
        let ground = if dark { 0x2a2a2a } else { 0xffffff };
        let drawn = screen.picture().dots(glass, |color| !is(ground)(color));
        screen.type_text("перв");
        let seen = screen.picture();
        assert!(drawn > 0 && seen.dots(glass, |color| !is(ground)(color)) == drawn);
        assert_eq!(typed(&screen), "перв");
        assert!(screen.has("1 из 4"), "the counter says where the search stands and how many places there are");
        let first = line(&screen, "Я подготовил два варианта");
        let second = line(&screen, "Давай начнём с первого");
        let without = line(&screen, "Главное изменение");
        assert!(seen.dots(first, is(CURRENT)) > 100, "the place at which the search stands is the strongest");
        assert!(seen.dots(first, is(ON_CURRENT)) > 0, "and its letters have the color for that ground");
        assert_eq!(seen.dots(first, is(found)), 0);
        assert!(seen.dots(second, is(found)) > 100, "every other place is marked more quietly");
        assert_eq!(seen.dots(second, is(CURRENT)), 0);
        assert_eq!(seen.dots(without, is(found)) + seen.dots(without, is(CURRENT)), 0, "a line without the word");

        // The first line with the word begins after 118 of 1892 seconds, the second after 236.
        let near = |seconds: f32| {
            let x = egui::lerp(track.x_range(), seconds / 1892.0);
            Rect::from_x_y_ranges(x - 4.0..=x + 4.0, track.y_range())
        };
        let (here, there) = (seen.dots(near(118.3), is_mark), seen.dots(near(236.5), is_mark));
        assert!(there > 0, "every line with the word has a mark on the timeline");
        assert!(here > there, "and the mark of the current one is stronger: {here} and {there} dots");
        assert_eq!(seen.dots(near(1000.0), is_mark), 0, "where nobody says the word there is no mark");
        screen.press(Key::Enter);
        let seen = screen.picture();
        let (before, now) = (seen.dots(near(118.3), is_mark), seen.dots(near(236.5), is_mark));
        assert!(now > before && before > 0, "the stronger mark goes along with the search");
    }
}

#[test]
fn enter_and_the_buttons_go_from_place_to_place_and_around_the_ends() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("перв");
    for counter in ["2 из 4", "3 из 4", "4 из 4", "1 из 4"] {
        screen.press(Key::Enter);
        assert!(screen.has(counter), "Enter goes on, and after the last place comes the first: {counter}");
    }
    for counter in ["4 из 4", "3 из 4"] {
        shift_enter(&mut screen);
        assert!(screen.has(counter), "Shift+Enter goes back, and before the first place comes the last: {counter}");
    }
    let third = line(&screen, "первая сразу");
    assert!(screen.picture().dots(third, is(CURRENT)) > 100, "the strong mark is where the counter says");
    for (button, counter) in [
        ("Следующее совпадение", "4 из 4"),
        ("Следующее совпадение", "1 из 4"),
        ("Предыдущее совпадение", "4 из 4"),
        ("Предыдущее совпадение", "3 из 4"),
    ] {
        screen.click(button);
        assert!(screen.has(counter), "{button}: {counter}");
    }
    // Looking around in the text is not listening: the player stays where it was.
    assert_eq!(position(&screen), Some(0.0));
    assert!(screen.has("Слушать") && !screen.has("Пауза"));
}

/// Enter ends the typing in a field of one line. In this one it only goes to the next place.
#[test]
fn the_cursor_stays_in_the_field_while_enter_goes_through_the_places() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("перв");
    screen.press(Key::Enter);
    screen.type_text("ы");
    assert_eq!(typed(&screen), "первы");
    // Two places are left, and the search goes on from the second line, where it stood.
    assert!(screen.has("2 из 2"));
}

/// The list draws only the lines that can be seen. The search has to read all of them.
#[test]
fn a_place_far_down_a_long_call_is_found_and_brought_into_view() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    assert!(screen.shows("Строка 0:") && !screen.shows("ежевика"), "the line is far below the window");
    screen.find("строка");
    assert!(screen.has("1 из 600"), "every line is read, not only the ones on the screen");
    // The first place is near the lower edge now, but it can be seen as a whole: the list stays where it is.
    screen.find("строка 6");
    assert!(screen.has("1 из 11") && is_in_view(&screen, "Строка 6:"));
    assert!(is_in_view(&screen, "Строка 0:"), "a place that can be seen moves nothing");

    screen.find("ежевика");
    assert!(screen.has("1 из 1"));
    assert!(is_in_view(&screen, "ежевика"), "the list has gone to the line");
    assert!(!screen.shows("Строка 0:"));
    let (found, seen) = (line(&screen, "ежевика"), screen.picture());
    assert!(seen.dots(found, is(CURRENT)) > 100);
    // 437 of 600 lines: the mark is at 73 hundredths of the timeline.
    let track = place(&screen, "Место в записи");
    let x = egui::lerp(track.x_range(), 437.0 * 6.0 / 3600.0);
    assert!(seen.dots(Rect::from_x_y_ranges(x - 4.0..=x + 4.0, track.y_range()), is_mark) > 0);
    assert_eq!(position(&screen), Some(0.0), "the player has not moved");

    // From one end of the call to the other and back.
    screen.find("строка 5");
    assert!(screen.has("12 из 111"), "from where the search stood: line 500 follows line 437");
    assert!(is_in_view(&screen, "Строка 500:"));
    shift_enter(&mut screen);
    assert!(screen.has("11 из 111") && is_in_view(&screen, "Строка 59:"));
}

/// While a recording plays, the list goes along with the line that is heard. A search in between must not lose its
/// place to that. The player here is made up: it says that it plays, and no sound is made.
#[test]
fn a_found_place_stays_on_the_screen_while_the_recording_plays_on() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    let hear = |screen: &mut Screen, line: f64| {
        screen.app().transcript.play_made_up(line * 6.0 + 0.5);
        screen.settle();
    };
    hear(&mut screen, 100.0);
    assert!(is_in_view(&screen, "Строка 100:") && screen.has("Пауза"), "the list follows the sound");

    screen.find("ежевика");
    assert!(is_in_view(&screen, "ежевика"));
    hear(&mut screen, 102.0);
    assert!(is_in_view(&screen, "ежевика") && !screen.shows("Строка 102:"), "the sound goes on, the list stays");

    // Whoever touches the player wants to hear, and the list goes along again.
    screen.click("Вперёд на 10 секунд");
    assert!(is_in_view(&screen, "Строка 103:") && !screen.shows("ежевика"));
    // And so it does when the search is given up.
    screen.find("строка 437");
    assert!(is_in_view(&screen, "ежевика"));
    hear(&mut screen, 110.0);
    assert!(is_in_view(&screen, "ежевика"));
    screen.press(Key::Escape);
    assert!(is_in_view(&screen, "Строка 110:"));
}

#[test]
fn big_letters_yo_and_letters_in_pieces_make_no_difference_to_the_search() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    for (typed, line) in [
        ("ЕЖЕВИКА", "Строка 437"),
        ("елку", "Строка 300"),
        ("ёлку", "Строка 300"),
        ("ЕЛКУ ПОСТАВИМ", "Строка 300"),
        // The text has the letter in two pieces, the question in one, and the other way round.
        ("сергей", "Строка 250"),
        ("сергеи\u{306}", "Строка 250"),
        ("здесь  выросла", "Строка 437"),
    ] {
        screen.find(typed);
        assert!(screen.has("1 из 1"), "{typed:?}");
        assert!(is_in_view(&screen, line), "{typed:?} is in {line}");
    }
    // In the made-up library "ё" is written as it should be. Typed without its dots it is found all the same.
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("начнем");
    assert!(screen.has("1 из 2"));
    screen.find("еще");
    assert!(screen.has("1 из 2"));
}

#[test]
fn a_search_that_finds_nothing_says_so() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("бегемот");
    assert!(screen.has("Нет совпадений"));
    assert!(!screen.has("Следующее совпадение") && !screen.has("Предыдущее совпадение"), "there is nowhere to go");
    let (text, seen) = (place(&screen, "Место в записи").with_min_y(100.0), screen.picture());
    assert_eq!(seen.dots(text, is(FOUND[0])) + seen.dots(text, is(CURRENT)) + seen.dots(text, is_mark), 0);
    screen.press(Key::Enter);
    assert!(screen.has("Нет совпадений") && typed(&screen) == "бегемот", "Enter changes nothing");

    // Spaces are no question, so there is no answer either.
    screen.find("   ");
    assert_eq!(typed(&screen), "   ");
    assert!(!screen.has("Нет совпадений") && !screen.shows(" из "));
    // And one letter is one.
    screen.find("ё");
    assert!(screen.shows("1 из "));
}

#[test]
fn escape_gives_the_search_up() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    let text = place(&screen, "Место в записи").with_min_y(100.0);
    screen.find("перв");
    let seen = screen.picture();
    assert!(seen.dots(text, is(FOUND[0])) > 0 && seen.dots(text, is_mark) > 0);
    screen.press(Key::Escape);
    assert_eq!(typed(&screen), "");
    assert!(!screen.shows(" из "), "the counter is gone");
    let seen = screen.picture();
    assert_eq!(seen.dots(text, is(FOUND[0])) + seen.dots(text, is(CURRENT)) + seen.dots(text, is_mark), 0);

    // Also when the cursor has left the field, as after a click on one of its buttons.
    screen.find("перв");
    screen.click("Следующее совпадение");
    assert!(screen.has("2 из 4"));
    screen.press(Key::Escape);
    assert_eq!(typed(&screen), "");
    assert!(!screen.shows(" из "));
    // Nothing to give up: nothing happens.
    screen.press(Key::Escape);
    assert_eq!(screen.app().view, View::Entry(id(1)));

    // Escape that takes the cursor out of another field, here the search for recordings, is not meant for this one.
    screen.find("перв");
    screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().focus();
    screen.settle();
    screen.press(Key::Escape);
    assert_eq!(typed(&screen), "перв");
    assert!(screen.has("1 из 4"));
    screen.press(Key::Escape);
    assert_eq!(typed(&screen), "", "pressed once more, with the cursor nowhere, it is");

    // Nor is the Escape that closes a menu, or answers a question above the recording with "no".
    screen.find("перв");
    screen.click("Следующее совпадение");
    screen.right_click("Голосовая заметка.m4a");
    assert!(screen.has("Переименовать"));
    screen.press(Key::Escape);
    assert!(!screen.has("Переименовать"), "the menu is closed");
    assert_eq!(typed(&screen), "перв");
    // Not even when the menu has only just been opened, here the one for the speed.
    screen.harness.get_by_label("1x").click();
    screen.harness.key_press(Key::Escape);
    screen.settle();
    assert!(!screen.has("1.5x"), "this menu is closed as well");
    assert_eq!(typed(&screen), "перв");
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Удалить");
    assert!(screen.shows("будут безвозвратно удалены"));
    screen.press(Key::Escape);
    assert!(!screen.shows("будут безвозвратно удалены") && screen.names().len() == 7, "the question is answered");
    assert_eq!(typed(&screen), "перв");
    assert!(screen.has("2 из 4"));
}

#[test]
fn another_recording_begins_with_an_empty_search() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("перв");
    assert!(screen.has("1 из 4"));
    // It says the same words, so a search that stayed would find them here as well.
    screen.click("Интервью с пользователем.m4a");
    assert_eq!(screen.app().view, View::Entry(id(2)));
    assert!(screen.shows("Давай начнём с первого"));
    assert_eq!(typed(&screen), "");
    assert!(!screen.shows(" из "));
    let (text, seen) = (Rect::from_min_max(egui::pos2(280.0, 100.0), egui::pos2(1300.0, 700.0)), screen.picture());
    assert_eq!(seen.dots(text, is(FOUND[0])) + seen.dots(text, is(CURRENT)), 0);
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(typed(&screen), "", "and the first one has forgotten it too");
    assert!(!screen.shows(" из "));
}

/// The text of a call becomes more exact while somebody is looking through it.
#[test]
fn a_search_goes_along_with_a_text_that_changes() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.find("перв");
    screen.press(Key::Enter);
    assert!(screen.has("2 из 4"));

    // One line has lost the word, and the next one says it twice now.
    let library = screen.app().library.clone();
    let mut exact = library.entry(&id(1)).unwrap();
    exact.segments[1].text = "Привет.".into();
    exact.segments[2].text = "Первый и ещё раз первый".into();
    library.add(&exact).unwrap();
    let session = screen.app().add_session_for_test("Созвон", Source::File("call.m4a".into()));
    screen.app().on_event(&session, Event::Done(Box::new(exact)));
    screen.settle();
    assert_eq!(screen.app().view, View::Entry(id(1)));
    assert_eq!(typed(&screen), "перв", "the search is still there");
    assert!(screen.has("2 из 4"), "and stands in the line in which it stood, at the place that follows");
    let (short, twice, seen) = (line(&screen, "Привет."), line(&screen, "Первый и ещё раз первый"), screen.picture());
    assert_eq!(seen.dots(short, is(FOUND[0])) + seen.dots(short, is(CURRENT)), 0, "nothing is marked where nothing is");
    assert!(seen.dots(twice, is(FOUND[0])) > 100 && seen.dots(twice, is(CURRENT)) > 100, "both places of the new line");
    assert!(is_in_view(&screen, "Первый и ещё раз первый"));
}

/// After a call its text is there at once, and the exact one is made meanwhile. That used to be said where the search
/// field is now.
#[test]
fn a_text_that_is_still_being_made_exact_says_so_next_to_the_name_of_the_recording() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(!screen.shows("Уточняю текст"));
    let call = screen.app().entry(&id(1)).unwrap().as_ref().clone();
    let session = screen.app().add_session_for_test("Созвон по редизайну", Source::File("call.m4a".into()));
    for event in [Event::Started, Event::Saved(Box::new(call)), Event::Fraction { fraction: 0.4, eta: None }] {
        screen.app().on_event(&session, event);
    }
    screen.settle();
    assert_eq!(screen.app().view, View::Entry(id(1)));
    let (said, tabs, field) = (place(&screen, "Уточняю текст 40%"), place(&screen, "Текст"), place(&screen, FIELD));
    assert!(said.bottom() <= tabs.top().min(field.top()), "above the tabs and the field, where it is in nobody's way");
    assert!((said.right() - field.right()).abs() < 1.0, "at the right edge");
    for part in ["Итоги", "Вопросы", "Текст"] {
        screen.click(part);
        assert_eq!(place(&screen, "Уточняю текст 40%"), said, "{part}: and it stays there, whichever part is open");
    }
}

#[test]
fn the_key_for_searching_puts_the_cursor_into_the_field() {
    let mut screen = Screen::new(true);
    let find = |screen: &mut Screen| {
        screen.harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
        screen.settle();
    };
    let has_cursor = |screen: &Screen| field(screen).is_some_and(|field| field.is_focused());
    // No recording is open: the key does nothing, and nothing breaks.
    find(&mut screen);
    assert!(!has_field(&screen));

    screen.act(Action::Show(View::Entry(id(1))));
    assert!(!has_cursor(&screen));
    find(&mut screen);
    assert!(has_cursor(&screen));
    screen.type_text("перв");
    assert!(screen.has("1 из 4"));
    // Pressed again, it selects what is there, so that the next words take its place.
    find(&mut screen);
    screen.type_text("цена");
    assert_eq!(typed(&screen), "цена");

    // From another part of the recording it leads to the text, where the field is.
    screen.click("Итоги");
    assert!(!has_field(&screen));
    find(&mut screen);
    assert_eq!(screen.app().tab, Tab::Text);
    assert!(has_cursor(&screen));
    // Also while the cursor is somewhere else, here in the search for recordings, which is the first field.
    screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().focus();
    screen.settle();
    assert!(!has_cursor(&screen));
    find(&mut screen);
    assert!(has_cursor(&screen));

    // A window above the recording keeps the key for itself: nothing changes behind it.
    screen.press(Key::Escape);
    screen.click("Итоги");
    screen.click("Настройки");
    find(&mut screen);
    assert_eq!(screen.app().tab, Tab::Summary);
    screen.type_text("перв");
    screen.press(Key::Escape);
    screen.click("Текст");
    assert_eq!(typed(&screen), "", "and nothing was typed behind the settings");
}

#[test]
fn the_search_belongs_to_the_text_and_waits_while_another_part_is_open() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    let track = place(&screen, "Место в записи");
    screen.find("перв");
    screen.press(Key::Enter);
    assert!(screen.picture().dots(track, is_mark) > 0);
    for part in ["Итоги", "Вопросы"] {
        screen.click(part);
        assert!(!has_field(&screen) && !screen.shows(" из "), "{part} has no lines to look through");
        assert_eq!(screen.picture().dots(track, is_mark), 0, "{part}: marks without their field would be a riddle");
    }
    screen.click("Текст");
    assert_eq!(typed(&screen), "перв");
    assert!(screen.has("2 из 4"), "back in the text the search is where it was");
}

/// The smallest window, the widest tabs, and a video that takes most of the room.
#[test]
fn the_search_field_never_lies_on_the_tabs_however_little_room_there_is() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        screen.harness.set_size(MIN_SIZE);
        screen.act(Action::Show(View::Entry(id(1))));
        let t = language.strings();
        let (tabs, field) = (place(&screen, &t.tab_questions), place(&screen, &t.find_in_recording));
        assert!(
            tabs.right() + 8.0 <= field.left(),
            "{code}: the tabs end at {} and the field begins at {}",
            tabs.right(),
            field.left()
        );
        assert!((tabs.center().y - field.center().y).abs() < 1.0, "{code}: in one row");
        assert!((field.width() - 300.0).abs() < 1.0, "{code}: the whole field fits, not {}", field.width());
        assert!(field.right() <= MIN_SIZE.x - 8.0, "{code}: inside the window");
    }

    // A video leaves the text half of the room, and a large one much less.
    let mut screen = Screen::new(true);
    let film = screen.app().library.media_dir().join(format!("{}.mov", id(5)));
    std::fs::write(film, "").unwrap();
    screen.act(Action::OpenLibrary);
    screen.harness.set_size(MIN_SIZE);
    screen.act(Action::Show(View::Entry(id(5))));
    let picture = |screen: &Screen| {
        let places = screen.harness.get_all_by_label("Слушать").map(|node| node.rect());
        places.max_by(|one, other| one.area().total_cmp(&other.area())).unwrap()
    };
    let (tabs, field) = (place(&screen, "Вопросы"), place(&screen, FIELD));
    assert!(tabs.right() + 8.0 <= field.left() && (tabs.center().y - field.center().y).abs() < 1.0);
    assert!((220.0..300.0).contains(&field.width()), "next to the tabs, but narrower: {}", field.width());
    assert!(field.right() <= picture(&screen).left());

    screen.click("Увеличить видео");
    let (tabs, field) = (place(&screen, "Вопросы"), place(&screen, FIELD));
    assert!(field.top() >= tabs.bottom(), "no room next to the tabs: the field has a row of its own under them");
    assert!(!field.intersects(tabs) && !field.intersects(place(&screen, "Текст")));
    assert!(field.width() >= 220.0 && field.right() <= picture(&screen).left(), "{field:?}");
    // And there it works as anywhere.
    screen.find("перв");
    assert!(screen.has("1 из 4"));
    let counter = place(&screen, "1 из 4");
    assert!(field.contains_rect(counter), "the counter is inside the field");
    assert!(line(&screen, "173 слова").top() >= field.bottom(), "and the line about the recording under it");
    // The text is narrow here and takes three rows. The mark is in the row that has the word, the second one.
    let text = line(&screen, "Я подготовил два варианта");
    let row = |number: f32| text.with_min_y(text.top() + number * 24.0).with_max_y(text.top() + (number + 1.0) * 24.0);
    let seen = screen.picture();
    assert_eq!(text.height(), 72.0);
    assert!(seen.dots(row(1.0), is(CURRENT)) > 100);
    assert_eq!(seen.dots(row(0.0), is(CURRENT)) + seen.dots(row(2.0), is(CURRENT)), 0);
}

// The line under the tabs

/// The day on which a recording was made, where this computer is.
fn day(created: &str) -> String {
    let time: jiff::Timestamp = created.parse().unwrap();
    Language::Russian.date(time.to_zoned_datetime(jiff::tz::TimeZone::system()).date())
}

#[test]
fn a_call_says_how_long_it_was_when_and_how_many_words_and_who_talked_how_much() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    let said = format!("31 мин 32 с · {} · 173 слова", day("2026-12-22T09:30:00.000Z"));
    assert!(screen.has(&said), "{said}");
    // What the five cards said besides waits in a tooltip, and a screen reader gets it with the line.
    let more = ["Обработано за 2 мин 10 с", "Скорость 14.6x", "Символы 977"];
    assert!(more.iter().all(|fact| !screen.has(fact)));
    let spoken = screen.harness.get_by_label(&said).accesskit_node().description();
    assert_eq!(spoken.as_deref(), Some("Обработано за 2 мин 10 с, Скорость 14.6x, Символы 977"));
    screen.harness.get_by_label(&said).hover();
    screen.settle();
    for fact in more {
        assert!(screen.has(fact), "{fact}");
    }

    let (about, tabs, field) = (place(&screen, &said), place(&screen, "Текст"), place(&screen, FIELD));
    assert!(about.top() >= tabs.bottom().max(field.bottom()) + 4.0, "under the tabs and the field, not on them");

    // The microphone took 745 of the 1596 seconds that the lines of both sides last.
    let (me, others) = (place(&screen, "Я 47%"), place(&screen, "Собеседники 53%"));
    assert!(about.right() < me.left() && me.right() < others.left(), "to the right of the line, in this order");
    assert!((about.center().y - me.center().y).abs() < 2.0 && (me.center().y - others.center().y).abs() < 2.0);
    let (bar, seen) = (Rect::from_x_y_ranges(me.right()..=others.left(), me.y_range()), screen.picture());
    let (mine, theirs) = (seen.dots(bar, is(0xf0f0f0)) as f32, seen.dots(bar, is(0x3a3a3a)) as f32);
    assert!(mine > 0.0 && theirs > 0.0, "a bar between the two");
    assert!(
        (0.43..0.51).contains(&(mine / (mine + theirs))),
        "its parts are as long as the shares: {mine} to {theirs}"
    );
}

#[test]
fn a_file_has_one_side_and_no_share_of_talk() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(2))));
    let said = format!("45 мин 10 с · {} · 173 слова", day("2026-12-22T07:10:00.000Z"));
    assert!(screen.has(&said), "{said}");
    assert!(!screen.shows("%") && !screen.shows("Собеседники"));
    // Nothing else is drawn in the place of the bar.
    let about = place(&screen, &said);
    let (beside, seen) = (Rect::from_x_y_ranges(about.right() + 8.0..=1290.0, about.y_range()), screen.picture());
    assert_eq!(seen.dots(beside, is(0xf0f0f0)) + seen.dots(beside, is(0x3a3a3a)), 0);

    // A call in which only the others have lines has one side as well.
    let library = screen.app().library.clone();
    let mut call = library.entry(&id(1)).unwrap();
    call.segments.retain(|line| line.speaker == Some(Speaker::Others));
    library.add(&call).unwrap();
    screen.act(Action::OpenLibrary);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(screen.shows("31 мин 32 с") && !screen.shows("%"));
}

#[test]
fn the_tab_of_the_questions_says_how_many_notes_are_kept() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(screen.has("Вопросы"), "no notes, no number");
    let empty = place(&screen, "Вопросы");
    let library = screen.app().library.clone();
    for question in ["Что решили?", "Какие сроки?"] {
        library
            .add_note(&id(1), Note { question: question.into(), answer: "Берём первый вариант.".into(), at: None })
            .unwrap();
    }
    screen.act(Action::OpenLibrary);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(screen.has("Вопросы 2") && !screen.has("Вопросы"));
    let counted = place(&screen, "Вопросы 2");
    assert!(
        counted.width() > empty.width() + 8.0 && counted.left() == empty.left(),
        "the number has room after the name"
    );

    let note = screen.app().entry(&id(1)).unwrap().notes[0].clone();
    screen.act(Action::DeleteNote(id(1), note));
    assert!(screen.has("Вопросы 1"));
    screen.click("Вопросы 1");
    assert_eq!(screen.app().tab, Tab::Questions);
    assert!(screen.shows("Берём первый вариант."), "the note that is left");
}
