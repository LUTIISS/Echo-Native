//! Making a folder and connecting a folder with documents, in the project chooser at the head of the list. Both are
//! done in one go, and what was made is seen at once: a name is never lost without a word, and nobody has to know
//! that a project is a folder of Echo first and documents second.

mod common;

use std::path::Path;

use common::{CHOOSER, Screen, id};
use echo::app::Action;
use echo_core::model::Folder;
use egui::Key;
use egui_kittest::kittest::Queryable as _;

const CONNECT: &str = "Подключить папку с документами…";

/// The folder of the library with this name, as the window knows it.
fn folder(screen: &mut Screen, name: &str) -> Option<Folder> {
    screen.app().meta.folders.iter().find(|folder| folder.name == name).cloned()
}

/// The same folder as the library has it on disk, once the window has had it written.
fn written(screen: &mut Screen, name: &str) -> Folder {
    let name = name.to_owned();
    let on_disk =
        |screen: &mut Screen| screen.app().library.metadata().folders.into_iter().find(|folder| folder.name == name);
    screen.wait_for("the folder on disk", |screen| on_disk(screen).is_some());
    on_disk(screen).unwrap()
}

fn chosen(screen: &mut Screen) -> Option<String> {
    screen.app().sidebar.folder.clone()
}

/// A folder with two notes that can be read, and with what a program for notes keeps beside them.
fn notes(home: &Path, name: &str) -> std::path::PathBuf {
    let folder = home.join(name);
    std::fs::create_dir_all(folder.join(".obsidian")).unwrap();
    std::fs::write(folder.join("План.md"), "Прототип: 12 рабочих дней").unwrap();
    std::fs::write(folder.join("Бриф.txt"), "Заказчик: Марина").unwrap();
    std::fs::write(folder.join(".obsidian/app.json"), "{}").unwrap();
    folder
}

/// How many documents of its folders the open window of a project has read.
fn read(screen: &mut Screen) -> usize {
    screen.wait("the documents", |app| app.project_window.as_ref().is_some_and(|window| window.project.is_some()));
    screen.app().project_window.as_ref().unwrap().project.as_ref().unwrap().readable().count()
}

#[test]
fn a_new_folder_is_chosen_at_once_and_is_in_sight_in_a_long_list() {
    let mut screen = Screen::new(true);
    // A library of many folders: more than the open list shows without scrolling.
    for number in 1..=14 {
        screen.act(Action::CreateFolder { parent: None, name: format!("Клиент {number}") });
    }
    screen.act(Action::Choose(None));
    assert_eq!(chosen(&mut screen), None);

    screen.open_chooser();
    screen.click("Новая папка");
    screen.type_text("Партнёры");
    screen.press(Key::Enter);
    // It is there at once, before the library has written it, and it is the one that is looked at.
    let made = folder(&mut screen, "Партнёры").expect("the folder is made");
    assert_eq!(chosen(&mut screen), Some(made.id.clone()));
    assert!(screen.has("Новая папка"), "the list is still open");
    // The newest folder is the last of the list. The list has moved to it: it lies between the head of the folders
    // and the commands at the foot, where it can be seen.
    let place = |screen: &Screen, label: &str| screen.harness.get_by_label(label).rect();
    let (row, head, foot) = (place(&screen, "Партнёры"), place(&screen, "Папки"), place(&screen, "Новая папка"));
    assert!(head.bottom() <= row.top() && row.bottom() <= foot.top(), "{head:?} {row:?} {foot:?}");
    // And on disk, with a directory of its own.
    let on_disk = written(&mut screen, "Партнёры");
    assert_eq!(on_disk.id, made.id);
    assert!(screen.app().library.root().join("Партнёры").is_dir());

    // A folder inside another one is chosen in the same way.
    screen.press(Key::Escape);
    screen.folder_commands("Партнёры");
    screen.click("Новая подпапка");
    screen.type_text("Договоры");
    screen.press(Key::Enter);
    let inside = folder(&mut screen, "Договоры").expect("the folder inside");
    assert_eq!((inside.parent_id.clone(), chosen(&mut screen)), (Some(made.id), Some(inside.id)));
}

#[test]
fn a_name_is_taken_by_the_sign_next_to_it_and_by_a_click_beside_the_list_and_given_up_by_escape() {
    let mut screen = Screen::new(true);
    let folders = |screen: &mut Screen| screen.app().meta.folders.len();
    assert_eq!(folders(&mut screen), 3);

    // Whoever works with the mouse looks for something to click: the sign at the end of the field.
    screen.open_chooser();
    screen.click("Новая папка");
    screen.type_text("Клиенты");
    screen.click("Готово");
    assert!(folder(&mut screen, "Клиенты").is_some(), "the sign takes the name");
    assert!(screen.has("Новая папка"), "and the list stays open");
    written(&mut screen, "Клиенты");

    // A click beside the list closes it. The name that was being typed is meant, as in every field of this kind.
    screen.click("Новая папка");
    screen.type_text("Партнёры");
    screen.click("Записи");
    assert!(!screen.has("Новая папка"), "the list is closed");
    let made = folder(&mut screen, "Партнёры").expect("the name was taken");
    assert_eq!(chosen(&mut screen), Some(made.id));
    written(&mut screen, "Партнёры");

    // Escape gives the name up, and only the name: the list stays.
    screen.open_chooser();
    screen.click("Новая папка");
    screen.type_text("Черновик");
    screen.press(Key::Escape);
    assert!(screen.has("Новая папка") && folder(&mut screen, "Черновик").is_none());
    // A name of nothing is no name, whichever way it is taken.
    screen.click("Новая папка");
    screen.click("Готово");
    screen.click("Новая папка");
    screen.click("Записи");
    assert_eq!(folders(&mut screen), 5);

    // A folder is renamed in the same field, with the same sign.
    screen.folder_commands("Клиенты");
    screen.click("Переименовать");
    screen.type_text("Заказчики");
    screen.click("Готово");
    assert!(folder(&mut screen, "Заказчики").is_some() && folder(&mut screen, "Клиенты").is_none());
}

#[test]
fn a_folder_with_documents_on_the_disk_becomes_a_project_in_one_go() {
    let home = tempfile::tempdir().unwrap();
    let vault = notes(home.path(), "Заметки по работе");
    let mut screen = Screen::new(true);
    assert_eq!(chosen(&mut screen), None, "all recordings are chosen, as after a first start");

    // The user backs out of the dialog of the system: nothing is made and nothing opens.
    screen.open_chooser();
    screen.click(CONNECT);
    assert!(screen.app().project_window.is_none() && screen.app().meta.folders.len() == 3);

    // The user picks the folder. A project with its name is there, chosen, and its window shows what was found.
    screen.picks(&[&vault]);
    screen.open_chooser();
    screen.click(CONNECT);
    let project = folder(&mut screen, "Заметки по работе").expect("a project with the name of the folder");
    assert_eq!(chosen(&mut screen), Some(project.id.clone()));
    let open = |screen: &mut Screen| screen.app().project_window.as_ref().map(|window| window.folder.id.clone());
    assert_eq!(open(&mut screen), Some(project.id.clone()));
    assert!(screen.has("Добавить файлы") && screen.has("Добавить папку"), "more can be added there");
    assert_eq!(read(&mut screen), 2, "both notes are read, and what the program for notes keeps is left out");
    // Connected means connected: it is on disk before the window is closed.
    let on_disk = written(&mut screen, "Заметки по работе");
    screen.wait_for("the documents on disk", |screen| {
        screen
            .app()
            .library
            .metadata()
            .folder(&project.id)
            .is_some_and(|folder| folder.documents == std::slice::from_ref(&vault))
    });
    assert_eq!(on_disk.id, project.id);
    // A few words about the project are added in the same window.
    screen.app().project_window.as_mut().unwrap().folder.about = "Редизайн карточки товара".into();
    screen.click("Готово");
    assert_eq!(open(&mut screen), None);
    let known = screen.app().meta.folder(&project.id).cloned().unwrap();
    assert_eq!(
        (known.about.as_str(), known.documents.as_slice()),
        ("Редизайн карточки товара", std::slice::from_ref(&vault))
    );
    screen.open_chooser();
    assert!(screen.said_of("Заметки по работе").starts_with("2 документа"), "{}", screen.said_of("Заметки по работе"));
    screen.press(Key::Escape);

    // The same folder once more, with all recordings chosen: no second project, the one that has it opens.
    screen.act(Action::Choose(None));
    screen.open_chooser();
    screen.click(CONNECT);
    assert_eq!(screen.app().meta.folders.len(), 4);
    assert_eq!((chosen(&mut screen), open(&mut screen)), (Some(project.id.clone()), Some(project.id.clone())));
    screen.click("Готово");

    // With a folder of Echo chosen, the documents go to that folder, and no new one is made.
    let more = notes(home.path(), "Курс по сеткам");
    screen.picks(&[&more]);
    screen.choose("Учёба");
    screen.open_chooser();
    screen.click(CONNECT);
    assert_eq!(screen.app().meta.folders.len(), 4);
    assert_eq!((chosen(&mut screen), open(&mut screen)), (Some(id(903)), Some(id(903))));
    assert_eq!(read(&mut screen), 2);
    screen.click("Готово");
    assert_eq!(screen.app().meta.folder(&id(903)).unwrap().documents, std::slice::from_ref(&more));
    assert!(screen.app().meta.folder(&id(903)).unwrap().is_project());

    // The button "Добавить папку" of the window asks the same dialog.
    screen.picks(&[&vault]);
    screen.folder_commands("Учёба");
    screen.click("Проект и документы...");
    screen.click("Добавить папку");
    assert_eq!(screen.app().project_window.as_ref().unwrap().folder.documents, [more, vault]);
    assert_eq!(read(&mut screen), 4);
    screen.click("Готово");
    assert!(screen.has(CHOOSER));
}

/// What the field for the name of a folder looks like, with the sign that takes the name.
#[test]
fn the_field_for_the_name_of_a_new_folder_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let mut screen = Screen::new(dark);
        screen.open_chooser();
        screen.click("Новая папка");
        screen.type_text("Клиенты");
        assert!(screen.has("Готово"), "the sign is there to be clicked");
        screen.save(&format!("chooser-new-folder-{theme}"));
    }
}
