//! "Обзор", the fourth mode: the numbers of a period, a bar for every day, the rows by project, and the open tasks
//! from every summary. The counting itself is tested in `echo_core::overview`, with days and time zones of its own.

mod common;
#[path = "common/season.rs"]
mod season;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{CHOOSER, Screen, connected, id, is, projects, talking};
use echo::app::{Access, Action, MIN_SIZE, SIZE, View};
use echo::i18n::{Language, fill};
use echo::overview::Job;
use echo::settings_window::Section;
use echo::study::Tab;
use echo_core::overview::Numbers;
use echo_core::settings::{Navigation, Settings};
use echo_core::{Entry, Segment, Speaker};
use egui::accesskit::{Role, Toggled};
use egui::{Key, Modifiers, Rect, pos2, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use season::{NOTES, add, call, counted, file, in_folder, moscow, overview, sum_up, with_notes};

const BOTH: [Navigation; 2] = [Navigation::Left, Navigation::Top];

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
    let open = tabs.filter(|tab| tab.accesskit_node().toggled() == Some(Toggled::True));
    open.map(|tab| tab.accesskit_node().label().unwrap_or_default()).collect()
}

/// Everything that is read aloud and begins with one of these words, from the left and then from the top, with
/// its place.
fn said(screen: &Screen, beginnings: &[&str]) -> Vec<(Rect, String)> {
    let mut found: Vec<(Rect, String)> = screen
        .harness
        .query_all_by_role(Role::Label)
        .map(|node| (node.rect(), node.accesskit_node().value().unwrap_or_default()))
        .filter(|(_, said)| beginnings.iter().any(|beginning| said.starts_with(beginning)))
        .collect();
    found.sort_by(|(one, _), (other, _)| one.top().total_cmp(&other.top()).then(one.left().total_cmp(&other.left())));
    found
}

/// What a tile says: its name, its number and the quiet words under it, as one sentence.
fn tile(screen: &Screen, title: &str) -> String {
    let tiles: Vec<String> = said(screen, &[&format!("{title}: ")])
        .into_iter()
        // The head of the tasks says a number after the same words, and it is no tile.
        .filter(|(place, _)| place.height() >= 100.0)
        .map(|(_, said)| said)
        .collect();
    assert_eq!(tiles.len(), 1, "one tile is called {title}: {tiles:?}");
    tiles[0].clone()
}

fn tiles(screen: &Screen) -> [String; 4] {
    ["Записи", "Время", "Я говорю", "Открытые задачи"].map(|title| tile(screen, title))
}

const WEEKDAYS: [&str; 7] = ["Пн, ", "Вт, ", "Ср, ", "Чт, ", "Пт, ", "Сб, ", "Вс, "];
const MONTHS: [&str; 12] = [
    "Январь ",
    "Февраль ",
    "Март ",
    "Апрель ",
    "Май ",
    "Июнь ",
    "Июль ",
    "Август ",
    "Сентябрь ",
    "Октябрь ",
    "Ноябрь ",
    "Декабрь ",
];

/// What the bars of the chart say, from the left. Each of them begins with its day, or with its month.
fn bars(screen: &Screen) -> Vec<(Rect, String)> {
    let mut bars = said(screen, &[&WEEKDAYS[..], &MONTHS[..]].concat());
    bars.sort_by(|(one, _), (other, _)| one.left().total_cmp(&other.left()));
    bars
}

fn bar_words(screen: &Screen) -> Vec<String> {
    bars(screen).into_iter().map(|(_, said)| said).collect()
}

/// Which period the switch at the head of the overview shows as the chosen one.
fn chosen_period(screen: &Screen) -> Vec<&'static str> {
    let is_chosen = |period: &&str| screen.harness.get_by_label(period).accesskit_node().is_selected() == Some(true);
    ["7 дней", "30 дней", "Всё время"].into_iter().filter(is_chosen).collect()
}

fn choose_period(screen: &mut Screen, period: &str) {
    screen.click(period);
    counted(screen);
}

/// The recordings with tasks as the list shows them, from the top: the head of each, which names the recording and
/// its day, and under it its tasks with whether they are ticked.
fn listed_tasks(screen: &Screen) -> Vec<(String, Vec<(String, bool)>)> {
    // A head ends with the day of its recording, written with dots or with slashes as the language has it.
    let is_head = |label: &str| {
        let day = label.rsplit_once(", ").map_or("", |(_, day)| day);
        day.len() >= 8 && day.bytes().all(|sign| sign.is_ascii_digit() || sign == b'.' || sign == b'/')
    };
    let label = |node: &egui_kittest::Node<'_>| node.accesskit_node().label().unwrap_or_default();
    let boxes = screen.harness.query_all_by_role(Role::CheckBox);
    let mut rows: Vec<(f32, Option<bool>, String)> = boxes
        .map(|task| (task.rect().top(), Some(task.accesskit_node().toggled() == Some(Toggled::True)), label(&task)))
        .collect();
    let heads = screen.harness.query_all_by_role(Role::Button).filter(|button| is_head(&label(button)));
    rows.extend(heads.map(|head| (head.rect().top(), None, label(&head))));
    rows.sort_by(|one, other| one.0.total_cmp(&other.0));
    let mut groups: Vec<(String, Vec<(String, bool)>)> = Vec::new();
    for (_, ticked, said) in rows {
        match ticked {
            None => groups.push((said, Vec::new())),
            Some(ticked) => groups.last_mut().expect("a task stands under a recording").1.push((said, ticked)),
        }
    }
    groups
}

/// The box of a task, by the words of the task. The words themselves are on the screen as well, before their box.
fn click_task(screen: &mut Screen, words: &str) {
    let boxes = screen.harness.query_all_by_role(Role::CheckBox);
    let mut found = boxes.filter(|task| task.accesskit_node().label().is_some_and(|label| label.contains(words)));
    found.next().expect("a task with these words").click();
    assert!(found.next().is_none(), "one task says {words}");
    drop(found);
    counted(screen);
}

fn summary_on_disk(screen: &mut Screen, number: u32) -> String {
    screen.app().library.entry(&id(number)).unwrap().summary.unwrap().text
}

/// Three recordings with tasks, and one whose tasks are all done: the first call of the made-up library with two
/// open tasks, a call of two days ago with two more, a lecture that is settled, and a call of last year with one.
fn with_tasks(screen: &mut Screen) {
    sum_up(screen, 1, NOTES);
    let entries = [
        with_notes(
            call(201, "Созвон с Мариной.m4a", "2026-12-20T08:00:00.000Z", 3000.0, 35.0),
            "## Задачи\n- [ ] Отправить смету [12:40]\n- [ ] Согласовать даты теста [31:05]",
        ),
        with_notes(file(202, "Лекция о цвете.mp4", "2026-10-28T15:00:00.000Z", 5400.0), "- [x] Досмотреть до конца"),
        with_notes(
            in_folder(call(203, "Прошлогодний созвон.m4a", "2025-06-01T09:00:00.000Z", 1800.0, 50.0), &id(903)),
            "## Кратко\nДавно это было.\n\n## Задачи\n- [ ] Продлить домен [22:10]",
        ),
    ];
    add(screen, entries);
}

const FIRST: &str = "Созвон по редизайну, 22.12.2026";
const SECOND: &str = "Созвон с Мариной, 20.12.2026";
const OLD: &str = "Прошлогодний созвон, 01.06.2025";

fn open(task: &str) -> (String, bool) {
    (task.to_owned(), false)
}

fn ticked(task: &str) -> (String, bool) {
    (task.to_owned(), true)
}

/// The list of [`with_tasks`] as it is before anybody has ticked anything.
fn untouched() -> Vec<(String, Vec<(String, bool)>)> {
    vec![
        (
            FIRST.to_owned(),
            vec![open("Поправить два оттенка серых подписей. [21:41]"), open("Заложить неделю на разработку. [23:39]")],
        ),
        (SECOND.to_owned(), vec![open("Отправить смету [12:40]"), open("Согласовать даты теста [31:05]")]),
        (OLD.to_owned(), vec![open("Продлить домен [22:10]")]),
    ]
}

// The mode

#[test]
fn the_overview_is_the_fourth_mode_in_the_rail_in_the_tabs_and_by_its_key() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        screen.app().overview.zone = Some(moscow());
        // After the three that were there before it: under them in the rail, and to their right in the bar.
        let modes = ["Записи", "Эфир", "Медиа", "Обзор"].map(|mode| place(&screen, mode));
        let follows = |pair: &[Rect]| match navigation {
            Navigation::Left => pair[0].bottom() <= pair[1].top() && pair[0].left() == pair[1].left(),
            Navigation::Top => pair[0].right() <= pair[1].left() && pair[0].top() == pair[1].top(),
        };
        assert!(modes.windows(2).all(follows), "{navigation:?}: {modes:?}");
        if navigation == Navigation::Top {
            assert!(modes[3].right() + 16.0 <= place(&screen, CHOOSER).left() + 0.5, "the chooser follows the modes");
        }

        screen.click("Обзор");
        counted(&mut screen);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Overview, vec!["Обзор".to_owned()]));
        assert!(screen.has("Обзор: Все записи") && tile(&screen, "Записи").starts_with("Записи: 7"));
        // The list of recordings and the project chooser stay, as in every mode.
        assert!(screen.has("Голосовая заметка.m4a") && screen.has(CHOOSER), "{navigation:?}");

        // Its key is the next one in the row of the keys of the modes.
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Records);
        key(&mut screen, Key::Num4);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Overview, vec!["Обзор".to_owned()]));
        // A digit alone is a digit, and behind the settings nothing changes.
        screen.press(Key::Num2);
        assert_eq!(screen.app().view(), View::Overview);
        key(&mut screen, Key::Num1);
        screen.click("Настройки");
        key(&mut screen, Key::Num4);
        assert_eq!(screen.app().view(), View::Records, "{navigation:?}: behind the settings");
        screen.act(Action::OpenSettings(None));
        // A recording that is clicked in the list opens among the recordings, and stays open there.
        key(&mut screen, Key::Num4);
        screen.click("Голосовая заметка.m4a");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Entry(id(3)), vec!["Записи".to_owned()]));
        key(&mut screen, Key::Num4);
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Entry(id(3)));

        // A call goes on: its strip lies above the overview as above every other mode, and leads to the call.
        screen.app().live = Some(talking(754));
        key(&mut screen, Key::Num4);
        counted(&mut screen);
        let (strip, head) = (place(&screen, "Идёт созвон"), place(&screen, "Обзор: Все записи"));
        assert!(strip.bottom() <= head.top(), "{navigation:?}: {strip:?} {head:?}");
        assert!(screen.has("Остановить") && screen.has("Пульт поверх остальных окон"));
        assert!(screen.said_of("Эфир").starts_with("Идёт запись 12:34"), "{}", screen.said_of("Эфир"));
        screen.click("Идёт созвон");
        assert_eq!(screen.app().view(), View::Live);
    }
}

// The numbers

#[test]
fn the_tiles_say_the_numbers_of_the_period_and_how_they_have_changed() {
    let mut screen = Screen::new(true);
    overview(&mut screen);
    // Thirty days, unless somebody says otherwise: the seven recordings of the made-up library, one of them a call.
    assert_eq!(chosen_period(&screen), ["30 дней"]);
    assert_eq!(
        tiles(&screen),
        [
            "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням",
            "Время: 4 ч 23 мин, в среднем 38 мин",
            "Я говорю: 47%, в 1 созвоне",
            "Открытые задачи: —, итогов пока нет",
        ]
    );
    // The last seven days have four of them, and the seven days before had one.
    choose_period(&mut screen, "7 дней");
    assert_eq!(chosen_period(&screen), ["7 дней"]);
    assert_eq!(
        tiles(&screen)[..3],
        [
            "Записи: 4, из них 1 созвон, +3 к предыдущим 7 дням",
            "Время: 2 ч 18 мин, в среднем 35 мин",
            "Я говорю: 47%, в 1 созвоне"
        ]
    );
    // All time has nothing before it to compare with.
    choose_period(&mut screen, "Всё время");
    assert_eq!(chosen_period(&screen), ["Всё время"]);
    assert_eq!(tiles(&screen)[..2], ["Записи: 7, из них 1 созвон", "Время: 4 ч 23 мин, в среднем 38 мин"]);

    // The period is kept while Echo runs, whichever mode is looked at meanwhile.
    screen.click("Эфир");
    overview(&mut screen);
    assert_eq!(chosen_period(&screen), ["Всё время"]);
    assert_eq!(tiles(&screen)[0], "Записи: 7, из них 1 созвон");

    // A week in which less was recorded than in the week before says so with a minus.
    let earlier =
        (211..214).map(|number| file(number, &format!("Заметка {number}.m4a"), "2026-12-12T10:00:00.000Z", 60.0));
    add(&mut screen, earlier);
    choose_period(&mut screen, "7 дней");
    assert_eq!(tiles(&screen)[0], "Записи: 4, из них 1 созвон, как в предыдущие 7 дней");
    add(&mut screen, [file(214, "Заметка 214.m4a", "2026-12-12T10:00:00.000Z", 60.0)]);
    counted(&mut screen);
    assert_eq!(tiles(&screen)[0], "Записи: 4, из них 1 созвон, \u{2212}1 к предыдущим 7 дням");
}

/// The tile about who talks has a thin bar of two tones, as long as the shares: mine first, in the louder tone.
#[test]
fn my_share_of_the_talking_is_a_number_and_a_bar_of_two_tones_in_both_themes() {
    for (dark, mine_tone, others_tone) in [(true, 0xf0f0f0, 0xa8a8a8), (false, 0x0a0a0a, 0x525252)] {
        let mut screen = Screen::new(dark);
        // A second call, so that the share is that of two: 47 hundredths of 1892 seconds and 20 of 3000.
        add(&mut screen, [call(221, "Долгая планёрка.m4a", "2026-12-20T08:00:00.000Z", 3000.0, 20.0)]);
        overview(&mut screen);
        assert_eq!(tile(&screen, "Я говорю"), "Я говорю: 30%, в 2 созвонах");
        let tiles = said(&screen, &["Я говорю: "]);
        let tile = tiles[0].0;
        // The bar lies under the number, between the edges of what is written on the tile.
        let bar = Rect::from_min_max(
            pos2(tile.left() + 14.0, tile.top() + 76.0),
            pos2(tile.right() - 14.0, tile.top() + 86.0),
        );
        let seen = screen.picture();
        let (mine, others) = (seen.dots(bar, is(mine_tone)) as f32, seen.dots(bar, is(others_tone)) as f32);
        assert!(mine > 0.0 && others > 0.0, "{dark}: two tones in the bar: {mine} and {others}");
        // The two of them fill the bar from one end to the other: what has no sides is no part of this number.
        let row = Rect::from_min_max(pos2(bar.left(), bar.top() + 4.0), pos2(bar.right(), bar.top() + 4.5));
        let filled = (seen.dots(row, is(mine_tone)) + seen.dots(row, is(others_tone))) as f32;
        let whole = seen.dots(row, |_| true) as f32;
        assert!(filled / whole > 0.97, "{dark}: the two parts are {filled} of {whole} dots long");
        let share = mine / (mine + others);
        assert!((0.27..0.33).contains(&share), "{dark}: the first part is as long as my share: {share}");
        // My part comes first.
        let left = bar.with_max_x(bar.left() + bar.width() * 0.25);
        assert_eq!(seen.dots(left, is(0xa8a8a8)) + seen.dots(left, is(0x525252)), 0, "{dark}");

        // Files have no sides: without a call there is a dash, and no bar.
        let library = screen.app().library.clone();
        for call in [id(1), id(221)] {
            library.delete(&call).unwrap();
        }
        screen.act(Action::OpenLibrary);
        counted(&mut screen);
        assert_eq!(self::tile(&screen, "Я говорю"), "Я говорю: —, нет записи обеих сторон");
        assert_eq!(self::tile(&screen, "Записи"), "Записи: 6, созвонов среди них нет, +6 к предыдущим 30 дням");
    }
}

// The chart

/// The tones of a bar from the line upwards, in the middle of the place of the bar.
fn tones(screen: &mut Screen, bar: Rect, dark: bool) -> Vec<&'static str> {
    let tones = if dark {
        [("mine", 0xf0f0f0), ("others", 0xa8a8a8), ("unsplit", 0x6b6b6b)]
    } else {
        [("mine", 0x0a0a0a), ("others", 0x525252), ("unsplit", 0x949494)]
    };
    let seen = screen.picture();
    let x = bar.center().x;
    let mut found = Vec::new();
    // Half a point is one dot of the picture. The names of the days stand in the lowest 24 points.
    let mut y = bar.bottom() - 24.0;
    while y > bar.top() {
        y -= 0.5;
        let dot = Rect::from_min_max(pos2(x - 0.5, y), pos2(x + 0.5, y + 0.5));
        let tone = tones.iter().find(|(_, tone)| seen.dots(dot, is(*tone)) > 0).map(|(name, _)| *name);
        if let Some(tone) = tone.filter(|tone| found.last() != Some(tone)) {
            found.push(tone);
        }
    }
    found
}

#[test]
fn every_day_of_the_period_has_a_bar_that_says_its_numbers_in_words() {
    for dark in [true, false] {
        let mut screen = Screen::new(dark);
        overview(&mut screen);
        assert!(screen.has("По дням") && !screen.has("По месяцам"));
        let days = bar_words(&screen);
        assert_eq!(days.len(), 30, "one bar for each of the thirty days");
        assert_eq!(days[0], "Пн, 23 ноября: записей нет");
        assert_eq!(days[29], "Вт, 22 декабря: 2 записи, 1 ч 17 мин, я говорю 47%");
        let with_recordings: Vec<&str> =
            days.iter().filter(|day| !day.ends_with("записей нет")).map(String::as_str).collect();
        assert_eq!(
            with_recordings,
            [
                "Сб, 28 ноября: 1 запись, 21 мин",
                "Пн, 7 декабря: 1 запись, 15 мин",
                "Чт, 10 декабря: 1 запись, 1 ч 29 мин",
                "Пт, 18 декабря: 1 запись, 1 ч",
                "Пн, 21 декабря: 1 запись, 1 мин",
                "Вт, 22 декабря: 2 записи, 1 ч 17 мин, я говорю 47%",
            ]
        );
        // The bars stand side by side in the order of the days, and none of them leaves the chart.
        let places: Vec<Rect> = bars(&screen).into_iter().map(|(place, _)| place).collect();
        assert!(places.windows(2).all(|pair| (pair[0].right() - pair[1].left()).abs() < 0.5), "{places:?}");
        assert!(places[0].left() > place(&screen, "По дням").left() && places[29].right() <= 1300.0);

        // Today a call and a file were recorded: from the line upwards the bar is mine, the others', and the rest.
        assert_eq!(tones(&mut screen, places[29], dark), ["mine", "others", "unsplit"], "{dark}");
        // A day with a file alone has one tone, and a day without recordings has no bar.
        assert_eq!(tones(&mut screen, places[25], dark), ["unsplit"], "{dark}: the 18th of December");
        assert_eq!(tones(&mut screen, places[28], dark), ["unsplit"], "{dark}: a minute can be seen as well");
        assert_eq!(tones(&mut screen, places[27], dark), [""; 0], "{dark}: the 20th of December");
        // The longest bar belongs to the lecture, and the bar of today is lower than it.
        let height = |screen: &mut Screen, bar: Rect| {
            let tone = if dark { 0x6b6b6b } else { 0x949494 };
            screen.picture().dots(bar, is(tone))
        };
        assert!(height(&mut screen, places[17]) > height(&mut screen, places[29]), "{dark}: the 10th is the longest");

        // A legend names the three tones in the order in which they lie in a bar, and says what the third one is.
        let legend = ["Я", "Собеседники", "Не разделено"].map(|name| place(&screen, name));
        assert!(legend.windows(2).all(|pair| pair[0].right() < pair[1].left()), "{legend:?}");
        assert!(legend.iter().all(|name| (name.center().y - place(&screen, "По дням").center().y).abs() < 4.0));
        screen.harness.get_by_label("Не разделено").hover();
        screen.settle();
        assert!(screen.has("Файлы и созвоны, где записана одна сторона"));

        // A pointer that rests on a bar is told what the bar says to whoever listens to the screen.
        let today = "Вт, 22 декабря: 2 записи, 1 ч 17 мин, я говорю 47%";
        assert_eq!(screen.harness.query_all_by_label(today).count(), 1);
        screen.harness.get_by_label(today).hover();
        screen.settle();
        assert_eq!(
            screen.harness.query_all_by_label(today).count(),
            2,
            "{dark}: the bar, and what it tells the pointer"
        );

        // A week has seven bars.
        choose_period(&mut screen, "7 дней");
        let week = bar_words(&screen);
        assert_eq!(week.len(), 7);
        assert_eq!((week[0].as_str(), week[6].as_str()), ("Ср, 16 декабря: записей нет", today));
    }
}

/// The library writes the time of London. The days of the overview are those of the place where the computer is.
#[test]
fn a_recording_stands_at_the_day_on_which_it_was_made_where_the_computer_is() {
    let mut screen = Screen::new(true);
    add(
        &mut screen,
        [
            file(231, "До полуночи.m4a", "2026-12-19T20:59:00.000Z", 600.0),
            file(232, "После полуночи.m4a", "2026-12-19T21:01:00.000Z", 1200.0),
        ],
    );
    overview(&mut screen);
    // In Moscow the first one was made a minute before midnight, and the second one a minute after it.
    for day in ["Сб, 19 декабря: 1 запись, 10 мин", "Вс, 20 декабря: 1 запись, 20 мин"]
    {
        assert!(screen.has(day), "{day}: {:?}", bar_words(&screen));
    }
    // In London it was the same evening.
    screen.app().overview.zone = Some(jiff::tz::TimeZone::UTC);
    counted(&mut screen);
    for day in ["Сб, 19 декабря: 2 записи, 30 мин", "Вс, 20 декабря: записей нет"]
    {
        assert!(screen.has(day), "{day}: {:?}", bar_words(&screen));
    }
    // And in Tokyo both were made on Sunday morning, as the voice note of Monday was made on Tuesday.
    screen.app().overview.zone = Some(jiff::tz::TimeZone::fixed(jiff::tz::offset(9)));
    counted(&mut screen);
    for day in ["Сб, 19 декабря: записей нет", "Вс, 20 декабря: 2 записи, 30 мин", "Пн, 21 декабря: записей нет"]
    {
        assert!(screen.has(day), "{day}: {:?}", bar_words(&screen));
    }
}

#[test]
fn all_time_is_shown_month_by_month_and_says_when_older_months_are_left_out() {
    let mut screen = Screen::new(true);
    overview(&mut screen);
    choose_period(&mut screen, "Всё время");
    assert!(screen.has("По месяцам") && !screen.has("По дням"));
    assert_eq!(
        bar_words(&screen),
        ["Ноябрь 2026: 1 запись, 21 мин", "Декабрь 2026: 6 записей, 4 ч 2 мин, я говорю 47%"],
        "from the month of the first recording to this one"
    );
    assert!(!screen.shows("показаны последние"));

    // A recording of the spring before last: every month since then has a bar, also the empty ones.
    add(&mut screen, [file(241, "Старый вебинар.mp4", "2025-04-05T10:00:00.000Z", 3600.0)]);
    counted(&mut screen);
    let months = bar_words(&screen);
    assert_eq!(months.len(), 21);
    assert_eq!((months[0].as_str(), months[1].as_str()), ("Апрель 2025: 1 запись, 1 ч", "Май 2025: записей нет"));
    assert!(!screen.shows("показаны последние"));

    // More than two years: the chart keeps the last 24 months and says so, and the numbers count everything.
    add(&mut screen, [file(242, "Давняя лекция.mp4", "2023-05-05T10:00:00.000Z", 7200.0)]);
    counted(&mut screen);
    let months = bar_words(&screen);
    assert_eq!(months.len(), 24);
    assert_eq!(
        (months[0].as_str(), months[23].as_str()),
        ("Январь 2025: записей нет", "Декабрь 2026: 6 записей, 4 ч 2 мин, я говорю 47%")
    );
    assert!(screen.has("показаны последние 24 месяца"));
    assert_eq!(tiles(&screen)[..2], ["Записи: 9, из них 1 созвон", "Время: 7 ч 23 мин, в среднем 49 мин"]);
    // The legend stands at the right end of the row of the title, after the word about the months.
    let names = ["По месяцам", "показаны последние 24 месяца", "Я", "Собеседники", "Не разделено"];
    let head = parts(&screen, &names);
    apart("the head of the chart", &head, SIZE);
    let [title, note, me, others, unsplit] = [0, 1, 2, 3, 4].map(|part| head[part].1);
    assert!(title.right() < note.left() && (title.center().y - note.center().y).abs() < 2.0, "{head:?}");
    assert!(note.right() < me.left() && (title.center().y - me.center().y).abs() < 2.0, "{head:?}");
    assert!(me.right() < others.left() && others.right() < unsplit.left(), "{head:?}");
    // A window that has just enough room for the tasks beside the numbers leaves the numbers their narrowest
    // column. There the row has no room for all of that: the legend takes a row of its own, and the bars begin
    // under it.
    let narrow = vec2(1238.0, SIZE.y);
    screen.harness.set_size(narrow);
    screen.settle();
    let head = parts(&screen, &names);
    apart("the head of the chart in a narrow column", &head, narrow);
    let [title, note, me, others, unsplit] = [0, 1, 2, 3, 4].map(|part| head[part].1);
    assert!(place(&screen, "за всё время").left() > unsplit.right(), "the tasks stand beside the numbers");
    assert!(title.right() < note.left() && (title.center().y - note.center().y).abs() < 2.0, "{head:?}");
    assert!(me.top() > title.bottom() - 0.5 && (me.left() - title.left()).abs() < 3.0, "{head:?}");
    assert!(me.right() < others.left() && others.right() < unsplit.left(), "{head:?}");
    let months = bars(&screen);
    assert_eq!(months.len(), 24);
    assert!(months.iter().all(|(month, _)| month.top() > unsplit.bottom() - 0.5), "the bars begin under the legend");
    screen.harness.set_size(SIZE);
    screen.settle();
    // A shorter period has days again, and nothing to leave out.
    choose_period(&mut screen, "30 дней");
    assert!(screen.has("По дням") && !screen.shows("показаны последние"));
}

// The scope, and the rows by project

#[test]
fn the_project_chooser_says_which_recordings_the_overview_is_about() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        overview(&mut screen);
        assert!(screen.has("Обзор: Все записи") && screen.has("По проектам"));
        assert_eq!(tile(&screen, "Записи"), "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням");

        screen.choose("Учёба");
        counted(&mut screen);
        assert_eq!(screen.app().view(), View::Overview, "{navigation:?}: choosing a folder leaves the mode open");
        assert!(screen.has("Обзор: Учёба") && !screen.has("Обзор: Все записи"));
        assert_eq!(
            tiles(&screen)[..3],
            [
                "Записи: 1, созвонов среди них нет, +1 к предыдущим 30 дням",
                "Время: 1 ч 29 мин",
                "Я говорю: —, нет записи обеих сторон"
            ]
        );
        assert_eq!(bar_words(&screen).iter().filter(|day| !day.ends_with("записей нет")).count(), 1);
        assert!(!screen.has("По проектам"), "{navigation:?}: inside one folder there is nothing to compare");

        // A folder is asked about with the folders inside it, as the list shows it.
        screen.choose("Работа");
        counted(&mut screen);
        assert!(screen.has("Обзор: Работа"));
        assert_eq!(
            tiles(&screen)[..2],
            ["Записи: 2, из них 1 созвон, +2 к предыдущим 30 дням", "Время: 47 мин, в среднем 23 мин"]
        );
        assert_eq!(screen.listed().len(), 2, "the list next to the overview shows the same recordings");
        screen.choose("Созвоны");
        counted(&mut screen);
        assert_eq!(tile(&screen, "Записи"), "Записи: 2, из них 1 созвон, +2 к предыдущим 30 дням");

        screen.choose("Все записи");
        counted(&mut screen);
        assert!(screen.has("Обзор: Все записи") && screen.has("По проектам"));
        assert_eq!(tile(&screen, "Записи"), "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням");
    }
}

/// The rows under "По проектам", from the top: each says its name and its numbers in one sentence.
fn rows(screen: &Screen) -> Vec<String> {
    let names = ["Работа: ", "Учёба: ", "Без папки: ", "Созвоны: ", "Пекарня «Колос»: "];
    let labelled = |node: &egui_kittest::Node<'_>| {
        let node = node.accesskit_node();
        if node.role() == Role::Label { node.value() } else { node.label() }.unwrap_or_default()
    };
    let nodes = screen.harness.query_all_by_label_contains(": ");
    let mut rows: Vec<(f32, String)> = nodes
        .map(|node| (node.rect().top(), labelled(&node)))
        .filter(|(_, said)| names.iter().any(|name| said.starts_with(name)))
        .collect();
    rows.sort_by(|one, other| one.0.total_cmp(&other.0));
    rows.into_iter().map(|(_, said)| said).collect()
}

/// The head names the chosen folder, however long its name is: the name is cut, and the periods keep their place.
#[test]
fn a_long_name_of_the_chosen_folder_is_cut_before_it_reaches_the_periods() {
    let mut screen = Screen::new(true);
    let name = "Редизайн личного кабинета и мобильного приложения для сети пекарен «Колос» в новом сезоне";
    let folder = screen.app().library.clone().create_folder(name, None).unwrap().id;
    let talk = call(301, "Созвон о сезоне.m4a", "2026-12-21T09:00:00.000Z", 1800.0, 40.0);
    add(&mut screen, [in_folder(talk, &folder)]);
    screen.harness.set_size(MIN_SIZE);
    overview(&mut screen);
    let periods = ["7 дней", "30 дней", "Всё время"];
    let before = periods.map(|period| place(&screen, period));

    screen.act(Action::Choose(Some(folder)));
    counted(&mut screen);
    assert_eq!(tile(&screen, "Записи"), "Записи: 1, +1 к предыдущим 30 дням");
    // Whoever listens hears the whole name. On the screen it takes the room that there is, and ends before the
    // periods begin.
    let about = format!("Обзор: {name}");
    let head = parts(&screen, &[&about[..], "7 дней", "30 дней", "Всё время"]);
    apart("the head", &head, MIN_SIZE);
    assert!(head[0].1.width() > 300.0, "{head:?}");
    assert!(head[0].1.right() + 16.0 <= head[1].1.left() + 0.5, "{head:?}");
    assert_eq!(periods.map(|period| place(&screen, period)), before, "the periods stand where they stood");
}

#[test]
fn the_rows_by_project_say_where_the_time_went_and_lead_to_the_recordings_of_a_project() {
    let mut screen = Screen::new(true);
    // "Работа" is a project, so its folder "Созвоны" is counted with it. "Учёба" is a folder at the top.
    projects(&mut screen, &[901]);
    overview(&mut screen);
    let work = "Работа: 2 записи, 47 мин, я говорю 47%";
    assert_eq!(rows(&screen), ["Без папки: 4 записи, 2 ч 7 мин", "Учёба: 1 запись, 1 ч 29 мин", work], "by time");
    // A pointer that rests on a row is told where a click leads.
    screen.harness.get_by_label(work).hover();
    screen.settle();
    assert!(screen.has("Показать записи в режиме «Записи»"));

    screen.click(work);
    assert_eq!((screen.app().view(), screen.app().sidebar.folder.clone()), (View::Records, Some(id(901))));
    assert_eq!(screen.listed(), ["Созвон по редизайну.m4a", "Планёрка.wav"]);
    assert_eq!(screen.said_of(CHOOSER), "Работа, без документов · 2 записи");

    // Recordings in no folder have no folder to choose: their row says its numbers and leads nowhere.
    screen.choose("Все записи");
    overview(&mut screen);
    screen.click("Без папки: 4 записи, 2 ч 7 мин");
    assert_eq!((screen.app().view(), screen.app().sidebar.folder.clone()), (View::Overview, None));

    // The rows are about the period, like the numbers above them.
    choose_period(&mut screen, "7 дней");
    assert_eq!(rows(&screen), ["Без папки: 3 записи, 1 ч 46 мин", "Работа: 1 запись, 32 мин, я говорю 47%"]);
    // A project inside a project is a row of its own.
    projects(&mut screen, &[902]);
    counted(&mut screen);
    assert_eq!(rows(&screen), ["Без папки: 3 записи, 1 ч 46 мин", "Созвоны: 1 запись, 32 мин, я говорю 47%"]);
    screen.click("Созвоны: 1 запись, 32 мин, я говорю 47%");
    assert_eq!((screen.app().view(), screen.app().sidebar.folder.clone()), (View::Records, Some(id(902))));
}

// The open tasks

#[test]
fn the_open_tasks_of_every_summary_are_listed_by_recording_with_the_newest_first() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        with_tasks(&mut screen);
        overview(&mut screen);
        // What is done is not listed: the first task of the first call, and the whole lecture.
        assert_eq!(listed_tasks(&screen), untouched(), "{navigation:?}");
        assert!(screen.has("Открытые задачи: 5") && screen.has("за всё время"));
        assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 5, из 3 записей, за всё время");
        // In a window of this width the tasks stand next to the numbers, where they are seen without scrolling.
        let (head, numbers) = (place(&screen, "Открытые задачи: 5"), place(&screen, "По дням"));
        assert!(head.left() > numbers.right() && head.top() < numbers.top(), "{navigation:?}: {head:?} {numbers:?}");
        assert!(place(&screen, OLD).bottom() < 750.0, "{navigation:?}: all three recordings are in the window");

        // The tasks are of all time: a week has two of the recordings, and the list still has all three.
        choose_period(&mut screen, "7 дней");
        assert_eq!(listed_tasks(&screen), untouched(), "{navigation:?}");
        assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 5, из 3 записей, за всё время");

        // A chosen folder has the tasks of its own recordings.
        screen.choose("Учёба");
        counted(&mut screen);
        assert_eq!(listed_tasks(&screen), [(OLD.to_owned(), vec![open("Продлить домен [22:10]")])]);
        assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 1, из 1 записи, за всё время");
        screen.choose("Работа");
        counted(&mut screen);
        assert_eq!(listed_tasks(&screen), untouched()[..1]);
    }
}

/// How much of the words of a task a line goes through: the widest run of ink in one row of dots, as a share of
/// the place that is looked at. Letters leave gaps in every row, and a line through them leaves none.
fn struck(screen: &mut Screen, words: &str) -> f32 {
    // The words come before their box. Their left half has no moment in it, which is never struck.
    let text = screen.harness.query_all_by_label_contains(words).next().expect("the words of the task").rect();
    let half = text.with_max_x(text.center().x);
    let seen = screen.picture();
    // The tasks lie on the canvas of a card. Whatever is clearly lighter than that is ink.
    let is_ink = |[red, green, blue]: [u8; 3]| red > 0x50 && green > 0x50 && blue > 0x50;
    let mut most = 0.0_f32;
    let mut y = half.top();
    while y < half.bottom() {
        let row = Rect::from_min_max(pos2(half.left(), y), pos2(half.right(), y + 0.5));
        most = most.max(seen.dots(row, is_ink) as f32 / seen.dots(row, |_| true).max(1) as f32);
        y += 0.5;
    }
    most
}

#[test]
fn a_tick_in_the_overview_is_written_into_the_summary_and_found_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    with_tasks(&mut screen);
    overview(&mut screen);
    choose_period(&mut screen, "Всё время");
    assert_eq!(listed_tasks(&screen), untouched());
    let before = place(&screen, SECOND);
    assert!(struck(&mut screen, "Отправить смету") < 0.9, "nothing is struck yet");

    click_task(&mut screen, "Отправить смету");
    // On disk at once, in the summary of that recording and nowhere else: what a tick in the recording itself does.
    let saved = summary_on_disk(&mut screen, 201);
    assert_eq!(saved, "## Задачи\n- [x] Отправить смету [12:40]\n- [ ] Согласовать даты теста [31:05]");
    assert_eq!(summary_on_disk(&mut screen, 1), NOTES);
    // The task stays where it was, ticked and struck through, and the numbers count one task less.
    let mut after = untouched();
    after[1].1[0] = ticked("Отправить смету [12:40]");
    assert_eq!(listed_tasks(&screen), after);
    assert_eq!(place(&screen, SECOND), before, "nothing has moved");
    assert!(struck(&mut screen, "Отправить смету") > 0.9, "a line goes through the words of the ticked task");
    assert!(struck(&mut screen, "Согласовать даты") < 0.9, "and through no other task");
    assert!(screen.has("Открытые задачи: 4"));
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 4, из 3 записей, за всё время");
    // The recording itself shows the same tick.
    screen.click(SECOND);
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(201)), Tab::Summary));
    let in_the_summary = screen.harness.query_all_by_role(Role::CheckBox);
    let states: Vec<bool> = in_the_summary.map(|task| task.accesskit_node().toggled() == Some(Toggled::True)).collect();
    assert_eq!(states, [true, false]);
    drop(screen);

    // The next start finds the tick on disk. A task that is done is not listed, and the period begins anew.
    let mut screen = Screen::start(home.path());
    overview(&mut screen);
    assert_eq!(chosen_period(&screen), ["30 дней"], "the period is kept for one run of Echo, and not in the settings");
    let mut restarted = untouched();
    restarted[1].1.remove(0);
    assert_eq!(listed_tasks(&screen), restarted);
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 4, из 3 записей, за всё время");
    assert!(summary_on_disk(&mut screen, 201).contains("- [x] Отправить смету [12:40]"));
}

#[test]
fn a_task_that_was_ticked_stays_in_its_place_until_the_list_is_opened_anew_so_that_a_slip_can_be_undone() {
    let mut screen = Screen::new(true);
    with_tasks(&mut screen);
    overview(&mut screen);
    let ticked_once = |task: &str| {
        let mut list = untouched();
        for (_, tasks) in &mut list {
            for (words, is_ticked) in tasks {
                *is_ticked = words.starts_with(task);
            }
        }
        list
    };
    let without = |task: &str| {
        let mut list = untouched();
        list.iter_mut().for_each(|(_, tasks)| tasks.retain(|(words, _)| !words.starts_with(task)));
        list.retain(|(_, tasks)| !tasks.is_empty());
        list
    };

    // A slip: the wrong task is ticked, and a second click takes the tick back, on the screen and on disk.
    click_task(&mut screen, "Согласовать даты");
    assert_eq!(listed_tasks(&screen), ticked_once("Согласовать даты"));
    assert!(summary_on_disk(&mut screen, 201).contains("- [x] Согласовать даты теста [31:05]"));
    click_task(&mut screen, "Согласовать даты");
    assert_eq!(listed_tasks(&screen), untouched());
    assert!(summary_on_disk(&mut screen, 201).contains("- [ ] Согласовать даты теста [31:05]"));
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 5, из 3 записей, за всё время");
    assert!(struck(&mut screen, "Согласовать даты") < 0.9, "the line through it is gone again");

    // The only task of a recording: ticked, it stays with its recording, and the list keeps its length.
    click_task(&mut screen, "Продлить домен");
    assert_eq!(listed_tasks(&screen), ticked_once("Продлить домен"));
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 4, из 2 записей, за всё время");
    // Another period is another look at the list: what was ticked has left it.
    choose_period(&mut screen, "7 дней");
    assert_eq!(listed_tasks(&screen), without("Продлить домен"));

    // Another folder as well.
    click_task(&mut screen, "Отправить смету");
    assert_eq!(
        listed_tasks(&screen)[1],
        (SECOND.to_owned(), vec![ticked("Отправить смету [12:40]"), open("Согласовать даты теста [31:05]")])
    );
    screen.choose("Работа");
    counted(&mut screen);
    screen.choose("Все записи");
    counted(&mut screen);
    let mut left = without("Продлить домен");
    left[1].1.remove(0);
    assert_eq!(listed_tasks(&screen), left);

    // And so does leaving the mode: on the way back the list shows what is still to do, and nothing else.
    click_task(&mut screen, "Заложить неделю");
    assert_eq!(listed_tasks(&screen)[0].1[1], ticked("Заложить неделю на разработку. [23:39]"));
    screen.click("Записи");
    overview(&mut screen);
    left[0].1.remove(1);
    assert_eq!(listed_tasks(&screen), left);
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 2, из 2 записей, за всё время");
    // Every tick is where it belongs on disk.
    assert!(summary_on_disk(&mut screen, 1).contains("- [x] Заложить неделю на разработку. [23:39]"));
    assert!(summary_on_disk(&mut screen, 1).contains("- [ ] Поправить два оттенка серых подписей. [21:41]"));
    assert!(summary_on_disk(&mut screen, 203).contains("- [x] Продлить домен [22:10]"));
}

/// A call of an hour with 600 lines, six seconds apart. One of them has a word that no other line has, and the
/// summary has a task with the moment of that line.
fn long_call(screen: &mut Screen) -> Entry {
    let text = |number: usize| match number {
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
    let call = call(251, "Долгий созвон.m4a", "2026-12-22T12:00:00.000Z", 3600.0, 50.0);
    let call = Entry { segments: (0..600).map(line).collect(), ..call };
    // 437 lines of six seconds: 43 minutes and 42 seconds, and a second into the line.
    let call = with_notes(call, "## Задачи\n- [ ] Собрать ежевику [43:43]\n- [ ] Сварить варенье");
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

fn click_at(screen: &mut Screen, point: egui::Pos2) {
    screen.harness.hover_at(point);
    screen.harness.drag_at(point);
    screen.harness.drop_at(point);
    screen.settle();
}

#[test]
fn the_moment_of_a_task_opens_the_recording_at_its_line_and_plays_nothing() {
    let mut screen = Screen::new(true);
    let call = long_call(&mut screen);
    // The summary was the part of a recording that was looked at last.
    screen.app().tab = Tab::Summary;
    overview(&mut screen);
    assert_eq!(
        listed_tasks(&screen),
        [("Долгий созвон, 22.12.2026".to_owned(), vec![open("Собрать ежевику [43:43]"), open("Сварить варенье")])]
    );

    // The moment stands at the end of the words of its task.
    let words = screen.harness.query_all_by_label_contains("Собрать ежевику").next().unwrap().rect();
    click_at(&mut screen, pos2(words.right() - 14.0, words.center().y));
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(call.id.clone()), Tab::Text));
    // The line of that moment is in the window, far below the beginning, and lit as the line that the sound is at.
    let line = screen.harness.get_by_label_contains("ежевика").rect();
    let (top, bottom) = (place(&screen, "Текст").bottom(), place(&screen, "Место в записи").top());
    assert!(top <= line.top() && line.bottom() <= bottom, "the line can be seen as a whole: {line:?}");
    assert!(!screen.shows("Строка 0:"), "and the beginning of the call cannot");
    assert!(screen.picture().dots(line.expand2(vec2(40.0, 4.0)), is(0x333333)) > 500, "the line is lit");
    // The sound stands at that moment and waits: nothing has begun to play.
    let stands = position(&screen).unwrap();
    assert!((stands - 2623.0 / 3600.0).abs() < 1e-6, "{stands}");
    assert!(screen.has("Слушать") && !screen.has("Пауза"));
    // A click on the words of a task, beside the moment, leads nowhere.
    overview(&mut screen);
    let words = screen.harness.query_all_by_label_contains("Собрать ежевику").next().unwrap().rect();
    click_at(&mut screen, pos2(words.left() + 20.0, words.center().y));
    assert_eq!(screen.app().view(), View::Overview);

    // The name of the recording above its tasks opens it where the tasks come from.
    screen.click("Долгий созвон, 22.12.2026");
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(call.id), Tab::Summary));
    assert!(screen.shows("Сварить варенье"));
}

// Nothing to count

/// The words that stand in the middle of a screen that has nothing to show.
fn shows_all(screen: &mut Screen, words: &[&str]) {
    for words in words {
        assert!(screen.shows(words), "the screen says {words:?}");
    }
}

#[test]
fn an_empty_library_says_what_the_overview_is_for_and_leads_to_the_first_call() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    for entry in 1..=7 {
        library.delete(&id(entry)).unwrap();
    }
    screen.act(Action::OpenLibrary);
    overview(&mut screen);
    shows_all(&mut screen, &["Здесь появится обзор записей", "Запишите созвон или перетащите файл в окно"]);
    assert!(!screen.has("По дням") && !screen.shows("Открытые задачи"), "no numbers of nothing");
    screen.click("Записать созвон");
    assert_eq!(screen.app().view(), View::Live);
    assert!(screen.has("Начать запись"));

    // A folder without recordings says so by its name, and a call that is begun from there goes into it. A folder
    // that was just made is the chosen one.
    screen.act(Action::CreateFolder { parent: None, name: "Клиенты".into() });
    overview(&mut screen);
    shows_all(&mut screen, &["В папке «Клиенты» пока нет записей", "Запишите созвон или перетащите файл в окно"]);
    screen.click("Записать созвон");
    let folder = screen.app().meta.folders.iter().find(|folder| folder.name == "Клиенты").unwrap().id.clone();
    assert_eq!((screen.app().view(), screen.app().settings.call_folder.clone()), (View::Live, Some(folder)));
}

#[test]
fn a_period_without_recordings_says_so_and_offers_all_time() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    // Only the interview of the end of November is left.
    for entry in 1..=6 {
        library.delete(&id(entry)).unwrap();
    }
    screen.act(Action::OpenLibrary);
    overview(&mut screen);
    assert_eq!(tile(&screen, "Записи"), "Записи: 1, созвонов среди них нет, +1 к предыдущим 30 дням");
    choose_period(&mut screen, "7 дней");
    shows_all(&mut screen, &["За последние 7 дней записей нет", "Раньше записи"]);
    // The tiles say the same in numbers, and there is no chart of nothing.
    assert_eq!(tiles(&screen)[..3], ["Записи: 0", "Время: —", "Я говорю: —, нет записи обеих сторон"]);
    assert!(!screen.has("По дням") && !screen.has("По проектам") && bars(&screen).is_empty());
    // The tasks do not depend on the period, so their place stays.
    assert!(screen.has("Открытые задачи") && screen.has("за всё время"));

    screen.click("Показать всё время");
    counted(&mut screen);
    assert_eq!(chosen_period(&screen), ["Всё время"]);
    assert_eq!(bar_words(&screen), ["Ноябрь 2026: 1 запись, 21 мин", "Декабрь 2026: записей нет"]);
    assert!(!screen.shows("За последние"));
    // The one recording that is left lies in no folder. Rows by project would have nothing to tell apart.
    assert!(!screen.has("По проектам") && rows(&screen).is_empty());
}

#[test]
fn without_summaries_the_overview_says_where_tasks_come_from_and_offers_to_connect_a_model() {
    let mut screen = Screen::new(true);
    overview(&mut screen);
    // No model is connected: that is said, with the way to the settings.
    shows_all(&mut screen, &["Итогов пока нет", "Задачи берутся из итогов записей, а итоги собирает нейросеть."]);
    assert!(screen.shows("Сейчас она не подключена") && listed_tasks(&screen).is_empty());
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: —, итогов пока нет");
    assert!(screen.has("Открытые задачи") && !screen.shows("Открытые задачи: 0"), "no number without a summary");
    screen.click("Подключить");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
    screen.act(Action::OpenSettings(None));

    // With a model there is nothing to connect, and the words say where a summary is made.
    connected(&mut screen);
    screen.settle();
    shows_all(&mut screen, &["Итогов пока нет", "соберите итоги на вкладке «Итоги»"]);
    assert!(!screen.has("Подключить") && !screen.shows("не подключена"));

    // Summaries without a task, and then summaries whose tasks are all done: neither is the same as no summary.
    sum_up(&mut screen, 2, "## Кратко\nПоговорили о планировании недели.");
    counted(&mut screen);
    shows_all(&mut screen, &["Открытых задач нет", "В итогах этих записей задач нет."]);
    assert_eq!(tile(&screen, "Открытые задачи"), "Открытые задачи: 0, за всё время");
    assert!(screen.has("Открытые задачи: 0") && !screen.shows("Итогов пока нет"));
    sum_up(&mut screen, 3, "- [x] Записать идею");
    counted(&mut screen);
    shows_all(&mut screen, &["Открытых задач нет", "Все задачи из итогов отмечены."]);
    assert!(listed_tasks(&screen).is_empty());
}

/// A count that waits until the test lets it go on. Only one test uses it.
static GATE: AtomicBool = AtomicBool::new(false);
static COUNTS: AtomicUsize = AtomicUsize::new(0);

fn slow(job: &Job) -> Numbers {
    COUNTS.fetch_add(1, Ordering::SeqCst);
    // Not for ever: a window that waited for its numbers on its own thread would hang the test, when it should
    // fail it.
    let start = Instant::now();
    while !GATE.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(2));
    }
    echo_core::overview::count(job.entries.iter().map(|entry| entry.as_ref()), &job.meta, &job.question)
}

/// Two thousand calls of a hundred lines each, one on every evening of the last five and a half years, and each
/// with a summary that leaves a task open.
fn two_thousand() -> Vec<Arc<Entry>> {
    use jiff::ToSpan as _;
    let today: jiff::civil::Date = "2026-12-22".parse().unwrap();
    let recording = |number: u32| {
        let day = today.saturating_sub(i64::from(number).days());
        let call =
            call(10_000 + number, &format!("Созвон {number}.m4a"), &format!("{day}T15:00:00.000Z"), 1800.0, 40.0);
        let line = |index: usize| Segment {
            id: format!("{number} {index}"),
            start_time: index as f64 * 18.0,
            end_time: index as f64 * 18.0 + 10.0,
            text: format!("Строка {index}: говорим о планах на неделю и о том, кто что делает."),
            speaker: Some(if index % 5 < 2 { Speaker::Me } else { Speaker::Others }),
        };
        let call = Entry { segments: (0..100).map(line).collect(), ..call };
        Arc::new(with_notes(call, &format!("## Задачи\n- [ ] Дело номер {number} [05:00]\n- [x] Готово")))
    };
    (0..2000).map(recording).collect()
}

/// The numbers are counted on a thread of their own, once for every change and not with every picture.
#[test]
fn a_library_of_two_thousand_recordings_does_not_hold_up_the_window() {
    let mut screen = Screen::new(true);
    overview(&mut screen);
    let small = "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням";
    assert_eq!(tile(&screen, "Записи"), small);

    // The library grows to two thousand recordings, and counting them takes as long as the test likes.
    screen.app().overview.count = slow;
    screen.app().entries = two_thousand();
    let start = Instant::now();
    screen.harness.run_steps(30);
    assert!(start.elapsed() < Duration::from_secs(10), "thirty pictures took {:?}", start.elapsed());
    assert!(screen.app().overview.is_counting(), "the count is still going on");
    assert_eq!(tile(&screen, "Записи"), small, "the last numbers stay on the screen meanwhile");
    // The thread of the count may need a moment to begin on a busy computer.
    screen.wait("the count to begin", |_| COUNTS.load(Ordering::SeqCst) > 0);
    screen.harness.run_steps(30);
    assert_eq!(COUNTS.load(Ordering::SeqCst), 1, "asked for once, and not with every picture");
    // The window can be used: the period changes at once, and the old count does not hold the new one up for good.
    screen.click("7 дней");
    assert_eq!(chosen_period(&screen), ["7 дней"]);
    assert_eq!(tile(&screen, "Записи"), small);

    GATE.store(true, Ordering::SeqCst);
    counted(&mut screen);
    assert_eq!(
        tiles(&screen),
        [
            "Записи: 7, как в предыдущие 7 дней",
            "Время: 3 ч 30 мин, в среднем 30 мин",
            "Я говорю: 40%, в 7 созвонах",
            "Открытые задачи: 2000, из 2000 записей, за всё время",
        ]
    );
    choose_period(&mut screen, "Всё время");
    assert_eq!(tile(&screen, "Записи"), "Записи: 2000");
    assert_eq!(tile(&screen, "Время"), "Время: 1000 ч, в среднем 30 мин");
    assert!(screen.has("показаны последние 24 месяца") && bars(&screen).len() == 24);

    // Nothing changes any more, and nothing is counted any more: every picture shows the numbers that are there.
    let counts = COUNTS.load(Ordering::SeqCst);
    let start = Instant::now();
    screen.harness.run_steps(60);
    assert!(start.elapsed() < Duration::from_secs(20), "sixty pictures took {:?}", start.elapsed());
    assert_eq!(COUNTS.load(Ordering::SeqCst), counts, "sixty pictures, and no count");
    // Only so many recordings with tasks are drawn. The rest wait behind a button, thirty at a time.
    assert_eq!(listed_tasks(&screen).len(), 30);
    assert_eq!(listed_tasks(&screen)[0], ("Созвон 0, 22.12.2026".to_owned(), vec![open("Дело номер 0 [05:00]")]));
    screen.harness.get_by_label("Ещё 30 записей").scroll_to_me();
    screen.settle();
    screen.click("Ещё 30 записей");
    assert_eq!(listed_tasks(&screen).len(), 60);
    assert_eq!(COUNTS.load(Ordering::SeqCst), counts);
}

/// A count that goes on only while the test lets it. Only one test uses it.
static MAY_COUNT: AtomicBool = AtomicBool::new(false);

fn patient(job: &Job) -> Numbers {
    // Not for ever: a window that waited for its numbers on its own thread would hang the test, when it should
    // fail it.
    let start = Instant::now();
    while !MAY_COUNT.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(2));
    }
    echo_core::overview::count(job.entries.iter().map(|entry| entry.as_ref()), &job.meta, &job.question)
}

#[test]
fn a_library_that_is_still_being_read_says_so_and_so_does_a_count_that_takes_long() {
    let mut screen = Screen::new(true);
    screen.app().overview.zone = Some(moscow());
    // The library has not answered yet. The list may be put away, so the overview says it itself.
    screen.app().access = Access::Opening(None);
    screen.click("Обзор");
    assert!(screen.has("Открываю библиотеку…") && !screen.shows("Записи: "));
    screen.app().sidebar.collapsed = true;
    screen.settle();
    assert!(screen.has("Открываю библиотеку…"));
    // It cannot be read at all: the reason is on the screen.
    screen.app().access = Access::Closed("нет доступа к папке".into());
    screen.settle();
    assert!(screen.has("Echo не может открыть библиотеку") && screen.has("нет доступа к папке"));
    assert!(!screen.has("Открываю библиотеку…"));

    // It is open, and its recordings are counted for the first time, by a thread that takes its time.
    screen.app().overview.count = patient;
    screen.app().access = Access::Open;
    screen.harness.run_steps(8);
    assert!(screen.has("Считаю записи…") && screen.app().overview.is_counting());
    assert!(!screen.shows("Записи: ") && !screen.has("Открываю библиотеку…"));
    MAY_COUNT.store(true, Ordering::SeqCst);
    counted(&mut screen);
    assert!(!screen.has("Считаю записи…"));
    let seven = "Записи: 7, из них 1 созвон, +7 к предыдущим 30 дням";
    assert_eq!(tile(&screen, "Записи"), seven);

    // Another library is opened. Until it is counted, nothing that was counted in the old one is shown for it.
    MAY_COUNT.store(false, Ordering::SeqCst);
    let library = screen.app().library.clone();
    for entry in 1..=6 {
        library.delete(&id(entry)).unwrap();
    }
    screen.act(Action::OpenLibrary);
    // The library is read again on another thread, and the count begins when it is there.
    screen.wait("the count of the new library", |app| app.access == Access::Open && app.overview.is_counting());
    assert!(screen.app().overview.is_counting() && screen.has("Считаю записи…"));
    assert!(!screen.shows("Записи: "), "the numbers of the old library are gone");
    MAY_COUNT.store(true, Ordering::SeqCst);
    counted(&mut screen);
    assert_eq!(tile(&screen, "Записи"), "Записи: 1, созвонов среди них нет, +1 к предыдущим 30 дням");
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
fn in_the_smallest_window_nothing_of_the_overview_lies_on_anything_else_in_any_language() {
    for navigation in BOTH {
        for (language, code, _) in Language::ALL {
            let what = format!("{navigation:?} {code}");
            // The dark theme with the navigation on the left, and the light one with it at the top.
            let dark = navigation == Navigation::Left;
            let mut screen = Screen::with_navigation(dark, common::installed(), navigation);
            screen.app().language = language;
            screen.app().overview.zone = Some(moscow());
            let t = language.strings();
            season::season(&mut screen);
            // A call goes on meanwhile, so the strip takes its part of the window as well.
            screen.app().live = Some(talking(3_600 + 754));
            screen.harness.set_size(MIN_SIZE);
            // The time of the call makes its tab wider, and the tabs after it move along.
            screen.settle();
            screen.click(&t.mode_overview);
            counted(&mut screen);

            let modes = [t.mode_records.as_str(), &t.mode_live, &t.mode_media, &t.mode_overview];
            let theme = if dark { &t.light_mode } else { &t.dark_mode };
            let tools = [t.hide_sidebar.as_str(), &t.open_library, theme, &t.settings, &t.choose_project];
            let strip = [t.call_running.as_str(), &t.on_top, &t.stop];
            let about = fill(&t.named_value, &[("name", &t.mode_overview), ("value", &t.all_records)]);
            let periods = [t.period_week.as_str(), &t.period_month, &t.period_all];
            let head = [&[about.as_str()][..], &periods[..]].concat();
            let chart = [t.overview_by_days.as_str(), &t.speaker_me, &t.speaker_others, &t.overview_unsplit];
            let mut all = parts(&screen, &[&modes[..], &tools[..], &strip[..], &head[..], &chart[..]].concat());
            // The four tiles, by the names that their sentences begin with.
            let titles = [&t.overview_recordings, &t.overview_time, &t.overview_i_speak, &t.overview_open_tasks];
            for title in titles {
                let beginning = fill(&t.named_value, &[("name", title), ("value", "")]);
                let tiles: Vec<Rect> = said(&screen, &[beginning.trim_end()])
                    .into_iter()
                    .map(|(place, _)| place)
                    .filter(|place| place.height() >= 100.0)
                    .collect();
                assert_eq!(tiles.len(), 1, "{what}: one tile is called {title}");
                all.push((title.clone(), tiles[0]));
            }
            // Under the head stand the tiles, in one row, and under them the chart.
            let tiles: Vec<Rect> = all[all.len() - 4..].iter().map(|(_, place)| *place).collect();
            assert!(tiles.windows(2).all(|pair| pair[0].right() < pair[1].left() && pair[0].top() == pair[1].top()));
            assert!(
                tiles.iter().all(|tile| tile.height() == tiles[0].height() && tile.width() >= 168.0),
                "{what}: {tiles:?}"
            );
            apart(&format!("{what}, the numbers"), &all, MIN_SIZE);
            if navigation == Navigation::Top {
                // In the bar the fourth tab leaves the project chooser its air, and room to be read.
                let (tab, chooser) = (place(&screen, &t.mode_overview), place(&screen, &t.choose_project));
                assert!(tab.right() + 16.0 <= chooser.left() + 0.5, "{what}: {tab:?} {chooser:?}");
                assert!(chooser.width() >= 120.0, "{what}: the chooser can be read: {chooser:?}");
            }
            // The head is one row: the name of the mode with the chosen folder, and then the three periods.
            let row = parts(&screen, &head);
            assert!(row.windows(2).all(|pair| pair[0].1.right() < pair[1].1.left()), "{what}: {row:?}");
            assert!(row[3].1.right() <= MIN_SIZE.x - 24.0 + 0.5, "{what}: {row:?}");
            // The legend stands in the row of the title of the chart while there is room, and under it otherwise.
            let legend = parts(&screen, &chart);
            assert!(legend[1..].windows(2).all(|pair| pair[0].1.right() < pair[1].1.left()), "{what}: {legend:?}");
            // Thirty bars side by side, and each of them between the edges of the screen.
            let days = bars_of(&screen, language);
            assert_eq!(days.len(), 30, "{what}");
            assert!(days.windows(2).all(|pair| pair[0].right() <= pair[1].left() + 0.5), "{what}: {days:?}");
            assert!(days[0].left() >= tiles[0].left() && days[29].right() <= tiles[3].right() + 0.5, "{what}");
            assert!(days[0].top() > legend[0].1.bottom() - 0.5, "{what}: the bars begin under their title");

            // Further down: the rows by project, and the tasks, which stand under the numbers in a narrow window.
            let all_time = t.overview_all_time.as_str();
            screen.harness.get_by_label(all_time).scroll_to_me();
            screen.settle();
            let open = fill(&t.named_value, &[("name", &t.overview_open_tasks), ("value", "7")]);
            let tasks = parts(&screen, &[open.as_str(), all_time]);
            assert!(tasks[0].1.right() < tasks[1].1.left(), "{what}: {tasks:?}");
            assert!(tasks[0].1.left() >= tiles[0].left() - 0.5 && tasks[1].1.right() <= tiles[3].right() + 0.5);
            let mut lower = parts(&screen, &modes);
            lower.extend(tasks);
            lower.extend(parts(&screen, &strip));
            apart(&format!("{what}, the tasks"), &lower, MIN_SIZE);
            // The recordings with tasks follow, each as wide as the numbers above them and none beside another.
            let heads = listed_tasks(&screen);
            assert_eq!(heads.len(), 5, "{what}");
            let first = screen.harness.get_by_label(&heads[0].0).rect();
            assert!(first.left() >= tiles[0].left() && first.right() <= tiles[3].right() + 0.5, "{what}: {first:?}");
        }
    }
}

/// The places of the bars in any language: what is read aloud there begins with a day of the week, and with
/// whatever the language writes between that and the day of the month.
fn bars_of(screen: &Screen, language: Language) -> Vec<Rect> {
    let t = language.strings();
    let after = t.overview_day.split("{weekday}").nth(1).and_then(|rest| rest.split("{day}").next()).unwrap();
    let days: Vec<String> = t.weekdays_short.split('|').map(|day| format!("{day}{after}")).collect();
    let beginnings: Vec<&str> = days.iter().map(String::as_str).collect();
    let mut bars: Vec<Rect> = said(screen, &beginnings).into_iter().map(|(place, _)| place).collect();
    bars.sort_by(|one, other| one.left().total_cmp(&other.left()));
    bars
}
