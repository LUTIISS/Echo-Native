//! A finished recording on the screen: with text, without it, and without its sound.

mod common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{ANSWER, Screen, connected, id, is, projects, sum_up};
use echo::EchoApp;
use echo::app::{Action, MIN_SIZE, View};
use echo::export::Format;
use echo::i18n::Language;
use echo::study::Tab;
use echo_ai::chat::Problem;
use echo_core::queue::{Event, Source};
use echo_core::settings::Settings;
use echo_core::text::SpeakerNames;
use echo_core::tools::Tools;
use echo_core::{Note, Segment, Speaker, Summary};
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
    assert!(matches!(screen.app().view(), View::Session(_)), "the work is shown");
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
    let open = screen.app().view();
    let View::Entry(open) = open else { panic!("an entry is open") };
    library.delete(&open).unwrap();
    screen.act(Action::OpenLibrary);
    assert_eq!(screen.app().view(), View::Records);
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
        250 => "Строка 250: Матвеи\u{306} расскажет подробнее.".to_owned(),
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

/// Another mode is looked at, and the recording stays open behind it. Its sound stops, because no button there
/// could stop it. The place in the text, the search and the moment of the sound wait for the way back.
#[test]
fn a_recording_keeps_its_place_and_falls_silent_while_another_mode_is_looked_at() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    screen.app().transcript.play_made_up(100.0 * 6.0 + 0.5);
    screen.settle();
    assert!(is_in_view(&screen, "Строка 100:") && screen.has("Пауза"));
    screen.find("ежевика");
    assert!(is_in_view(&screen, "ежевика"));
    let heard = position(&screen);
    assert!(heard.is_some_and(|heard| heard > 0.0));

    for mode in ["Медиа", "Эфир"] {
        screen.click(mode);
        assert!(!screen.shows("ежевика"), "{mode}: the recording has left the screen");
        screen.click("Записи");
        assert!(is_in_view(&screen, "ежевика"), "{mode}: the found place is on the screen again");
        assert_eq!(typed(&screen), "ежевика", "{mode}: and so is what was looked for");
        assert!(screen.has("Слушать") && !screen.has("Пауза"), "{mode}: the sound has stopped");
        assert_eq!(position(&screen), heard, "{mode}: and waits where it was");
    }

    // Another recording is another matter: it begins with an empty search.
    screen.click("Голосовая заметка.m4a");
    assert!(typed(&screen).is_empty() && !screen.shows("ежевика"));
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
        ("матвей", "Строка 250"),
        ("матвеи\u{306}", "Строка 250"),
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
    assert_eq!(screen.app().view(), View::Entry(id(1)));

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
    assert_eq!(screen.app().view(), View::Entry(id(2)));
    assert!(screen.shows("Давай начнём с первого"));
    assert_eq!(typed(&screen), "");
    assert!(!screen.shows(" из "));
    let (text, seen) = (Rect::from_min_max(egui::pos2(320.0, 100.0), egui::pos2(1300.0, 700.0)), screen.picture());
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
    assert_eq!(screen.app().view(), View::Entry(id(1)));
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
    assert_eq!(screen.app().view(), View::Entry(id(1)));
    let (said, tabs, field) = (place(&screen, "Уточняю текст 40%"), place(&screen, "Текст"), place(&screen, FIELD));
    assert!(said.bottom() <= tabs.top().min(field.top()), "above the tabs and the field, where it is in nobody's way");
    // This call lies in a folder, so the switch for its memory has the right edge, and the words stand before it.
    let switch = place(&screen, SWITCH);
    assert!((switch.right() - 6.0 - field.right()).abs() < 1.0, "the switch is at the right edge");
    assert!(
        (switch.left() - said.right() - 14.0).abs() < 1.0,
        "and the words are right before it: {said:?} {switch:?}"
    );
    for part in ["Итоги", "Вопросы", "Текст"] {
        screen.click(part);
        assert_eq!(place(&screen, "Уточняю текст 40%"), said, "{part}: and it stays there, whichever part is open");
    }

    // A recording that lies in no folder has no switch. There the words have the right edge to themselves.
    screen.act(Action::Show(View::Entry(id(3))));
    refining(&mut screen, 3, 0.4);
    let (alone, field) = (place(&screen, "Уточняю текст 40%"), place(&screen, FIELD));
    assert!(remembered(&screen).is_none() && (alone.right() - field.right()).abs() < 1.0, "at the right edge");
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
        // The last of the parts is the analysis of the call.
        let (tabs, field) = (place(&screen, &t.tab_analysis), place(&screen, &t.find_in_recording));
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

    // A video leaves the text less of the room, and a large one much less. In a window a little wider than the
    // smallest the field still stands next to the four tabs, only narrower.
    let mut screen = Screen::new(true);
    let film = screen.app().library.media_dir().join(format!("{}.mov", id(5)));
    std::fs::write(film, "").unwrap();
    screen.act(Action::OpenLibrary);
    screen.harness.set_size(egui::vec2(MIN_SIZE.x + 150.0, MIN_SIZE.y));
    screen.act(Action::Show(View::Entry(id(5))));
    let picture = |screen: &Screen| {
        let places = screen.harness.get_all_by_label("Слушать").map(|node| node.rect());
        places.max_by(|one, other| one.area().total_cmp(&other.area())).unwrap()
    };
    let (tabs, field) = (place(&screen, "Разбор"), place(&screen, FIELD));
    assert!(tabs.right() + 8.0 <= field.left() && (tabs.center().y - field.center().y).abs() < 1.0);
    assert!((220.0..300.0).contains(&field.width()), "next to the tabs, but narrower: {}", field.width());
    assert!(field.right() <= picture(&screen).left());

    // In the smallest window there is no room next to the tabs: the field has a row of its own under them, beside
    // a small video and beside a large one.
    screen.harness.set_size(MIN_SIZE);
    screen.settle();
    for larger in [false, true] {
        if larger {
            screen.click("Увеличить видео");
        }
        let (tabs, field) = (place(&screen, "Разбор"), place(&screen, FIELD));
        assert!(field.top() >= tabs.bottom(), "{larger}: {field:?} {tabs:?}");
        assert!(!field.intersects(tabs) && !field.intersects(place(&screen, "Текст")));
        assert!(field.width() >= 220.0 && field.right() <= picture(&screen).left(), "{larger}: {field:?}");
        assert!(tabs.right() <= picture(&screen).left(), "{larger}: the four tabs have room beside the video");
    }
    // And there it works as anywhere.
    let field = place(&screen, FIELD);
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
            .add_note(
                &id(1),
                Note {
                    question: question.into(), answer: "Берём первый вариант.".into(), at: None, model: None
                },
            )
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

// The memory of a project

const SWITCH: &str = "В памяти проекта";

/// What the switch at the right end of the title row says, to a screen reader as well. `None` if there is no switch.
fn remembered(screen: &Screen) -> Option<bool> {
    let switch = screen.harness.query_by_label(SWITCH)?.accesskit_node();
    assert_eq!(switch.role(), egui::accesskit::Role::Switch);
    Some(switch.toggled() == Some(egui::accesskit::Toggled::True))
}

/// What a screen reader says after the name of the switch, and what the tooltip shows.
fn meaning(screen: &Screen) -> String {
    screen.harness.get_by_label(SWITCH).accesskit_node().description().expect("the switch explains itself")
}

/// What the file of a recording says about the memory: nothing, unless the recording was taken out.
fn on_disk(screen: &mut Screen, entry: u32) -> Option<bool> {
    let file = screen.app().library.root().join(".echo").join(format!("{}.json", id(entry)));
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    stored.get("inProjectMemory").map(|answer| answer.as_bool().expect("yes or no"))
}

/// The text of a call is there, and the exact one is still being made.
fn refining(screen: &mut Screen, entry: u32, fraction: f32) {
    let call = screen.app().entry(&id(entry)).unwrap().as_ref().clone();
    let session = screen.app().add_session_for_test(&call.file_name.clone(), Source::File("call.m4a".into()));
    for event in [Event::Started, Event::Saved(Box::new(call)), Event::Fraction { fraction, eta: None }] {
        screen.app().on_event(&session, event);
    }
    screen.settle();
}

#[test]
fn the_switch_takes_a_recording_out_of_the_memory_of_its_project_and_back_in() {
    let mut screen = Screen::new(true);
    // "Работа" becomes a project. The call lies in "Созвоны", a folder inside it.
    projects(&mut screen, &[901]);
    sum_up(&mut screen, &[1]);
    screen.act(Action::Show(View::Entry(id(1))));
    assert_eq!(remembered(&screen), Some(true), "nobody has taken it out");
    assert_eq!(on_disk(&mut screen, 1), None, "and its file is the file of any earlier version");

    screen.click(SWITCH);
    assert_eq!(remembered(&screen), Some(false));
    assert!(!screen.app().entry(&id(1)).unwrap().in_project_memory);
    assert_eq!(on_disk(&mut screen, 1), Some(false), "on disk at once, not when Echo is closed");
    screen.click(SWITCH);
    assert_eq!(remembered(&screen), Some(true));
    assert_eq!(on_disk(&mut screen, 1), None, "back in, its file says nothing about it again");

    // Without a mouse: the space bar sets the switch that has the focus, and does not start the player instead.
    screen.harness.get_by_label(SWITCH).focus();
    screen.settle();
    screen.press(Key::Space);
    assert_eq!((remembered(&screen), on_disk(&mut screen, 1)), (Some(false), Some(false)));
    assert!(screen.has("Слушать") && !screen.has("Пауза"), "the key was meant for the switch");

    // The switch belongs to the recording, not to one of its parts: it stays where it is, and as it is.
    let at = place(&screen, SWITCH);
    for part in ["Итоги", "Вопросы", "Текст"] {
        screen.click(part);
        assert_eq!((place(&screen, SWITCH), remembered(&screen)), (at, Some(false)), "{part}");
    }
    // Another recording of the project has its own answer.
    sum_up(&mut screen, &[6]);
    screen.act(Action::Show(View::Entry(id(6))));
    assert_eq!(remembered(&screen), Some(true));
    assert_eq!((on_disk(&mut screen, 6), on_disk(&mut screen, 1)), (None, Some(false)));
}

#[test]
fn a_recording_taken_out_of_the_memory_is_still_out_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    // Echo has been used here before: the first steps, which take the whole window, are behind it.
    let settings =
        Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    settings.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    projects(&mut screen, &[901]);
    sum_up(&mut screen, &[1, 6]);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click(SWITCH);
    assert_eq!(remembered(&screen), Some(false));
    drop(screen);

    let mut screen = Screen::start(home.path());
    screen.act(Action::Show(View::Entry(id(1))));
    assert_eq!(remembered(&screen), Some(false), "found the way it was left");
    screen.act(Action::Show(View::Entry(id(6))));
    assert_eq!(remembered(&screen), Some(true), "and nothing else was taken out with it");
    // Taken in again, it is in after the next start as well.
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click(SWITCH);
    drop(screen);
    let mut screen = Screen::start(home.path());
    screen.act(Action::Show(View::Entry(id(1))));
    assert_eq!(remembered(&screen), Some(true));
}

#[test]
fn the_switch_says_in_a_tooltip_what_it_means_and_names_the_project() {
    let mut screen = Screen::new(true);
    projects(&mut screen, &[901]);
    sum_up(&mut screen, &[1]);
    screen.act(Action::Show(View::Entry(id(1))));
    let hint = "Пока включено, нейросеть учитывает итоги этой записи в следующих созвонах проекта «Работа».";
    assert_eq!(meaning(&screen), hint, "a screen reader says it after the name of the switch");
    assert!(!screen.has(hint), "and nobody else is bothered with it");
    screen.harness.get_by_label(SWITCH).hover();
    screen.settle();
    assert!(screen.has(hint), "until the pointer rests on the switch or on its name");

    // The recording is in "Созвоны". Once that folder is a project of its own, it is the one that remembers.
    projects(&mut screen, &[902]);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(meaning(&screen).ends_with("проекта «Созвоны»."), "{}", meaning(&screen));

    // A recording that nobody has summed up has nothing to remember yet. Its switch says so, and can be set all the
    // same: the summary may come later.
    screen.act(Action::Show(View::Entry(id(6))));
    assert_eq!(remembered(&screen), Some(true));
    let waits = "У этой записи пока нет итогов. Когда они появятся, нейросеть будет учитывать их в следующих созвонах \
                 проекта «Созвоны», если переключатель включён.";
    assert_eq!(meaning(&screen), waits);
    screen.click(SWITCH);
    assert_eq!((remembered(&screen), on_disk(&mut screen, 6)), (Some(false), Some(false)));
    // The summary arrives, and the answer that was given before is still there.
    sum_up(&mut screen, &[6]);
    screen.act(Action::Show(View::Entry(id(6))));
    assert_eq!(remembered(&screen), Some(false));
    assert!(meaning(&screen).starts_with("Пока включено, нейросеть учитывает итоги"), "{}", meaning(&screen));
}

#[test]
fn only_a_recording_in_no_folder_has_no_switch_and_a_quiet_title_row() {
    let mut screen = Screen::new(true);
    sum_up(&mut screen, &[1, 2, 5]);
    // Nothing but the name and the language may be in the row: the right half of it is empty.
    let is_quiet = |screen: &mut Screen| {
        // The pointer is drawn into the picture as well, so it waits somewhere else meanwhile.
        screen.harness.hover_at(egui::pos2(700.0, 400.0));
        screen.settle();
        let beside = Rect::from_min_max(egui::pos2(800.0, 4.0), egui::pos2(1296.0, 52.0));
        screen.picture().dots(beside, |color| !is(0x1f1f1f)(color)) == 0
    };
    // The interview lies in no folder. Nobody keeps its memory, so there is nothing to switch.
    screen.act(Action::Show(View::Entry(id(2))));
    assert_eq!(remembered(&screen), None);
    assert!(is_quiet(&mut screen), "nothing takes the place of the switch");

    // "Учёба" is a folder and no project. It remembers its own recordings, as it did before there was a switch, and
    // the switch says so by the name of the folder.
    screen.act(Action::Show(View::Entry(id(5))));
    assert_eq!(remembered(&screen), Some(true));
    assert!(!is_quiet(&mut screen));
    let hint = "Пока включено, нейросеть учитывает итоги этой записи в следующих созвонах папки «Учёба».";
    assert_eq!(meaning(&screen), hint);
    screen.harness.get_by_label(SWITCH).hover();
    screen.settle();
    assert!(screen.has(hint), "the tooltip");
    screen.click(SWITCH);
    assert_eq!((remembered(&screen), on_disk(&mut screen, 5)), (Some(false), Some(false)));

    // "Созвоны" lies inside "Работа", and neither is a project: each folder keeps its own memory.
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(meaning(&screen).ends_with("в следующих созвонах папки «Созвоны»."), "{}", meaning(&screen));
    // The other recording of that folder has no summary yet.
    screen.act(Action::Show(View::Entry(id(6))));
    let waits = "У этой записи пока нет итогов. Когда они появятся, нейросеть будет учитывать их в следующих созвонах \
                 папки «Созвоны», если переключатель включён.";
    assert_eq!((remembered(&screen), meaning(&screen).as_str()), (Some(true), waits));
    // Once "Работа" is a project, everything inside it is in the memory of that project.
    projects(&mut screen, &[901]);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(meaning(&screen).ends_with("в следующих созвонах проекта «Работа»."), "{}", meaning(&screen));

    // Moved out of every folder, the lecture has no switch any more. It keeps its answer for the next folder.
    screen.act(Action::Move(vec![id(5)], None));
    screen.act(Action::Show(View::Entry(id(5))));
    assert_eq!((remembered(&screen), on_disk(&mut screen, 5)), (None, Some(false)));
    assert!(is_quiet(&mut screen));
    screen.act(Action::Move(vec![id(5)], Some(id(902))));
    screen.act(Action::Show(View::Entry(id(5))));
    assert_eq!(remembered(&screen), Some(false));
}

/// The canvas under the title row, and the letters of the name on it.
const CANVAS: u32 = 0x1f1f1f;
const LETTERS: u32 = 0xf0f0f0;

/// Looks at the title row of the open recording: the words about the text and the switch stand side by side, in
/// one row, with empty canvas before each of them, and the name has kept its room. Returns the places of the two.
fn title_row_is_in_order(screen: &mut Screen, language: Language, ends_at: f32, what: &str) -> (Rect, Rect) {
    let t = language.strings();
    let (switch, note) = (place(screen, &t.project_memory), place(screen, &format!("{} 100%", t.refining_text)));
    assert!(switch.right() <= ends_at - 8.0, "{what}: the switch is inside its side of the window: {switch:?}");
    assert!(
        note.right() + 12.0 <= switch.left(),
        "{what}: the words end at {} and the switch begins at {}",
        note.right(),
        switch.left()
    );
    assert!((note.center().y - switch.center().y).abs() < 1.0, "{what}: in one row");
    // The recording begins 16 points after the line that parts the list from it.
    let begins_at = screen.harness.get_by_label(&t.tab_text).rect().left();
    let name = note.left() - 36.0 - begins_at;
    assert!(name >= 180.0, "{what}: {name} points are left for the name");
    let seen = screen.picture();
    let band = |from: f32, to: f32| Rect::from_x_y_ranges(from..=to, switch.y_range());
    let (before_note, before_switch) =
        (band(note.left() - 34.0, note.left() - 23.0), band(note.right() + 2.0, switch.left()));
    for (gap, name) in [(before_note, "the words"), (before_switch, "the switch")] {
        assert_eq!(seen.dots(gap, |color| !is(CANVAS)(color)), 0, "{what}: nothing runs into {name}");
    }
    let begins = band(begins_at, begins_at + 150.0);
    assert!(seen.dots(begins, is(LETTERS)) > 200, "{what}: the name can be read");
    (switch, note)
}

#[test]
fn the_title_row_has_room_for_the_words_about_the_text_and_for_the_switch_in_the_smallest_window() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        projects(&mut screen, &[901]);
        // A name that would fill the whole row if it were let.
        let library = screen.app().library.clone();
        library.rename(&id(1), "Созвон по редизайну карточки товара со всеми подрядчиками и заказчиком.m4a").unwrap();
        sum_up(&mut screen, &[1]);
        screen.harness.set_size(MIN_SIZE);
        screen.act(Action::Show(View::Entry(id(1))));
        refining(&mut screen, 1, 1.0);
        let (switch, note) = title_row_is_in_order(&mut screen, language, MIN_SIZE.x, code);
        // Here there is room for everything: the switch has its name before it, and the number its words.
        assert!(switch.width() > 120.0 && note.width() > 90.0, "{code}: {switch:?} {note:?}");
        assert!((switch.right() - 6.0 - (MIN_SIZE.x - 16.0)).abs() < 1.0, "{code}: the switch is at the right edge");

        // The exact text is there: the words go, and the switch has not moved.
        let session = screen.app().sessions[0].id.clone();
        let exact = screen.app().entry(&id(1)).unwrap().as_ref().clone();
        screen.app().on_event(&session, Event::Done(Box::new(exact)));
        screen.settle();
        assert!(!screen.shows(&language.strings().refining_text));
        assert_eq!(place(&screen, &language.strings().project_memory), switch, "{code}");
    }
}

/// Beside a video the text has half of the window, and beside a large one much less.
#[test]
fn beside_a_video_the_title_row_writes_less_and_keeps_the_switch_and_the_name() {
    let mut screen = Screen::new(true);
    let film = screen.app().library.media_dir().join(format!("{}.mov", id(5)));
    std::fs::write(film, "").unwrap();
    projects(&mut screen, &[903]);
    sum_up(&mut screen, &[5]);
    screen.harness.set_size(MIN_SIZE);
    screen.act(Action::Show(View::Entry(id(5))));
    refining(&mut screen, 5, 1.0);
    let picture = |screen: &Screen| {
        let places = screen.harness.get_all_by_label("Слушать").map(|node| node.rect());
        places.max_by(|one, other| one.area().total_cmp(&other.area())).unwrap()
    };
    let ends_at = picture(&screen).left();
    let (switch, note) = title_row_is_in_order(&mut screen, Language::Russian, ends_at, "beside a video");
    assert!(switch.width() > 120.0, "the switch still has its name: {switch:?}");
    assert!(note.width() < 50.0, "the words about the text have gone, their number has stayed: {note:?}");

    screen.click("Увеличить видео");
    let ends_at = picture(&screen).left();
    let (switch, note) = title_row_is_in_order(&mut screen, Language::Russian, ends_at, "beside a large video");
    assert!(switch.width() < 60.0 && note.width() < 50.0, "only the signs are left: {switch:?} {note:?}");
    // The switch is still the switch: it has its name for a screen reader, says what it means, and can be set.
    assert_eq!(remembered(&screen), Some(true));
    assert!(meaning(&screen).ends_with("проекта «Учёба»."));
    screen.click(SWITCH);
    assert_eq!((remembered(&screen), on_disk(&mut screen, 5)), (Some(false), Some(false)));
    // What the number stands for is told to whoever lets the pointer rest on it.
    screen.harness.get_by_label("Уточняю текст 100%").hover();
    screen.settle();
    assert_eq!(screen.harness.query_all_by_label("Уточняю текст 100%").count(), 2, "the number and its tooltip");
}

// Saving a recording as a file

/// What the menu of "Export" offers, from the top: every kind of file with the ending that stands next to it.
const KINDS: [(&str, &str); 6] = [
    ("Текст", ".txt"),
    ("Текст с таймкодами", ".txt"),
    ("Субтитры для видео", ".srt"),
    ("Markdown", ".md"),
    ("Word", ".docx"),
    ("PDF", ".pdf"),
];

const SUMMARY: &str = "## Кратко\nБерём **первый** вариант, второй проверим на группе. [15:46]\n\n\
                       ## Задачи\n- [x] Макеты к четвергу\n- [ ] Поправить два оттенка [21:41]";

/// The items of the open menu with their endings and their places, from the top. An ending is only painted, so it
/// is what a screen reader says after the name of the item.
fn offered(screen: &Screen) -> Vec<(String, String, Rect)> {
    let items = screen.harness.query_all_by(|node| node.description().is_some_and(|said| said.starts_with('.')));
    let read = |item: egui_kittest::Node<'_>| {
        let node = item.accesskit_node();
        (node.label().unwrap_or_default(), node.description().unwrap_or_default(), item.rect())
    };
    let mut items: Vec<_> = items.map(read).collect();
    items.sort_by(|one, other| one.2.top().total_cmp(&other.2.top()));
    items
}

fn names(items: &[(String, String, Rect)]) -> Vec<(&str, &str)> {
    items.iter().map(|(name, ending, _)| (name.as_str(), ending.as_str())).collect()
}

/// The first recording of the made-up library with what a model wrote about it.
fn summed_up(screen: &mut Screen) {
    let summary =
        Summary { text: SUMMARY.into(), model: "Claude Opus".into(), created_at: "2026-12-22T17:05:00Z".into() };
    screen.app().library.clone().set_summary(&id(1), summary).unwrap();
    screen.act(Action::OpenLibrary);
    screen.act(Action::Show(View::Entry(id(1))));
}

/// A folder as people have them, with Russian letters and a space in its name.
fn folder_for_exports(home: &tempfile::TempDir) -> PathBuf {
    let folder = home.path().join("Мои документы").join("Записи созвонов");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// Every line of the first recording with its speaker, as "Copy" and the plain text file have it.
fn whole_text(screen: &mut Screen) -> String {
    let entry = screen.app().entry(&id(1)).unwrap().clone();
    echo_core::text::plain(&entry.segments, Some(SpeakerNames { me: "Я", others: "Собеседники" }))
}

#[test]
fn the_export_button_opens_a_menu_with_six_kinds_of_file() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(screen.has("Экспорт") && !screen.has("Экспорт TXT"), "one button for every kind of file");
    assert!(offered(&screen).is_empty(), "the menu is closed until somebody asks for it");

    screen.click("Экспорт");
    let items = offered(&screen);
    assert_eq!(names(&items), KINDS);
    // The bar is at the lower edge of the window: the menu stands above its button and begins where that begins.
    let (button, copy) = (place(&screen, "Экспорт"), place(&screen, "Копировать"));
    let (first, last) = (items[0].2, items[5].2);
    assert!(last.bottom() <= button.top() && button.top() - last.bottom() < 16.0, "right above the button");
    assert!((first.left() - button.left()).abs() < 8.0 && first.top() > 300.0, "{first:?} above {button:?}");
    // Two groups: the lines for other programs, and whole documents. The line between them takes some room.
    let step = items[1].2.top() - items[0].2.top();
    assert_eq!(items[2].2.top() - items[1].2.top(), step);
    assert!(items[3].2.top() - items[2].2.top() > step && items[4].2.top() - items[3].2.top() == step);
    // "Copy" has kept its place next to the button, and its work: the whole text.
    assert!(copy.right() <= button.left() && (copy.center().y - button.center().y).abs() < 1.0);
    screen.press(Key::Escape);
    assert!(offered(&screen).is_empty(), "Escape closes the menu");
    let copied = screen.copied_after(|screen| screen.harness.get_by_label("Копировать").click());
    assert_eq!(copied, Some(whole_text(&mut screen)));

    // A second click on the button closes the menu again, and so does a click anywhere else.
    screen.click("Экспорт");
    screen.click("Экспорт");
    assert!(offered(&screen).is_empty());
    screen.click("Экспорт");
    screen.click("Вперёд на 10 секунд");
    assert!(offered(&screen).is_empty());

    // The questions have a field in the place of the bar, and a summary that is not there cannot be saved.
    for part in ["Вопросы", "Итоги"] {
        screen.click(part);
        assert!(!screen.has("Экспорт") && !screen.has("Копировать"), "{part}");
    }
}

#[test]
fn every_kind_of_file_is_written_where_the_user_says_and_can_be_read_back() {
    let mut screen = Screen::new(true);
    summed_up(&mut screen);
    let home = tempfile::tempdir().unwrap();
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    let (first, last) = ("Всем привет, давайте начнём. Сегодня хочу пройтись", "Всё, решили. Спасибо, до четверга.");
    let about = format!("{} · 31 мин 32 с · Russian", day("2026-12-22T09:30:00.000Z"));

    // The text and the subtitles are files that people open in any editor. The two texts have one name, as the
    // button had before: whoever wants both says so in the dialog.
    for (kind, name, begins, ends) in [
        (
            "Текст",
            "Созвон по редизайну_transcript.txt",
            "Собеседники: Всем привет",
            "Собеседники: Всё, решили. Спасибо, до четверга.",
        ),
        (
            "Текст с таймкодами",
            "Созвон по редизайну_transcript.txt",
            "[00:00] Собеседники: Всем привет",
            "[27:35] Собеседники: Всё, решили. Спасибо, до четверга.",
        ),
        (
            "Субтитры для видео",
            "Созвон по редизайну.srt",
            "1\n00:00:00,000 --> 00:01:46,400\nСобеседники: Всем привет",
            "15\n00:27:35,500 --> 00:29:21,900\nСобеседники: Всё, решили. Спасибо, до четверга.\n",
        ),
    ] {
        screen.export(kind);
        assert!(screen.shows(&format!("Сохранено: {name}")), "{kind}: the user is told that the file is there");
        let text = std::fs::read_to_string(folder.join(name)).unwrap();
        assert!(text.starts_with(begins) && text.ends_with(ends), "{kind}: {text}");
        assert!(text.contains("Я: Привет. Я подготовил два варианта"), "{kind}: both sides have their names");
    }
    // The plain text is what "Copy" puts on the clipboard, to the letter.
    screen.export("Текст");
    let text = std::fs::read_to_string(folder.join("Созвон по редизайну_transcript.txt")).unwrap();
    assert_eq!(text, whole_text(&mut screen));

    // Markdown is a text as well: the name, the line about the recording, every line, and what the model wrote.
    screen.export("Markdown");
    assert!(screen.shows("Сохранено: Созвон по редизайну.md"));
    let markdown = std::fs::read_to_string(folder.join("Созвон по редизайну.md")).unwrap();
    assert!(
        markdown.starts_with(&format!("# Созвон по редизайну\n\n*{about}*\n\n[00:00] **Собеседники:** {first}")),
        "{markdown}"
    );
    assert!(
        markdown
            .contains(&format!("[27:35] **Собеседники:** {last}\n\n## Итоги\n\n### Кратко\nБерём **первый** вариант"))
    );
    assert!(markdown.ends_with("- [ ] Поправить два оттенка [21:41]\n"));

    // The documents are read back by the reader that Echo has for the documents of a project.
    for (kind, name) in [("Word", "Созвон по редизайну.docx"), ("PDF", "Созвон по редизайну.pdf")]
    {
        screen.export(kind);
        assert!(screen.shows(&format!("Сохранено: {name}")), "{kind}");
        let read = echo_core::documents::read(&folder.join(name)).unwrap();
        let words: Vec<&str> = read.split_whitespace().collect();
        let text = words.join(" ");
        // The summary comes first, under its heading, and the lines follow under theirs.
        let head = format!(
            "Созвон по редизайну {about} Итоги Кратко Берём первый вариант, второй проверим на группе. [15:46]"
        );
        assert!(text.starts_with(&head), "{kind}: {text}");
        assert!(
            text.contains(
                "Задачи ✓ Макеты к четвергу □ Поправить два оттенка [21:41] Текст 00:00 Собеседники: Всем привет"
            ),
            "{kind}: {text}"
        );
        assert!(
            text.contains("01:58 Я: Привет. Я подготовил два варианта")
                && text.ends_with(&format!("27:35 Собеседники: {last}")),
            "{kind}: {text}"
        );
        assert!(!text.contains("**") && !text.contains("##"), "{kind}: no sign of Markdown is left");
    }
    let saved: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(saved.len(), 5, "nothing else was written: {saved:?}");
}

#[test]
fn where_the_summary_is_open_it_can_be_saved_alone_as_before() {
    let mut screen = Screen::new(true);
    summed_up(&mut screen);
    let home = tempfile::tempdir().unwrap();
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    screen.click("Итоги");
    assert!(screen.has("Экспорт") && screen.has("Копировать") && screen.has("Собрать заново"));
    screen.click("Экспорт");
    let items = offered(&screen);
    assert_eq!(names(&items)[0], ("Только итоги", ".md"), "what the button did here before it had a menu comes first");
    assert_eq!(names(&items)[1..], KINDS, "and the recording as a whole is offered as everywhere");
    let step = items[2].2.top() - items[1].2.top();
    assert!(items[1].2.top() - items[0].2.top() > step, "with a line between the two");
    screen.press(Key::Escape);

    screen.export("Только итоги");
    assert!(screen.shows("Сохранено: Созвон по редизайну_summary.md"));
    assert_eq!(std::fs::read_to_string(folder.join("Созвон по редизайну_summary.md")).unwrap(), SUMMARY);
    // Here "Copy" still copies what is on the screen: the summary.
    let copied = screen.copied_after(|screen| screen.harness.get_by_label("Копировать").click());
    assert_eq!(copied.as_deref(), Some(SUMMARY));
    // On the text the summary has no item of its own: it is a part of the three documents.
    screen.click("Текст");
    screen.click("Экспорт");
    assert_eq!(names(&offered(&screen)), KINDS);
}

/// Somebody who looks at the save dialog and closes it. Returns the list of what the dialog was asked: the name it
/// began with, and the kind of file.
fn backs_out_of_the_dialog(screen: &mut Screen) -> Rc<RefCell<Vec<(String, Format)>>> {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let noted = asked.clone();
    screen.app().save_dialog = Box::new(move |name, format| {
        noted.borrow_mut().push((name.to_owned(), format));
        None
    });
    asked
}

#[test]
fn the_save_dialog_begins_with_a_name_for_every_kind_and_backing_out_of_it_saves_nothing() {
    let mut screen = Screen::new(true);
    summed_up(&mut screen);
    let asked = backs_out_of_the_dialog(&mut screen);
    screen.click("Итоги");
    for kind in ["Только итоги", "Текст", "Текст с таймкодами", "Субтитры для видео", "Markdown", "Word", "PDF"]
    {
        screen.export(kind);
        assert!(!screen.shows("Сохранено") && !screen.shows("Не удалось"), "{kind}: nothing happened, nothing is said");
        assert!(!screen.app().is_exporting());
    }
    let expected = [
        ("Созвон по редизайну_summary.md", Format::Summary),
        ("Созвон по редизайну_transcript.txt", Format::Text),
        ("Созвон по редизайну_transcript.txt", Format::Timed),
        ("Созвон по редизайну.srt", Format::Subtitles),
        ("Созвон по редизайну.md", Format::Markdown),
        ("Созвон по редизайну.docx", Format::Word),
        ("Созвон по редизайну.pdf", Format::Pdf),
    ];
    assert_eq!(*asked.borrow(), expected.map(|(name, format)| (name.to_owned(), format)));
    for (name, format) in expected {
        assert!(name.ends_with(&format!(".{}", format.ending())), "{name}");
    }
}

/// Enter on the button opens the menu, the arrows walk through it, and Enter takes the kind of file at which they
/// stand. A click closes a menu by itself, and a key has to do the same.
#[test]
fn the_menu_of_the_kinds_of_file_works_without_a_mouse() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    let asked = backs_out_of_the_dialog(&mut screen);
    let focused = |screen: &Screen| {
        let items = screen.harness.query_all_by(|node| node.description().is_some() && node.is_focused());
        items.map(|item| item.accesskit_node().label().unwrap_or_default()).collect::<Vec<_>>()
    };
    screen.harness.get_by_label("Экспорт").focus();
    screen.settle();
    screen.press(Key::Enter);
    assert_eq!(names(&offered(&screen)), KINDS);
    for kind in ["Текст", "Текст с таймкодами", "Субтитры для видео", "Markdown", "Word"]
    {
        screen.press(Key::ArrowDown);
        assert_eq!(focused(&screen), [kind]);
    }
    screen.press(Key::ArrowUp);
    assert_eq!(focused(&screen), ["Markdown"]);
    screen.press(Key::Enter);
    assert_eq!(*asked.borrow(), [("Созвон по редизайну.md".to_owned(), Format::Markdown)]);
    assert!(offered(&screen).is_empty(), "a choice closes the menu, however it was made");
    // Escape closes it without a choice.
    screen.harness.get_by_label("Экспорт").focus();
    screen.settle();
    screen.press(Key::Enter);
    screen.press(Key::ArrowDown);
    screen.press(Key::Escape);
    assert!(offered(&screen).is_empty() && asked.borrow().len() == 1);
}

#[test]
fn a_file_that_cannot_be_written_says_why() {
    let mut screen = Screen::new(true);
    screen.act(Action::Show(View::Entry(id(1))));
    let home = tempfile::tempdir().unwrap();
    // The folder was there when the dialog showed it, and is gone now: a stick that was pulled out.
    let gone = home.path().join("Флешка").join("Записи");
    screen.save_into(&gone);
    for (kind, name) in [("PDF", "Созвон по редизайну.pdf"), ("Текст", "Созвон по редизайну_transcript.txt")]
    {
        screen.export(kind);
        let said = screen.harness.get_by_label_contains("Не удалось сохранить").accesskit_node().value().unwrap();
        assert!(said.starts_with(&format!("Не удалось сохранить {name}: ")), "{said}");
        // The reason is the one that the system gives, in its own words.
        assert!(said.contains("os error"), "{said}");
        assert!(!screen.shows("Сохранено") && !gone.exists());
    }
    // Nothing is stuck: the same button saves into a folder that is there.
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    screen.export("PDF");
    assert!(screen.shows("Сохранено: Созвон по редизайну.pdf") && !screen.shows("Не удалось"));
    assert!(folder.join("Созвон по редизайну.pdf").is_file());

    // The thread that writes ends in the middle of its work, without a word. The window does not wait for ever.
    screen.app().exporter = |_| std::panic::resume_unwind(Box::new("the disk is gone"));
    screen.export("Word");
    assert!(screen.shows("Не удалось сохранить Созвон по редизайну.docx: ") && !screen.shows("Сохранено"));
    assert!(!folder.join("Созвон по редизайну.docx").exists());
}

#[test]
fn documents_speak_the_language_of_the_window() {
    let mut screen = Screen::new(true);
    summed_up(&mut screen);
    let home = tempfile::tempdir().unwrap();
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    for (language, export, me, length, summary, text, saved) in [
        (Language::English, "Export", "Me", "31 min 32 s", "Notes", "Text", "Saved: "),
        (Language::German, "Exportieren", "Ich", "31 min 32 s", "Protokoll", "Text", "Gespeichert: "),
        (Language::French, "Exporter", "Moi", "31 min 32 s", "Compte rendu", "Texte", "Enregistré : "),
    ] {
        screen.app().language = language;
        screen.settle();
        let date = language.date(echo::sidebar::date(&screen.app().entry(&id(1)).unwrap().clone()).unwrap());
        for (kind, name) in [("Markdown", "Созвон по редизайну.md"), ("Word", "Созвон по редизайну.docx")]
        {
            screen.click(export);
            screen.click(kind);
            screen.wait("the file", |app| !app.is_exporting());
            assert!(screen.shows(&format!("{saved}{name}")), "{language:?}: said in this language as well");
        }
        let markdown = std::fs::read_to_string(folder.join("Созвон по редизайну.md")).unwrap();
        assert!(
            markdown.starts_with(&format!("# Созвон по редизайну\n\n*{date} · {length} · Russian*\n\n")),
            "{markdown}"
        );
        assert!(
            markdown.contains(&format!("[01:58] **{me}:** Привет."))
                && markdown.contains(&format!("\n\n## {summary}\n\n"))
        );
        let word = echo_core::documents::read(&folder.join("Созвон по редизайну.docx")).unwrap();
        assert!(word.starts_with(&format!("Созвон по редизайну\n{date} · {length} · Russian\n{summary}\n")), "{word}");
        assert!(
            word.contains(&format!("\n{text}\n00:00\t")) && word.contains(&format!("01:58\t{me}: Привет.")),
            "{word}"
        );
    }
}

/// A disk that keeps everybody waiting: nothing is written before the test lets it. Only one test uses it.
static HELD: AtomicBool = AtomicBool::new(true);
/// Not for ever: a window that waited for the file on its own thread would hang the test, when it should fail it.
const HELD_AT_MOST: Duration = Duration::from_secs(60);

fn slow_disk(job: &echo::export::Job) -> anyhow::Result<()> {
    let start = Instant::now();
    while HELD.load(Ordering::Acquire) && start.elapsed() < HELD_AT_MOST {
        std::thread::sleep(Duration::from_millis(1));
    }
    echo::export::save(job)
}

/// A disk that needs a moment for every file.
fn late_disk(job: &echo::export::Job) -> anyhow::Result<()> {
    std::thread::sleep(Duration::from_millis(300));
    echo::export::save(job)
}

/// Closing Echo right after "Export" lost the file: the thread that wrote it ended with the program.
#[test]
fn closing_echo_finishes_the_file_that_is_being_written() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    let home = tempfile::tempdir().unwrap();
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    screen.app().exporter = late_disk;

    screen.click("Экспорт");
    screen.click("PDF");
    assert!(screen.app().is_exporting(), "the disk has not let go of the file yet");
    eframe::App::on_exit(screen.app());

    let files: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|file| file.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, ["Долгий созвон.pdf"], "the whole file and nothing else, no half-written copy next to it");
}

#[test]
fn the_window_goes_on_working_while_a_long_pdf_is_written() {
    let mut screen = Screen::new(true);
    long_call(&mut screen);
    let home = tempfile::tempdir().unwrap();
    let folder = folder_for_exports(&home);
    screen.save_into(&folder);
    screen.app().exporter = slow_disk;
    let file = folder.join("Долгий созвон.pdf");

    let start = Instant::now();
    screen.click("Экспорт");
    screen.click("PDF");
    // The disk has not let go of the file yet, and the window has drawn its next pictures already.
    assert!(start.elapsed() < HELD_AT_MOST, "the window waited for the file");
    assert!(screen.app().is_exporting() && !file.exists(), "the file is being written somewhere else");
    assert!(!screen.shows("Сохранено"), "nothing is promised before it is there");
    // Everything can be used meanwhile: the parts of the recording, its search, and the menu itself.
    screen.click("Итоги");
    assert_eq!(screen.app().tab, Tab::Summary);
    screen.click("Текст");
    screen.find("ежевика");
    assert!(screen.has("1 из 1") && is_in_view(&screen, "ежевика"));
    screen.click("Экспорт");
    assert_eq!(names(&offered(&screen)), KINDS);
    screen.press(Key::Escape);
    assert!(screen.app().is_exporting() && !file.exists(), "and all that while the file is on its way");

    HELD.store(false, Ordering::Release);
    screen.wait("the file", |app| !app.is_exporting());
    assert!(screen.shows("Сохранено: Долгий созвон.pdf"));
    let read = echo_core::documents::read(&file).unwrap();
    let text = read.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("00:00 Собеседники: Строка 0: говорим о планах на неделю."), "the first line");
    assert!(text.contains("59:54 Я: Строка 599: говорим о планах на неделю."), "and the last one, an hour later");
    assert!(text.contains("43:42 Я: Строка 437: здесь выросла ежевика."));
}
