//! The list of recordings on the left: picking several, moving, naming, tagging, filtering.

mod common;

use common::{Screen, id};
use echo::app::{Action, View};
use echo::sidebar::{DateFilter, SortField};
use egui::Modifiers;

/// The folders take half of the list's room. Without them more recordings can be seen at once.
fn with_a_long_list() -> Screen {
    let mut screen = Screen::new(true);
    screen.click("Папки");
    screen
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
    assert_eq!(screen.app().view, View::Drop, "picking does not open");

    // Shift takes everything from the last click to this one.
    screen.click_with("Подкаст о типографике.mp3", Modifiers::SHIFT);
    let three = ["Интервью с пользователем.m4a", "Голосовая заметка.m4a", "Подкаст о типографике.mp3"];
    assert_eq!(selected(&mut screen), three);
    // While something is picked, a plain click picks as well, and a second one lets go.
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(selected(&mut screen).len(), 4);
    screen.click("Созвон по редизайну.m4a");
    assert_eq!(selected(&mut screen), three);
    assert_eq!(screen.app().view, View::Drop);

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
    assert_eq!(screen.app().view, View::Entry(id(3)), "a plain click opens again");

    // The open recording is deleted from its menu. Its text must not stay on the screen.
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Удалить");
    assert!(screen.shows("\"Голосовая заметка.m4a\" и связанные медиафайлы будут безвозвратно удалены"));
    screen.click_last("Удалить");
    assert_eq!(screen.app().view, View::Drop);
    assert_eq!(screen.names().len(), 6);
}

#[test]
fn recordings_are_dragged_into_a_folder_one_or_many() {
    let mut screen = Screen::new(false);
    screen.drag("Интервью с пользователем.m4a", "Учёба");
    assert_eq!(screen.app().entry(&id(2)).unwrap().folder_id, Some(id(903)));
    assert_eq!(screen.app().library.entry(&id(2)).unwrap().folder_id, Some(id(903)), "on disk too");

    // Whoever drags one of several picked recordings moves all of them.
    screen.click_with("Созвон по редизайну.m4a", Modifiers::COMMAND);
    screen.click("Голосовая заметка.m4a");
    screen.drag("Голосовая заметка.m4a", "Учёба");
    for moved in [1, 3] {
        assert_eq!(screen.app().entry(&id(moved)).unwrap().folder_id, Some(id(903)), "{moved}");
    }
    assert!(selected(&mut screen).is_empty());

    // And out again, onto "all recordings".
    screen.drag("Голосовая заметка.m4a", "Все записи");
    assert_eq!(screen.app().entry(&id(3)).unwrap().folder_id, None);
}

#[test]
fn a_folder_is_renamed_given_a_subfolder_and_deleted_without_losing_recordings() {
    let mut screen = Screen::new(true);
    screen.right_click("Учёба");
    screen.click("Переименовать");
    screen.type_text("Курсы");
    screen.press(egui::Key::Enter);
    assert_eq!(screen.app().meta.folder(&id(903)).unwrap().name, "Курсы");
    assert_eq!(screen.app().library.metadata().folder(&id(903)).unwrap().name, "Курсы", "on disk too");

    screen.right_click("Курсы");
    // The menu comes first. The same command is a small button in the row under the pointer.
    screen.click_first("Новая подпапка");
    screen.type_text("Дизайн");
    screen.press(egui::Key::Enter);
    let child = screen.app().meta.folders.iter().find(|folder| folder.name == "Дизайн").cloned().unwrap();
    assert_eq!(child.parent_id, Some(id(903)));
    assert!(screen.has("Дизайн"), "its parent is open, so it can be seen at once");

    // That button appears when the pointer is over the folder.
    let row = screen.place_of("Курсы");
    screen.harness.hover_at(row);
    screen.settle();
    screen.click("Новая подпапка");
    screen.type_text("Типографика");
    screen.press(egui::Key::Enter);
    let second = screen.app().meta.folders.iter().find(|folder| folder.name == "Типографика").cloned().unwrap();
    assert_eq!(second.parent_id, Some(id(903)));

    // The user looks into the subfolder while its parent is deleted.
    screen.click("Дизайн");
    assert_eq!(screen.app().sidebar.folder, Some(child.id.clone()));
    screen.right_click("Курсы");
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
    screen.right_click("Учёба");
    screen.click("Переименовать");
    screen.type_text("Что-то другое");
    screen.press(egui::Key::Escape);
    assert_eq!(screen.app().meta.folder(&id(903)).unwrap().name, "Учёба");

    // A name of nothing but spaces is no name.
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Переименовать");
    screen.harness.key_press_modifiers(Modifiers::COMMAND, egui::Key::A);
    screen.type_text("   ");
    screen.press(egui::Key::Enter);
    assert!(screen.names().contains(&"Голосовая заметка.m4a".to_owned()));

    screen.click("Новая папка");
    screen.press(egui::Key::Enter);
    assert_eq!(screen.app().meta.folders.len(), 3, "an unnamed folder is not made");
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

use egui_kittest::kittest::Queryable as _;

#[test]
fn the_list_is_narrowed_by_day_by_words_and_put_in_order() {
    let mut screen = with_a_long_list();
    screen.click("7д");
    assert_eq!(screen.app().sidebar.filter, DateFilter::Week);
    assert_eq!(screen.listed().len(), 4);
    assert!(!screen.has("Планёрка.wav"));
    screen.click("Все");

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
    screen.click("Папки");
    screen.click("Учёба");
    assert_eq!(screen.listed(), ["Лекция. Сетки и ритм.mov"]);
    screen.click("Все записи");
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
