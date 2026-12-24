//! Made-up recordings for the overview: files and calls of any day and length, and a whole season of work with two
//! projects and summaries that leave tasks open. They are added to the made-up library of the desk, whose "today" is
//! the 22nd of December 2026.
#![allow(dead_code, reason = "every test file uses its own part")]

use echo::app::{Access, Action, View};
use echo_core::model::EntryKind;
use echo_core::{Entry, Segment, Speaker, Summary};
use jiff::tz::TimeZone;

use crate::common::{Screen, id};

/// Where the desk of these tests stands: three hours ahead of the time that is written into the library, like
/// Moscow. The days of the overview are days of that place, whatever the computer that runs the tests says.
pub fn moscow() -> TimeZone {
    TimeZone::fixed(jiff::tz::offset(3))
}

/// Opens the overview, somewhere in Moscow, and waits for its numbers.
pub fn overview(screen: &mut Screen) {
    screen.app().overview.zone = Some(moscow());
    screen.click("Обзор");
    counted(screen);
}

/// Waits until the numbers on the screen are those of the library as it is now. A library that was changed behind
/// the back of the window is read again on another thread first, and counted on another one after that. Until
/// both are done the overview shows no numbers and no switch for the period, and a slow computer takes its time.
pub fn counted(screen: &mut Screen) {
    screen.settle();
    screen.wait("the numbers of the overview", |app| app.access == Access::Open && app.overview.has_counted());
}

/// Has the window read the library again, and waits until its screens are back: the library is open, and if the
/// overview is what is looked at, its numbers are counted.
fn read_again(screen: &mut Screen) {
    screen.act(Action::OpenLibrary);
    screen.wait("the library", |app| app.access == Access::Open);
    if screen.app().view() == View::Overview {
        counted(screen);
    }
}

fn line(number: u32, speaker: Option<Speaker>, from: f64, seconds: f64, text: &str) -> Segment {
    Segment { id: format!("{number} {from}"), start_time: from, end_time: from + seconds, text: text.into(), speaker }
}

/// A file of so many seconds with this name, made at this moment. It has a few words and no sides.
pub fn file(number: u32, name: &str, created: &str, seconds: f64) -> Entry {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let json = serde_json::json!({
        "id": id(number), "fileName": name, "fileExtension": ending, "createdAt": created,
        "detectedLanguage": "Russian", "audioDuration": seconds, "transcriptionDuration": seconds / 14.6,
        "wordCount": 4, "characterCount": 19,
    });
    let entry: Entry = serde_json::from_value(json).unwrap();
    Entry { segments: vec![line(number, None, 0.0, 4.0, "Запись идёт, начинаем.")], ..entry }
}

/// A call that Echo has recorded, in which `mine` of every hundred seconds of talk were mine.
pub fn call(number: u32, name: &str, created: &str, seconds: f64, mine: f64) -> Entry {
    let segments = vec![
        line(number, Some(Speaker::Others), 0.0, 100.0 - mine, "Давайте начнём."),
        line(number, Some(Speaker::Me), 100.0, mine, "Давайте. Я подготовил два варианта."),
    ];
    Entry { kind: Some(EntryKind::Meeting), segments, ..file(number, name, created, seconds) }
}

/// The same recording in a folder of the library.
pub fn in_folder(entry: Entry, folder: &str) -> Entry {
    Entry { folder_id: Some(folder.into()), ..entry }
}

/// The same recording with the summary that a model would have written.
pub fn with_notes(entry: Entry, text: &str) -> Entry {
    Entry { summary: Some(notes(text)), ..entry }
}

fn notes(text: &str) -> Summary {
    Summary { text: text.into(), model: "Claude Opus".into(), created_at: "2026-12-22T17:05:00Z".into() }
}

/// Puts recordings into the library behind the back of the window, and has the window read it again.
pub fn add(screen: &mut Screen, entries: impl IntoIterator<Item = Entry>) {
    let library = screen.app().library.clone();
    for entry in entries {
        library.add(&entry).unwrap();
    }
    read_again(screen);
}

/// Gives a recording that is in the library a summary.
pub fn sum_up(screen: &mut Screen, number: u32, text: &str) {
    screen.app().library.set_summary(&id(number), notes(text)).unwrap();
    read_again(screen);
}

/// What a model wrote about the first call of the made-up library: one task is done, and two are open.
pub const NOTES: &str = "## Кратко
Обсудили редизайн карточки товара. В релиз берём первый вариант.

## Задачи
- [x] Я готовлю макеты и **список вопросов** для теста к четвергу. [17:44]
- [ ] Поправить два оттенка серых подписей. [21:41]
- [ ] Заложить неделю на разработку. [23:39]";

/// A season of work: the folder "Работа" and a second project, calls on many days of the last month, recordings
/// of the months before it, and five summaries with tasks.
pub fn season(screen: &mut Screen) {
    let library = screen.app().library.clone();
    let bakery = library.create_folder("Пекарня «Колос»", None).unwrap().id;
    library.set_project(&bakery, "Сайт и приложение для пекарни.".into(), Vec::new()).unwrap();
    library.set_project(&id(901), "Редизайн карточки товара. Решения принимает Марина.".into(), Vec::new()).unwrap();
    library.set_summary(&id(1), notes(NOTES)).unwrap();
    let (work, calls) = (id(901), id(902));
    let minutes = 60.0;
    let talks = [
        (101, "Созвон с Мариной.m4a", "2026-12-21T08:00:00.000Z", 50.0, 35.0, Some(&calls)),
        (102, "Планёрка команды.m4a", "2026-12-18T07:00:00.000Z", 25.0, 20.0, Some(&calls)),
        (103, "Демо заказчику.m4a", "2026-12-16T12:00:00.000Z", 62.0, 55.0, Some(&calls)),
        (104, "Созвон по срокам.m4a", "2026-12-14T09:00:00.000Z", 40.0, 45.0, Some(&calls)),
        (105, "Ретро спринта.m4a", "2026-12-11T10:00:00.000Z", 55.0, 30.0, Some(&calls)),
        (106, "Планёрка в начале месяца.m4a", "2026-12-04T07:00:00.000Z", 20.0, 25.0, Some(&calls)),
        (107, "Интервью с кандидатом.m4a", "2026-12-02T13:00:00.000Z", 45.0, 60.0, None),
        (108, "Созвон с подрядчиком.m4a", "2026-11-27T09:00:00.000Z", 35.0, 40.0, Some(&work)),
        (111, "Пекарня: старт.m4a", "2026-12-15T09:00:00.000Z", 70.0, 38.0, Some(&bakery)),
        (112, "Пекарня: макеты.m4a", "2026-12-19T11:00:00.000Z", 48.0, 52.0, Some(&bakery)),
        (113, "Пекарня: смета.m4a", "2026-12-09T08:30:00.000Z", 30.0, 44.0, Some(&bakery)),
        (121, "Созвон с Мариной в октябре.m4a", "2026-10-12T09:00:00.000Z", 95.0, 50.0, Some(&calls)),
        (122, "Пекарня: знакомство.m4a", "2026-09-03T09:00:00.000Z", 40.0, 42.0, Some(&bakery)),
        (123, "Созвон в августе.m4a", "2026-08-19T09:00:00.000Z", 120.0, 33.0, Some(&calls)),
        (124, "Созвон в июне.m4a", "2026-06-05T09:00:00.000Z", 65.0, 48.0, Some(&calls)),
        (125, "Созвон в марте.m4a", "2026-03-11T09:00:00.000Z", 150.0, 37.0, Some(&calls)),
    ];
    let files = [
        (131, "Вебинар по аналитике.mp4", "2026-12-13T15:00:00.000Z", 80.0),
        (132, "Лекция о цвете.mp4", "2026-10-28T15:00:00.000Z", 90.0),
        (133, "Подкаст о сетках.mp3", "2026-07-21T15:00:00.000Z", 45.0),
        (134, "Конференция, день первый.mp4", "2026-04-02T08:00:00.000Z", 210.0),
        (135, "Аудиокнига, глава 3.mp3", "2026-01-17T18:00:00.000Z", 75.0),
    ];
    let tasks = [
        (101, "## Задачи\n- [ ] Отправить Марине смету до пятницы. [12:40]\n- [ ] Согласовать даты теста. [31:05]"),
        (112, "## Задачи\n- [ ] Показать второй вариант главной страницы. [08:15]"),
        (105, "- [x] Разобрать очередь задач. [05:00]\n- [ ] Обновить доску спринта. [41:20]"),
        (122, "## Кратко\nПознакомились.\n\n## Задачи\n- [ ] Продлить домен пекарни. [22:10]"),
    ];
    let talks = talks.into_iter().map(|(number, name, created, length, mine, folder)| {
        let entry = call(number, name, created, length * minutes, mine);
        Entry { folder_id: folder.cloned(), ..entry }
    });
    let files = files.into_iter().map(|(number, name, created, length)| file(number, name, created, length * minutes));
    let entries = talks.chain(files).map(|entry| {
        let text = tasks.iter().find(|(number, _)| id(*number) == entry.id).map(|(_, text)| *text);
        text.map_or(entry.clone(), |text| with_notes(entry, text))
    });
    add(screen, entries);
}
