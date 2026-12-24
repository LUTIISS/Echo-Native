//! The list of recordings on the left: picking several, moving, naming, tagging, filtering. Folders are made, named
//! and deleted in the project chooser at its head.

mod common;

use common::{Screen, id, projects, sum_up};
use echo::app::{Action, View};
use echo::sidebar::{DateFilter, SortField};
use egui::{Modifiers, Rect};

/// Every recording of the made-up library has room in the list.
fn with_a_long_list() -> Screen {
    Screen::new(true)
}

fn selected(screen: &mut Screen) -> Vec<String> {
    let picked = screen.app().sidebar.selected.clone();
    let app = screen.app();
    app.entries.iter().filter(|entry| picked.contains(&entry.id)).map(|entry| entry.file_name.clone()).collect()
}

#[test]
fn several_recordings_are_picked_and_deleted_together() {
    let mut screen = with_a_long_list();
    screen.click_with("Интервью с пользователем.m4a", Modifiers::COMMAND);
    assert_eq!(selected(&mut screen), ["Интервью с пользователем.m4a"]);
    assert_eq!(screen.app().view(), View::Records, "picking does not open");

    // Shift takes everything from the last click to this one.
    screen.click_with("Подкаст о типографике.mp3", Modifiers::SHIFT);
    let three = ["Интервью с пользователем.m4a", "Голосовая заметка.m4a", "Подкаст о типографике.mp3"];
    assert_eq!(selected(&mut screen), three);
    // While something is picked, a plain click picks as well, and a second one lets go.
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(selected(&mut screen).len(), 4);
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(selected(&mut screen), three);
    assert_eq!(screen.app().view(), View::Records);

    screen.click("Удалить");
    assert!(screen.shows("Удалить 3 транскрипции?"), "the question says how many");
    screen.click_last("Отмена");
    assert_eq!(screen.names().len(), 7, "backing out deletes nothing");
    assert_eq!(selected(&mut screen).len(), 3, "and the choice is still there");

    screen.click("Удалить");
    screen.click_last("Удалить");
    assert_eq!(screen.names().len(), 4);
    assert!(selected(&mut screen).is_empty());
    let library = screen.app().library.clone();
    for gone in [2, 3, 4] {
        assert!(library.entry(&id(gone)).is_err(), "{gone} is still on disk");
    }
    assert!(library.entry(&id(1)).is_ok());
}

#[test]
fn a_choice_can_be_given_up_and_a_deleted_recording_is_not_left_on_the_screen() {
    let mut screen = with_a_long_list();
    screen.click_with("Голосовая заметка.m4a", Modifiers::COMMAND);
    screen.click("Отмена");
    assert!(selected(&mut screen).is_empty());
    screen.click("Голосовая заметка.m4a");
    assert_eq!(screen.app().view(), View::Entry(id(3)), "a plain click opens again");

    // The open recording is deleted from its menu. Its text must not stay on the screen.
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Удалить");
    assert!(screen.shows("\"Голосовая заметка.m4a\" и связанные медиафайлы будут безвозвратно удалены"));
    screen.click_last("Удалить");
    assert_eq!(screen.app().view(), View::Records, "nothing is open any more");
    assert_eq!(screen.names().len(), 6);
}

#[test]
fn recordings_are_dragged_into_a_folder_one_or_many() {
    let mut screen = Screen::new(false);
    // Held over the project chooser, a recording opens it, and the folders are there to be dropped on.
    screen.drag_to_folder("Интервью с пользователем.m4a", "Учёба");
    assert_eq!(screen.app().entry(&id(2)).unwrap().folder_id, Some(id(903)));
    assert!(!screen.has("Учёба"), "the chooser has closed behind the recording");
    assert_eq!(screen.app().sidebar.folder, None, "and dropping is not choosing: the list shows what it showed");
    assert_eq!(screen.app().library.entry(&id(2)).unwrap().folder_id, Some(id(903)), "on disk too");

    // Whoever drags one of several picked recordings moves all of them.
    screen.click_with("Созвон по редизайну.m4a", Modifiers::COMMAND);
    screen.click("Голосовая заметка.m4a");
    screen.drag_to_folder("Голосовая заметка.m4a", "Учёба");
    for moved in [1, 3] {
        assert_eq!(screen.app().entry(&id(moved)).unwrap().folder_id, Some(id(903)), "{moved}");
    }
    assert!(selected(&mut screen).is_empty());

    // And out again, onto "all recordings".
    screen.drag_to_folder("Голосовая заметка.m4a", "Все записи");
    assert_eq!(screen.app().entry(&id(3)).unwrap().folder_id, None);

    // Let go beside every folder, a recording stays where it was, and the chooser closes all the same.
    let (from, chooser) = (screen.place_of("Голосовая заметка.m4a"), screen.place_of(common::CHOOSER));
    screen.harness.hover_at(from);
    screen.harness.drag_at(from);
    screen.harness.hover_at(from + (chooser - from) * 0.5);
    screen.harness.hover_at(chooser);
    screen.harness.run_steps(4);
    assert!(screen.has("Учёба"), "the chooser is open while the recording is held over it");
    let beside = egui::pos2(900.0, 500.0);
    screen.harness.hover_at(beside);
    screen.harness.drop_at(beside);
    screen.settle();
    assert!(!screen.has("Учёба") && screen.app().entry(&id(3)).unwrap().folder_id.is_none());
}

#[test]
fn a_folder_is_renamed_given_a_subfolder_and_deleted_without_losing_recordings() {
    let mut screen = Screen::new(true);
    // The commands of a folder are in the project chooser, behind the right button of the mouse.
    screen.folder_commands("Учёба");
    screen.click("Переименовать");
    screen.type_text("Курсы");
    screen.press(egui::Key::Enter);
    assert_eq!(screen.app().meta.folder(&id(903)).unwrap().name, "Курсы");
    assert_eq!(screen.app().library.metadata().folder(&id(903)).unwrap().name, "Курсы", "on disk too");
    assert!(screen.has("Курсы") && screen.has("Новая папка"), "the chooser is still open, with the new name in it");

    screen.right_click("Курсы");
    screen.click("Новая подпапка");
    screen.type_text("Дизайн");
    screen.press(egui::Key::Enter);
    let child = screen.app().meta.folders.iter().find(|folder| folder.name == "Дизайн").cloned().unwrap();
    assert_eq!(child.parent_id, Some(id(903)));
    assert!(screen.has("Дизайн"), "every folder is listed, so it can be seen at once");

    // The same commands are behind a button that appears when the pointer is over the folder.
    assert!(!screen.has("Действия с папкой"));
    let row = screen.place_of("Курсы");
    screen.harness.hover_at(row);
    screen.settle();
    screen.click("Действия с папкой");
    screen.click("Новая подпапка");
    screen.type_text("Типографика");
    screen.press(egui::Key::Enter);
    let second = screen.app().meta.folders.iter().find(|folder| folder.name == "Типографика").cloned().unwrap();
    assert_eq!(second.parent_id, Some(id(903)));
    // From the commands there is a way back to the folders.
    screen.right_click("Курсы");
    assert!(!screen.has("Работа") && screen.has("Проект и документы..."));
    screen.click("Назад");
    assert!(screen.has("Работа") && !screen.has("Проект и документы..."));

    // The user looks into the subfolder while its parent is deleted.
    screen.click("Дизайн");
    assert_eq!(screen.app().sidebar.folder, Some(child.id.clone()));
    assert!(!screen.has("Новая папка"), "a choice closes the chooser");
    screen.folder_commands("Курсы");
    screen.click("Удалить");
    assert!(screen.shows("все записи внутри будут перемещены в корень"));
    screen.click_last("Удалить");
    assert!(screen.app().meta.folder(&id(903)).is_none());
    assert_eq!(screen.app().sidebar.folder, None, "nobody is left looking into a folder that is gone");
    assert_eq!(screen.app().entry(&id(5)).unwrap().folder_id, None, "the lecture is still there");
    assert_eq!(screen.names().len(), 7);
}

#[test]
fn a_name_that_was_not_meant_changes_nothing() {
    let mut screen = Screen::new(true);
    screen.folder_commands("Учёба");
    screen.click("Переименовать");
    screen.type_text("Что-то другое");
    screen.press(egui::Key::Escape);
    assert_eq!(screen.app().meta.folder(&id(903)).unwrap().name, "Учёба");
    assert!(screen.has("Учёба") && screen.has("Новая папка"), "the key gave up the name, not the whole chooser");
    // Once more, and it closes the chooser.
    screen.press(egui::Key::Escape);
    assert!(!screen.has("Новая папка"));

    // A name of nothing but spaces is no name.
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Переименовать");
    screen.harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::A);
    screen.type_text("   ");
    screen.press(egui::Key::Enter);
    assert!(screen.names().contains(&"Голосовая заметка.m4a".to_owned()));

    screen.open_chooser();
    screen.click("Новая папка");
    screen.press(egui::Key::Enter);
    assert_eq!(screen.app().meta.folders.len(), 3, "an unnamed folder is not made");
    // A name that is being typed when the chooser is closed is not kept for the next time.
    screen.click("Новая папка");
    screen.type_text("Клиенты");
    screen.press(egui::Key::Escape);
    screen.press(egui::Key::Escape);
    screen.open_chooser();
    assert_eq!(screen.harness.query_all_by_role(egui::accesskit::Role::TextInput).count(), 2, "two searches, no name");
    assert_eq!(screen.app().meta.folders.len(), 3);
}

#[test]
fn tags_are_made_used_as_a_filter_and_removed_everywhere() {
    let mut screen = Screen::new(true);
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Теги");
    // The search field comes first, the field for a new tag is in the menu above it.
    screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    screen.settle();
    screen.type_text("срочно");
    screen.press(egui::Key::Enter);
    let tag = screen.app().meta.tags.iter().find(|tag| tag.name == "срочно").cloned().expect("the tag is made");
    assert!(screen.app().entry(&id(3)).unwrap().tag_ids.contains(&tag.id), "and set on the recording at once");
    assert!(tag.color.starts_with('#'));
    screen.press(egui::Key::Escape);

    screen.click("дизайн");
    assert_eq!(screen.listed(), ["Созвон по редизайну.m4a", "Интервью с пользователем.m4a"]);
    screen.click("дизайн");
    assert_eq!(screen.listed().len(), 7, "a second click shows everything again");

    screen.click("дизайн");
    screen.right_click("дизайн");
    screen.click("Удалить тег");
    assert!(screen.shows("Тег \"дизайн\" будет удалён из всех записей"));
    screen.click_last("Удалить");
    assert!(screen.app().meta.tags.iter().all(|tag| tag.name != "дизайн"));
    assert_eq!(screen.app().entry(&id(1)).unwrap().tag_ids, [id(801)]);
    assert_eq!(screen.listed().len(), 7, "the filter went with the tag");
}

use egui_kittest::kittest::{NodeT as _, Queryable as _};

#[test]
fn the_list_is_narrowed_by_day_by_words_and_put_in_order() {
    let mut screen = with_a_long_list();
    // The row of days is longer than its place. What is out of sight comes when it is asked for.
    let day = |screen: &mut Screen, label: &str| {
        screen.harness.get_by_label(label).scroll_to_me();
        screen.settle();
        screen.click(label);
    };
    day(&mut screen, "7д");
    assert_eq!(screen.app().sidebar.filter, DateFilter::Week);
    assert_eq!(screen.listed().len(), 4);
    assert!(!screen.has("Планёрка.wav"));
    day(&mut screen, "Все");
    assert_eq!(screen.app().sidebar.filter, DateFilter::All);

    let sort_by = |screen: &mut Screen, field: &str| {
        screen.click("Сортировка");
        screen.click(field);
    };
    sort_by(&mut screen, "Имя");
    assert_eq!((screen.app().sidebar.sort, screen.app().sidebar.descending), (SortField::Name, false));
    assert_eq!(screen.listed()[0], "Interview draft EN.webm");
    assert_eq!(screen.listed()[6], "Созвон по редизайну.m4a");
    // The same field once more turns the order around.
    sort_by(&mut screen, "Имя");
    assert_eq!(screen.listed()[0], "Созвон по редизайну.m4a");
    sort_by(&mut screen, "Дата");
    assert!(screen.app().sidebar.descending, "by date the newest comes first");
    assert_eq!(screen.listed()[0], "Созвон по редизайну.m4a");

    screen.harness.get_by_role(egui::accesskit::Role::TextInput).focus();
    screen.settle();
    screen.type_text("ИНТЕР");
    assert_eq!(screen.listed(), ["Интервью с пользователем.m4a"], "capital letters do not matter");
    screen.click("Очистить поиск");
    assert_eq!(screen.listed().len(), 7);

    // Inside a folder only its own recordings are searched.
    screen.choose("Учёба");
    assert_eq!(screen.listed(), ["Лекция. Сетки и ритм.mov"]);
    screen.harness.get_by_role(egui::accesskit::Role::TextInput).focus();
    screen.settle();
    screen.type_text("интер");
    assert_eq!(screen.listed(), [""; 0], "the interview is in another folder");
    screen.click("Очистить поиск");
    screen.choose("Все записи");
    assert_eq!(screen.listed().len(), 7);
}

#[test]
fn the_text_of_a_recording_goes_to_the_clipboard_with_its_speakers() {
    let mut screen = Screen::new(true);
    let copied = screen.copied_after(|screen| screen.app().act(Action::Copy(id(1)))).expect("something is copied");
    let entry = screen.app().entry(&id(1)).unwrap().clone();
    assert!(copied.contains(entry.segments[0].text.trim()));
    assert!(copied.contains("Я:") || copied.contains("Собеседники:"), "a call says who spoke:\n{copied}");
    // A recording that is gone copies nothing and breaks nothing.
    assert_eq!(screen.copied_after(|screen| screen.app().act(Action::Copy("no such recording".into()))), None);
}

/// The row of days is longer than its place in every language. Whatever is out of sight has to be within reach.
#[test]
fn every_filter_can_be_reached_in_every_language() {
    for (language, code, _) in echo::i18n::Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        screen.settle();
        let t = screen.app().t();
        let chips = [
            (&t.filter_today, DateFilter::Today),
            (&t.filter_yesterday, DateFilter::Yesterday),
            (&t.filter7d, DateFilter::Week),
            (&t.filter30d, DateFilter::Month),
            (&t.filter_all, DateFilter::All),
        ];
        for (label, filter) in chips {
            screen.harness.get_by_label(label).scroll_to_me();
            screen.settle();
            screen.click(label);
            assert_eq!(screen.app().sidebar.filter, filter, "{code}: {label}");
        }
    }
}

/// Four tags are already more than the row can show. A scroll bar across them once took every click.
#[test]
fn tags_can_be_clicked_however_many_there_are() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    for name in ["срочно", "клиенты", "исследование", "архив", "личное"] {
        library.create_tag(name, "#22c55e").unwrap();
    }
    screen.act(Action::OpenLibrary);
    let chip = screen.harness.get_by_label("дизайн").rect();
    for y in [chip.top() + 2.0, chip.center().y, chip.bottom() - 2.0] {
        let at = egui::pos2(chip.center().x, y);
        screen.harness.hover_at(at);
        screen.harness.drag_at(at);
        screen.harness.drop_at(at);
        screen.settle();
        assert_eq!(screen.app().sidebar.tag, Some(id(802)), "a click {} points below its upper edge", y - chip.top());
        screen.app().sidebar.tag = None;
    }
    // The last one is far outside. It comes into view when it is asked for.
    screen.harness.get_by_label("личное").scroll_to_me();
    screen.settle();
    screen.click("личное");
    let last = screen.app().meta.tags.last().unwrap().id.clone();
    assert_eq!(screen.app().sidebar.tag, Some(last));
}

// The memory of a project

/// What a recording says at the end of its second line when its project remembers it.
const MARK: &str = "в памяти";
const SWITCH: &str = "В памяти проекта";

/// The recordings on the screen, by their names.
fn rows(screen: &Screen) -> Vec<(String, Rect)> {
    let rows = screen.harness.query_all_by_role(egui::accesskit::Role::ListBoxOption);
    rows.map(|row| (row.accesskit_node().label().unwrap_or_default(), row.rect())).collect()
}

/// The recordings that say that their project remembers them, from the top, each with the place of its mark.
fn marked(screen: &Screen) -> Vec<(String, Rect)> {
    let rows = rows(screen);
    let row_of = |mark: Rect| {
        let row = rows.iter().find(|(_, row)| row.contains_rect(mark));
        row.unwrap_or_else(|| panic!("a mark at {mark:?} belongs to no recording")).0.clone()
    };
    let mut marked: Vec<_> =
        screen.harness.query_all_by_label(MARK).map(|mark| (row_of(mark.rect()), mark.rect())).collect();
    marked.sort_by(|one, other| one.1.top().total_cmp(&other.1.top()));
    marked
}

fn remembered(screen: &Screen) -> Vec<String> {
    marked(screen).into_iter().map(|(name, _)| name).collect()
}

#[test]
fn the_list_says_which_recordings_are_remembered() {
    let mut screen = with_a_long_list();
    assert_eq!(rows(&screen).len(), 7, "every recording can be seen");
    assert_eq!(remembered(&screen), [""; 0], "nobody has summed anything up, so there is nothing to remember");

    // No folder is a project. Each folder remembers its own recordings, and the interview lies in none.
    sum_up(&mut screen, &[1, 2, 5]);
    assert_eq!(remembered(&screen), ["Созвон по редизайну.m4a", "Лекция. Сетки и ритм.mov"]);
    assert!(rows(&screen).iter().any(|(name, _)| name == "Интервью с пользователем.m4a"), "it is there, unmarked");
    sum_up(&mut screen, &[6]);
    let three = ["Созвон по редизайну.m4a", "Лекция. Сетки и ритм.mov", "Планёрка.wav"];
    assert_eq!(remembered(&screen), three, "a summary gives something to remember");

    // Taken out with the switch of the open recording, it stops saying so at once. The others go on.
    screen.click("Планёрка.wav");
    screen.click(SWITCH);
    assert_eq!(remembered(&screen), three[..2]);
    screen.click(SWITCH);
    assert_eq!(remembered(&screen), three);

    // "Работа" becomes a project. That changes who remembers the two recordings inside it, not whether.
    projects(&mut screen, &[901]);
    assert_eq!(remembered(&screen), three);
    // Moved out of every folder, the lecture is in nobody's memory. Back in a folder, it is in again.
    screen.act(Action::Move(vec![id(5)], None));
    assert_eq!(remembered(&screen), ["Созвон по редизайну.m4a", "Планёрка.wav"]);
    screen.act(Action::Move(vec![id(5)], Some(id(903))));
    assert_eq!(remembered(&screen), three);
}

/// "31 мин 32 с · 22.12.2026" fills the second line of the narrowest list. The words of the mark would cut the date.
#[test]
fn in_a_narrow_list_a_sign_stands_for_the_words_and_the_date_keeps_its_place() {
    let mut screen = with_a_long_list();
    projects(&mut screen, &[901]);
    sum_up(&mut screen, &[1]);
    let row = screen.harness.get_by_label("Созвон по редизайну.m4a").rect();
    let [(name, sign)] = &marked(&screen)[..] else { panic!("one recording is remembered") };
    assert_eq!(name, "Созвон по редизайну.m4a");
    assert!(sign.width() < 30.0, "a sign, not the words: {sign:?}");
    assert!(sign.right() <= row.right() - 12.0, "inside the line: {sign:?} in {row:?}");
    let with_the_sign = screen.picture();
    assert!(with_the_sign.dots(sign.shrink2(egui::vec2(0.0, 3.0)), common::is(0x999999)) > 10, "and it is drawn");

    // Without the mark the line looks the same up to where the sign began: the date was neither moved nor cut.
    screen.act(Action::Remember(id(1), false));
    assert_eq!(remembered(&screen), [""; 0]);
    let without = screen.picture();
    let date = Rect::from_min_max(egui::pos2(row.left() + 58.0, sign.top()), egui::pos2(sign.left(), sign.bottom()));
    assert!(date.width() > 130.0 && with_the_sign.is_same(&without, date), "{date:?}");
    assert_eq!(without.dots(*sign, |color| !common::is(0x111111)(color)), 0, "and nothing is left of the sign");
    screen.act(Action::Remember(id(1), true));

    // The sign is called what the words say, also for the pointer that rests on it.
    assert_eq!(screen.harness.query_all_by_label(MARK).count(), 1);
    screen.harness.hover_at(sign.center());
    screen.settle();
    assert_eq!(screen.harness.query_all_by_label(MARK).count(), 2, "the sign and its tooltip");
    // A click on it is a click on the recording, as anywhere else in its row.
    screen.harness.get_all_by_label(MARK).find(|mark| mark.rect() == *sign).expect("the sign is where it was").click();
    screen.settle();
    assert_eq!(screen.app().view(), View::Entry(id(1)));

    // A wider list has room for the words. The edge between the list and the recording can be moved.
    assert_eq!(row.width(), 244.0, "the list begins as narrow as it gets");
    let edge = |row: Rect| egui::pos2(row.right() + 2.0, 300.0);
    screen.pull(edge(row), edge(row) + egui::vec2(80.0, 0.0));
    let wide = screen.harness.get_by_label("Созвон по редизайну.m4a").rect();
    assert_eq!((wide.left(), wide.width()), (row.left(), 300.0), "the list is as wide as it gets");
    let [(_, words)] = &marked(&screen)[..] else { panic!("one recording is remembered") };
    assert!(words.width() > 50.0 && words.right() <= wide.right() - 12.0, "the words, inside the line: {words:?}");
    // And while several recordings are picked, each line gives room to a box: then the date comes first.
    screen.pull(edge(wide), edge(wide) - egui::vec2(100.0, 0.0));
    assert_eq!(screen.harness.get_by_label("Созвон по редизайну.m4a").rect().width(), 244.0);
    screen.click_with("Голосовая заметка.m4a", Modifiers::COMMAND);
    assert_eq!(remembered(&screen), [""; 0], "rather no mark than a date that is cut");
    screen.click("Отмена");
    assert_eq!(remembered(&screen), ["Созвон по редизайну.m4a"]);
}

/// What a recording says about the memory is its own, and it takes it along.
#[test]
fn a_recording_moved_to_another_project_is_remembered_there_if_it_was_remembered_before() {
    let mut screen = Screen::new(true);
    projects(&mut screen, &[901, 903]);
    sum_up(&mut screen, &[1, 6]);
    screen.act(Action::Remember(id(6), false));
    let switch = |screen: &Screen| {
        let switch = screen.harness.query_by_label(SWITCH)?.accesskit_node();
        Some((switch.toggled() == Some(egui::accesskit::Toggled::True), switch.description().unwrap_or_default()))
    };
    let in_memory = |screen: &mut Screen, entry: u32| screen.app().library.entry(&id(entry)).unwrap().in_project_memory;

    // The call is in the memory of "Работа". Dragged to "Учёба", it is in the memory of that project.
    screen.click("Созвон по редизайну.m4a");
    assert!(switch(&screen).is_some_and(|(on, meaning)| on && meaning.ends_with("проекта «Работа».")));
    screen.drag_to_folder("Созвон по редизайну.m4a", "Учёба");
    assert_eq!(screen.app().entry(&id(1)).unwrap().folder_id, Some(id(903)));
    assert!(
        switch(&screen).is_some_and(|(on, meaning)| on && meaning.ends_with("проекта «Учёба».")),
        "{:?}",
        switch(&screen)
    );
    assert!(in_memory(&mut screen, 1) && remembered(&screen).contains(&"Созвон по редизайну.m4a".to_owned()));

    // The other one was taken out. Moved the way its menu moves it, it is out in the new project as well.
    screen.act(Action::Show(View::Entry(id(6))));
    screen.act(Action::Move(vec![id(6)], Some(id(903))));
    assert_eq!(screen.app().entry(&id(6)).unwrap().folder_id, Some(id(903)));
    assert!(
        switch(&screen).is_some_and(|(on, meaning)| !on && meaning.ends_with("проекта «Учёба».")),
        "{:?}",
        switch(&screen)
    );
    assert!(!in_memory(&mut screen, 6));

    // A folder that is no project keeps a memory of its own: the switch is there, and it names the folder.
    screen.act(Action::CreateFolder { parent: None, name: "Разное".into() });
    let plain = screen.app().meta.folders.iter().find(|folder| folder.name == "Разное").unwrap().id.clone();
    screen.act(Action::Move(vec![id(1), id(6)], Some(plain)));
    assert!(
        switch(&screen).is_some_and(|(on, meaning)| !on && meaning.ends_with("папки «Разное».")),
        "{:?}",
        switch(&screen)
    );
    assert!(remembered(&screen).contains(&"Созвон по редизайну.m4a".to_owned()), "the other one is in, there too");

    // Outside every folder there is no switch and no mark. The recordings keep their answers for later.
    screen.act(Action::Move(vec![id(1), id(6)], None));
    assert!(switch(&screen).is_none() && remembered(&screen).is_empty());
    assert!(in_memory(&mut screen, 1) && !in_memory(&mut screen, 6));
    screen.act(Action::Move(vec![id(1), id(6)], Some(id(901))));
    assert!(switch(&screen).is_some_and(|(on, meaning)| !on && meaning.ends_with("проекта «Работа».")));
    screen.act(Action::Show(View::Entry(id(1))));
    assert!(switch(&screen).is_some_and(|(on, _)| on));
}

/// Something has gone wrong on disk. The user is told, and the list is still what it was.
#[test]
fn a_change_that_cannot_be_made_is_reported_and_harms_nothing() {
    let mut screen = Screen::new(true);
    screen.act(Action::Rename("a recording that is gone".into(), "Новое имя".into()));
    assert!(screen.shows("a recording that is gone") || screen.shows("cannot"), "the reason is on the screen");
    assert_eq!(screen.names().len(), 7);
    screen.act(Action::Move(vec![id(3), "another one that is gone".into()], Some(id(903))));
    assert_eq!(screen.app().entry(&id(3)).unwrap().folder_id, Some(id(903)), "what could be done is done");
    assert_eq!(screen.names().len(), 7);
}

#[test]
fn the_list_makes_room_with_a_key_and_comes_back_with_it() {
    let mut screen = Screen::new(true);
    let toggle = |screen: &mut Screen| {
        screen.harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::Backslash);
        screen.settle();
    };
    toggle(&mut screen);
    assert!(screen.app().sidebar.collapsed);
    assert!(!screen.has("Голосовая заметка.m4a") && screen.has("Показать панель"));
    toggle(&mut screen);
    assert!(!screen.app().sidebar.collapsed && screen.has("Голосовая заметка.m4a"));
}

/// A Mac stores "й" in file names as "и" and a sign after it. Such a name looks the same and has to be found.
#[test]
fn a_search_finds_a_name_however_its_letters_are_stored() {
    let mut screen = Screen::new(true);
    let apart = |text: &str| text.replace('й', "и\u{306}");
    // Written by an earlier version of Echo, with the name as the Finder gave it.
    let file = screen.app().library.root().join(".echo").join(format!("{}.json", id(3)));
    let stored = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, stored.replace("Голосовая заметка", &apart("Сергей о планах"))).unwrap();
    screen.act(Action::OpenLibrary);
    assert!(screen.has("Сергей о планах.m4a"), "it is shown with whole letters");

    for typed in ["сергей", "СЕРГЕЙ", &apart("сергей")] {
        screen.app().sidebar.search = typed.to_owned();
        screen.settle();
        assert_eq!(screen.listed(), ["Сергей о планах.m4a"], "{typed:?}");
    }
}
