//! "Разбор", the fourth part of a recording: how a call went. The stand-in for Claude Code points at the moments, as
//! `common/talks.rs` tells it to. What is counted, how a quote is found and how the score adds up is tested in
//! `echo_core::analysis`.

mod common;
#[path = "common/season.rs"]
mod season;
#[path = "common/talks.rs"]
mod talks;

use std::time::{Duration, Instant};

use common::{Screen, connected, id};
use echo::EchoApp;
use echo::analysis::{Reading, Trouble};
use echo::app::{Access, Action, MIN_SIZE, Mode, View};
use echo::i18n::{Language, fill};
use echo::settings_window::Section;
use echo::study::Tab;
use echo_ai::chat::Problem;
use echo_core::analysis::{Analysis, Kind};
use echo_core::queue::{Event, Source};
use echo_core::settings::{Models, Navigation, Settings};
use echo_core::{Entry, Segment, Speaker};
use egui::accesskit::Role;
use egui::{Key, Rect};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const DAY: &str = "2026-12-22T10:00:00.000Z";

/// Puts made-up calls into the library behind the back of the window, each with an empty file where its sound would
/// be, so that the player is there. Nothing is ever played: a test that plays puts a made-up player in its place.
fn add(screen: &mut Screen, calls: Vec<Entry>) {
    let library = screen.app().library.clone();
    for call in &calls {
        library.add(call).unwrap();
        std::fs::write(library.media_dir().join(format!("{}.m4a", call.id)), "").unwrap();
    }
    screen.act(Action::OpenLibrary);
    screen.wait("the library", |app| app.access == Access::Open);
}

/// Opens a recording at its analysis, by clicking.
fn open(screen: &mut Screen, number: u32) {
    screen.act(Action::Show(View::Entry(id(number))));
    screen.click("Разбор");
    assert_eq!(screen.app().tab, Tab::Analysis);
}

/// The model that is looking at a recording, or has given up.
fn reading(app: &EchoApp, number: u32) -> Option<&Reading> {
    app.studies.get(&id(number)).and_then(|study| study.analysis.as_ref())
}

/// What the library holds of the analysis of a recording.
fn kept(screen: &mut Screen, number: u32) -> Option<Analysis> {
    screen.app().library.entry(&id(number)).unwrap().analysis
}

/// Waits until a model has looked at a recording, the window has what it found, and the library has the same.
fn analysed(screen: &mut Screen, number: u32) -> Analysis {
    let shown = |app: &EchoApp| app.entry(&id(number)).and_then(|entry| entry.analysis.clone());
    screen.wait("the analysis", |app| reading(app, number).is_none() && shown(app).is_some());
    let found = shown(screen.app());
    // The library is written on a thread of its own. It is read here only now: a long recording takes a while.
    screen.wait("the library", |app| app.library.entry(&id(number)).is_ok_and(|entry| entry.analysis == found));
    found.unwrap()
}

/// Everything on the screen that is painted and read aloud, from the top.
fn said(screen: &Screen) -> Vec<String> {
    let mut texts: Vec<(f32, f32, String)> = screen
        .harness
        .query_all_by_role(Role::Label)
        .map(|node| {
            let text = node.accesskit_node().value().or_else(|| node.accesskit_node().label()).unwrap_or_default();
            (node.rect().top(), node.rect().left(), text)
        })
        .collect();
    texts.sort_by(|one, other| one.0.total_cmp(&other.0).then(one.1.total_cmp(&other.1)));
    texts.into_iter().map(|(.., text)| text).collect()
}

/// The quotes of the moments that are listed, from the top.
fn quotes(screen: &Screen) -> Vec<String> {
    said(screen).into_iter().filter(|text| text.starts_with('«') && text.ends_with('»')).collect()
}

/// The number at the end of a sentence such as "Напряжение: 5, +72", with its sign.
fn points(sentence: &str) -> i32 {
    let number = sentence.rsplit([' ', ',']).next().unwrap_or_default().replace('\u{2212}', "-");
    number.trim_start_matches('+').parse().unwrap_or_else(|_| panic!("no number at the end of {sentence:?}"))
}

/// Makes the window high enough to show a whole page at once. What is scrolled out of sight can be read by a
/// test, and cannot be clicked.
fn tall(screen: &mut Screen) {
    screen.harness.set_size(egui::vec2(1300.0, 2100.0));
    screen.settle();
}

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

/// How far the sound is into the recording, from 0 to 1, as the player under the page says.
fn position(screen: &Screen) -> f64 {
    screen.harness.get_by_label("Место в записи").accesskit_node().numeric_value().unwrap()
}

// The tab and the score

#[test]
fn the_analysis_is_the_fourth_part_of_a_recording_with_a_score_whose_parts_add_up() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    add(&mut screen, vec![talks::analysed(talks::tense(301, "Созвон о сроках", DAY), &talks::TENSE_MOMENTS)]);
    screen.act(Action::Show(View::Entry(id(301))));
    // After the three that were there, in their row.
    let tabs = ["Текст", "Итоги", "Вопросы", "Разбор"].map(|tab| place(&screen, tab));
    assert!(
        tabs.windows(2).all(|pair| pair[0].right() <= pair[1].left() && pair[0].top() == pair[1].top()),
        "{tabs:?}"
    );
    screen.click("Разбор");
    assert_eq!(screen.app().tab, Tab::Analysis);

    // The number, its word, and that it is an estimate and no diagnosis.
    let texts = said(&screen);
    assert!(texts.contains(&"Напряжённость: 71 из 100, Напряжённо".to_owned()), "{texts:?}");
    assert!(screen.shows("Оценка по словам и по тому, как шёл разговор. Не диагноз: голос не оценивается."));
    assert!(screen.shows("Claude Opus, 22.12.2026"), "who has looked, and when");
    // What it is made of, each part with how many there were and what they count for.
    let parts = ["Напряжение: 5, +72", "Возражения: 2, +9", "Перебивания: 3, +2", "Разрядка: 2, \u{2212}12"];
    for part in parts {
        assert!(texts.iter().any(|text| text == part), "{part}: {texts:?}");
    }
    // They add up to the number above them, on the screen as in the core.
    assert!(texts.contains(&"Итого: 71".to_owned()));
    assert_eq!(parts.iter().map(|part| points(part)).sum::<i32>(), 71);
    let entry = screen.app().entry(&id(301)).unwrap().clone();
    assert_eq!(echo_core::analysis::score_of(&entry).map(|score| score.total), Some(71));

    // The moments in the order of the call, each with its time, who said it, its kind and how much it weighs.
    let listed = quotes(&screen);
    assert_eq!(listed.len(), 11);
    assert_eq!(listed[0], "«Сегодня среда, и их всё ещё нет»");
    assert_eq!(listed[6], "«Если в январе снова будет сдвиг, мы уйдём к другим»");
    assert!(texts.contains(&"Собеседники · напряжение, сильно".to_owned()), "{texts:?}");
    assert!(texts.contains(&"Я · разрядка, слегка".to_owned()), "{texts:?}");
    assert!(screen.shows("условие с угрозой ухода"), "and why it counts");
    // A quote that nobody has said is not among them, and the page says that one was thrown away.
    assert!(!screen.shows("Это просто безобразие"));
    assert!(screen.shows("Названо моделью, но в тексте не найдено и отброшено: 1."));
}

#[test]
fn what_the_two_tracks_say_is_counted_without_a_model_and_what_cannot_be_said_is_no_zero() {
    let mut screen = Screen::new(true);
    // The beginning of a call: a minute of it, with three answers of mine.
    let short = talks::calm(303, "Сверка каталога", DAY);
    let short = Entry { segments: short.segments[..6].to_vec(), audio_duration: Some(71.0), ..short };
    let calls = vec![talks::tense(301, "Созвон о сроках", DAY), talks::one_sided(302, "Заметки вслух", DAY), short];
    add(&mut screen, calls);
    // No model is connected: the tiles are there all the same.
    open(&mut screen, 301);
    let texts = said(&screen);
    for tile in [
        "Я говорю: 58%, Собеседники 42%",
        "Перебивания: я перебиваю 0, меня перебивают 3",
        "Самый длинный монолог: 59 с, Я, с 01:51",
        "Темп, слов в минуту: Я 50, Собеседники 52",
    ] {
        assert!(texts.iter().any(|text| text == tile) || screen.has(tile), "{tile}: {texts:?}");
    }
    assert!(screen.shows("Пауза перед моим ответом: 2,0 с, половина моих ответов начинается раньше"));
    // The longest stretch of one side is a way into the text: its line, lit, and no sound.
    screen.click("Самый длинный монолог: 59 с, Я, с 01:51");
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(301)), Tab::Text));
    assert!((position(&screen) - 111.0 / 508.0).abs() < 1e-6, "{}", position(&screen));
    assert!(screen.has("Слушать") && !screen.has("Пауза"), "nothing plays");

    // In a minute nobody has talked for a minute, and three answers say nothing about a habit. The tiles say why
    // they have no number, and none of them says zero.
    open(&mut screen, 303);
    let texts = said(&screen);
    for tile in ["Темп, слов в минуту: меньше минуты речи", "Пауза перед моим ответом: меньше пяти ответов"]
    {
        assert!(texts.iter().any(|text| text == tile), "{tile}: {texts:?}");
    }
    assert!(texts.iter().any(|text| text.starts_with("Я говорю: ")), "what can be said is said: {texts:?}");

    // One side alone has nobody to share the talking with: the page says so, and shows no tile with a zero.
    open(&mut screen, 302);
    assert!(screen.shows("Записана одна сторона разговора, поэтому доли, перебивания и паузы посчитать нельзя."));
    assert!(!screen.shows("Перебивания:") && !screen.shows("Я говорю:"));
    // A file does not say who talks.
    open(&mut screen, 2);
    assert!(screen.shows("В файле не видно, кто говорит, поэтому доли, перебивания и паузы посчитать нельзя."));
}

// A model looks

/// A call as the queue hands it over: first with the text that was written down on the way, then with the exact one.
fn written(screen: &mut Screen, call: &Entry) -> String {
    screen.app().library.add(call).unwrap();
    let session = screen.app().add_session_for_test(&call.file_name, Source::Entry(Box::new(call.clone())));
    screen.app().on_event(&session, Event::Written(Box::new(call.clone())));
    screen.settle();
    session
}

fn exact(screen: &mut Screen, session: &str, call: &Entry) {
    screen.app().on_event(session, Event::Done(Box::new(call.clone())));
    screen.settle();
}

#[test]
fn a_call_is_analysed_by_itself_once_its_exact_text_is_there() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // Summaries have tests of their own.
    screen.app().settings.ai.auto_summary = false;
    let call = talks::tense(301, "Созвон сам по себе", DAY);
    talks::the_model_finds("Созвон сам по себе", &talks::answer(&call, &talks::TENSE_MOMENTS));
    // The text of the call as it was written down on the way is not what stays: nobody looks for quotes in it.
    let session = written(&mut screen, &call);
    assert!(reading(screen.app(), 301).is_none());
    open(&mut screen, 301);
    assert!(screen.shows("Точный текст ещё пишется. Разбор начнётся, когда он будет готов"));
    assert!(!screen.has("Разобрать") && screen.shows("Перебивания:"), "what is counted is there meanwhile");

    exact(&mut screen, &session, &call);
    let analysis = analysed(&mut screen, 301);
    assert_eq!((analysis.moments.len(), analysis.unfound), (11, 1));
    assert_eq!(analysis.model, "Claude Opus", "the model of the summaries has looked");
    assert_eq!(analysis.moments[6].quote, "Если в январе снова будет сдвиг, мы уйдём к другим");
    assert_eq!((analysis.moments[6].at, analysis.moments[6].who), (228.0, Some(Speaker::Others)));
    // And the page shows it.
    open(&mut screen, 301);
    assert!(screen.shows("Напряжённость: 71 из 100, Напряжённо") && quotes(&screen).len() == 11);
}

#[test]
fn a_call_is_analysed_while_nobody_looks_at_it() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().settings.ai.auto_summary = false;
    let call = talks::calm(301, "Созвон за спиной", DAY);
    talks::the_model_finds("Созвон за спиной", &format!("(wait)\n{}", talks::answer(&call, &talks::CALM_MOMENTS)));
    let session = written(&mut screen, &call);
    // Another recording is open when the exact text arrives, and then another mode.
    screen.act(Action::Show(View::Entry(id(1))));
    exact(&mut screen, &session, &call);
    assert!(reading(screen.app(), 301).is_some() && screen.app().view() == View::Entry(id(1)));
    screen.click("Обзор");
    let analysis = analysed(&mut screen, 301);
    assert_eq!(analysis.moments.len(), 2);
    assert_eq!(screen.app().mode, Mode::Overview, "and nobody is pulled anywhere");
}

#[test]
fn the_summary_and_the_analysis_of_a_call_are_made_side_by_side_and_neither_takes_the_other_away() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let call = talks::tense(301, "Созвон с итогами", DAY);
    talks::the_model_finds("Созвон с итогами", &talks::answer(&call, &talks::TENSE_MOMENTS[..4]));
    screen.app().library.add(&call).unwrap();
    let session = screen.app().add_session_for_test(&call.file_name, Source::Entry(Box::new(call.clone())));
    // Both switches are on, as on a new computer: two conversations begin with the exact text.
    exact(&mut screen, &session, &call);
    screen.wait("both", |app| {
        app.library.entry(&id(301)).is_ok_and(|entry| entry.summary.is_some() && entry.analysis.is_some())
    });
    // In the library, and in the window that has taken them in one after the other.
    for entry in [screen.app().library.entry(&id(301)).unwrap(), Entry::clone(screen.app().entry(&id(301)).unwrap())] {
        assert!(entry.summary.is_some_and(|summary| !summary.text.is_empty()));
        assert_eq!(entry.analysis.map(|analysis| analysis.moments.len()), Some(4));
        assert_eq!(entry.segments.len(), call.segments.len());
    }
}

#[test]
fn the_model_of_the_summaries_is_asked_with_little_effort_about_the_call_and_what_belongs_to_it_from_the_project() {
    let documents = tempfile::tempdir().unwrap();
    let offer = "Прототип каталога: 12 рабочих дней, 180 000 рублей. Макеты готовит Марина в Figma.\n\n".repeat(3);
    let parking = "Шлагбаум во дворе открывается по пропуску, гостевые места слева от въезда.\n\n".repeat(400);
    std::fs::write(documents.path().join("Предложение.txt"), offer).unwrap();
    std::fs::write(documents.path().join("Парковка.txt"), parking).unwrap();
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // Every job has a model of its own here, so that it shows whose job this is.
    let models = Models { hints: Some("opus".into()), summary: Some("sonnet".into()), answers: Some("haiku".into()) };
    screen.app().settings.ai.models.insert("claude".into(), models);
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Заказ выпечки онлайн".into(), vec![documents.path().to_owned()]).unwrap();
    let call = Entry { folder_id: Some(id(901)), ..talks::tense(301, "Созвон в проекте", DAY) };
    talks::the_model_finds("Созвон в проекте", &talks::answer(&call, &talks::TENSE_MOMENTS[..3]));
    add(&mut screen, vec![call]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    let analysis = analysed(&mut screen, 301);
    assert_eq!((analysis.moments.len(), analysis.model.as_str()), (3, "Claude Sonnet"));

    // Asked once, in a conversation of its own.
    let asked = talks::asked_about("Созвон в проекте");
    assert_eq!(asked.len(), 1);
    let asked = &asked[0];
    assert!(
        asked.arguments.contains("--effort low") && asked.arguments.contains("--model sonnet"),
        "{}",
        asked.arguments
    );
    assert_eq!(asked.instructions.trim(), echo_ai::prompts::ANALYSIS.trim());
    // The lines with their moments and their sides, as a quote has to name them.
    let told = &asked.message;
    assert!(told.contains("[00:14] Others: Мы ждали макеты каталога в пятницу."), "{told}");
    assert!(told.contains("[00:27] Me: Да, это наша задержка, извините."), "{told}");
    // From the project what belongs to the call, and not the rest of its documents.
    assert!(told.contains("Заказ выпечки онлайн") && told.contains("12 рабочих дней"), "{told}");
    assert!(!told.contains("Шлагбаум"), "nobody has spoken about the yard");
    assert!(told.len() < 20_000, "{} bytes", told.len());
    // And the reasons are asked for in the language of the call.
    assert!(told.trim_end().ends_with("Point at the moments of this call. Write every \"why\" in Russian."), "{told}");
}

#[test]
fn a_call_is_not_analysed_by_itself_without_the_switch_without_a_model_or_when_it_is_a_file() {
    let call = |number: u32| talks::tense(number, "Созвон без спроса", DAY);
    talks::the_model_finds("Созвон без спроса", &talks::answer(&call(301), &talks::TENSE_MOMENTS));
    // The switch is off.
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().settings.ai.auto_summary = false;
    screen.app().settings.ai.auto_analysis = false;
    let session = written(&mut screen, &call(301));
    exact(&mut screen, &session, &call(301));
    assert!(reading(screen.app(), 301).is_none() && kept(&mut screen, 301).is_none());
    // It can still be asked for.
    open(&mut screen, 301);
    assert!(screen.shows("Разбора ещё нет") && screen.has("Разобрать"));

    // No model is connected.
    let mut screen = Screen::new(true);
    let session = written(&mut screen, &call(302));
    exact(&mut screen, &session, &call(302));
    assert!(reading(screen.app(), 302).is_none() && kept(&mut screen, 302).is_none());

    // A file is nobody's call. It is analysed when somebody asks.
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().settings.ai.auto_summary = false;
    let file = Entry { kind: None, ..call(303) };
    let session = written(&mut screen, &file);
    exact(&mut screen, &session, &file);
    assert!(reading(screen.app(), 303).is_none() && kept(&mut screen, 303).is_none());
}

#[test]
fn the_moments_arrive_one_by_one_and_the_score_waits_for_the_last() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let call = talks::tense(301, "Созвон с паузами", DAY);
    // Two moments, a while of nothing, and the rest.
    let lines = talks::answer(&call, &talks::TENSE_MOMENTS);
    let (first, rest) = lines.split_at(lines.match_indices('\n').nth(1).unwrap().0);
    talks::the_model_finds("Созвон с паузами", &format!("{first}\n(wait)\n(wait)\n(wait)\n(wait){rest}"));
    add(&mut screen, vec![call]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    screen.wait("two moments", |app| reading(app, 301).is_some_and(|reading| reading.moments.len() == 2));
    // They are on the page already, on the line of the call and in the list. The score is not: it says so.
    assert!(screen.shows("Ищу моменты в тексте…") && screen.shows("Оценка появится, когда разбор закончится."));
    assert!(!screen.shows("Из чего сложилось") && !screen.shows("из 100"));
    assert_eq!(quotes(&screen), ["«Сегодня среда, и их всё ещё нет»", "«это наша задержка, извините»"]);
    assert!(!screen.has("Разобрать") && !screen.has("Разобрать заново"), "one look at a time");
    // Asked for once more behind the back of the page, the model goes on with what it has.
    screen.app().act(Action::Analyze(id(301)));
    screen.step();
    assert_eq!(reading(screen.app(), 301).map(|reading| reading.moments.len()), Some(2));
    assert!(kept(&mut screen, 301).is_none(), "nothing is kept before the last moment");

    let analysis = analysed(&mut screen, 301);
    assert_eq!(analysis.moments.len(), 11);
    assert!(screen.shows("Напряжённость: 71 из 100, Напряжённо") && !screen.shows("Ищу моменты"));
    assert_eq!(quotes(&screen).len(), 11);
}

#[test]
fn a_recording_that_is_too_long_for_the_model_is_read_in_parts_and_its_moments_are_joined() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // More than thirty hours of talk: far more than the model holds at once. Notes about its parts would have no
    // quotes.
    let phrase = |index: usize| {
        let text = match index {
            40 => "Мы ждали макеты в пятницу, а сегодня уже среда.".to_owned(),
            29_900 => "Если так пойдёт дальше, мы уйдём к другим.".to_owned(),
            _ => format!("Фраза номер {index}: обсуждаем каталог, корзину и сроки запуска подробно."),
        };
        Segment {
            id: format!("line {index}"),
            start_time: index as f64 * 4.0,
            end_time: index as f64 * 4.0 + 3.5,
            text,
            speaker: Some(if index.is_multiple_of(2) { Speaker::Others } else { Speaker::Me }),
        }
    };
    // It lies in a project, whose documents would take the room of the lines.
    let documents = tempfile::tempdir().unwrap();
    std::fs::write(documents.path().join("Предложение.txt"), "Прототип каталога: 12 рабочих дней.").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Заказ выпечки онлайн".into(), vec![documents.path().to_owned()]).unwrap();
    let call = Entry { folder_id: Some(id(901)), ..talks::tense(301, "Очень долгий созвон", DAY) };
    let call = Entry { segments: (0..30_000).map(phrase).collect(), audio_duration: Some(120_000.0), ..call };
    let moments = [
        (40, "tension", 2, "Мы ждали макеты в пятницу", "упрёк за срок"),
        (29_900, "tension", 3, "мы уйдём к другим", "условие с угрозой ухода"),
    ];
    talks::the_model_finds("Очень долгий созвон", &format!("(wait)\n{}", talks::answer(&call, &moments)));
    add(&mut screen, vec![call]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    screen.wait("the first part", |app| reading(app, 301).is_some_and(|reading| reading.part().is_some()));
    let (_, parts) = reading(screen.app(), 301).unwrap().part().unwrap();
    assert!(parts >= 3, "{parts} parts");
    assert!(screen.shows(&format!("Ищу моменты в тексте… Читаю запись: часть 1 из {parts}")));

    // Each part was asked about on its own, and what was found in the first and in the last is one list.
    let analysis = analysed(&mut screen, 301);
    let found: Vec<(f64, u8)> = analysis.moments.iter().map(|moment| (moment.at, moment.weight)).collect();
    assert_eq!(found, [(160.0, 2), (119_600.0, 3)]);
    assert_eq!(analysis.unfound, 0);
    // Every part is a conversation of its own, with lines and without the project, and no line is in two of them
    // or in none.
    let asked = talks::asked_about("Очень долгий созвон");
    assert_eq!(asked.len(), parts);
    let lines = |message: &str| message.matches("] Others: ").count() + message.matches("] Me: ").count();
    assert_eq!(asked.iter().map(|asked| lines(&asked.message)).sum::<usize>(), 30_000);
    for (part, asked) in asked.iter().enumerate() {
        assert!(lines(&asked.message) > 100 && asked.message.len() <= 1_000_000, "part {part}");
        assert!(!asked.message.contains("Заказ выпечки онлайн") && !asked.message.contains("12 рабочих дней"));
        assert!(asked.message.contains("# Recording: Очень долгий созвон, 2026-12-22"), "it still says what it is");
    }
    assert!(asked[0].message.contains("[00:00] Others: ") && asked[parts - 1].message.contains("[1999:56] Me: "));
}

// Playing, and the kinds

#[test]
fn a_click_on_a_moment_plays_the_recording_from_there_and_the_line_of_the_call_shows_where_it_stands() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    add(&mut screen, vec![talks::analysed(talks::tense(301, "Созвон о сроках", DAY), &talks::TENSE_MOMENTS)]);
    open(&mut screen, 301);
    tall(&mut screen);
    // A player without speakers and without a sound, in the place of the real one.
    screen.app().transcript.play_made_up(0.0);
    screen.settle();
    assert!(!screen.shows("Место в записи: "), "the sound has not been asked for yet");
    // The time of a moment in the list.
    screen.click("Слушать с 03:48");
    assert_eq!(screen.app().tab, Tab::Analysis, "the page stays");
    assert!((position(&screen) - 228.0 / 508.0).abs() < 1e-6, "{}", position(&screen));
    assert!(screen.has("Пауза"), "it plays");
    assert!(screen.shows("Место в записи: 03:48"), "and the line of the call has a mark there");

    // Its sign on the line of the call says the quote, and plays as well.
    let sign = "00:14, Собеседники, напряжение, заметно: «Сегодня среда, и их всё ещё нет»";
    assert_eq!(screen.harness.get_by_label(sign).accesskit_node().role(), Role::Button);
    screen.click(sign);
    assert!((position(&screen) - 14.0 / 508.0).abs() < 1e-6, "{}", position(&screen));
    // The mark stands over the sign that was clicked.
    let (mark, sign) = (screen.harness.get_by_label_contains("Место в записи: 00:14").rect(), place(&screen, sign));
    assert!((mark.center().x - sign.center().x).abs() < 1.5, "{mark:?} {sign:?}");

    // The keys reach what a click reaches: the time of a moment has the focus, and Enter plays.
    screen.harness.get_by_label("Слушать с 06:36").focus();
    screen.settle();
    screen.press(Key::Enter);
    assert!((position(&screen) - 396.2 / 508.0).abs() < 1e-6, "{}", position(&screen));
}

#[test]
fn the_keys_reach_everything_on_the_page_that_a_click_reaches() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    add(&mut screen, vec![talks::analysed(talks::tense(301, "Созвон о сроках", DAY), &talks::TENSE_MOMENTS)]);
    open(&mut screen, 301);
    tall(&mut screen);
    screen.app().transcript.play_made_up(0.0);
    screen.settle();
    // Tab goes through the window, and comes by a sign on the line of the call, the pills, the time of a moment,
    // the tile that leads into the text, and the way to a new look.
    let tile = "Самый длинный монолог: 59 с, Я, с 01:51";
    let targets = [
        "03:48, Собеседники, напряжение, сильно: «Если в январе снова будет сдвиг, мы уйдём к другим»",
        "Все 11",
        "Разрядка 2",
        "Слушать с 03:48",
        tile,
        "Разобрать заново",
    ];
    let mut reached = Vec::new();
    for _ in 0..400 {
        screen.press(Key::Tab);
        for target in targets {
            let has_focus = screen.harness.query_by_label(target).is_some_and(|node| node.is_focused());
            if has_focus && !reached.contains(&target) {
                reached.push(target);
            }
        }
        if reached.len() == targets.len() {
            break;
        }
    }
    // From the top of the page to its foot.
    assert_eq!(reached, targets);

    // And Enter does there what a click does.
    screen.harness.get_by_label("Разрядка 2").focus();
    screen.settle();
    screen.press(Key::Enter);
    assert_eq!(screen.app().analysis.filter, Some(Kind::Relief));
    screen.harness.get_by_label(targets[0]).focus();
    screen.settle();
    screen.press(Key::Enter);
    assert!((position(&screen) - 228.0 / 508.0).abs() < 1e-6, "{}", position(&screen));
    screen.harness.get_by_label(tile).focus();
    screen.settle();
    screen.press(Key::Enter);
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(301)), Tab::Text));
}

#[test]
fn the_moments_of_one_kind_are_listed_alone_when_their_pill_is_chosen() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    add(
        &mut screen,
        vec![
            talks::analysed(talks::tense(301, "Созвон о сроках", DAY), &talks::TENSE_MOMENTS),
            talks::analysed(talks::calm(302, "Сверка каталога", DAY), &talks::CALM_MOMENTS[..1]),
        ],
    );
    open(&mut screen, 301);
    // As many pills as there are kinds, each with its number, and all of them first.
    let pills = ["Все 11", "Напряжение 5", "Возражения 2", "Разрядка 2", "Договорённости 2"];
    let places = pills.map(|pill| place(&screen, pill));
    assert!(places.windows(2).all(|pair| pair[0].right() <= pair[1].left()), "{places:?}");
    let chosen = |screen: &Screen| pills.map(|pill| screen.harness.get_by_label(pill).accesskit_node().is_selected());
    assert_eq!(chosen(&screen), [Some(true), None, None, None, None]);

    screen.click("Разрядка 2");
    assert_eq!(chosen(&screen), [None, None, None, Some(true), None]);
    assert_eq!(
        quotes(&screen),
        ["«это наша задержка, извините»", "«Двадцать восьмое я подтверждаю письменно сегодня же»"]
    );
    assert_eq!(screen.app().analysis.filter, Some(Kind::Relief));
    // The line of the call keeps every sign: the choice is about the list.
    assert!(screen.has("00:14, Собеседники, напряжение, заметно: «Сегодня среда, и их всё ещё нет»"));
    screen.click("Все 11");
    assert_eq!(quotes(&screen).len(), 11);

    // Another recording has no moment of the kind that was chosen: it lists what it has. One kind needs no pills.
    screen.click("Разрядка 2");
    open(&mut screen, 302);
    assert_eq!(quotes(&screen), ["«А корзина точно будет в понедельник»"]);
    assert!(!screen.has("Все 1") && screen.app().analysis.filter.is_none());
}

// Every state

#[test]
fn without_a_model_the_page_has_what_is_counted_and_the_way_to_connect_one() {
    let mut screen = Screen::new(true);
    add(&mut screen, vec![talks::tense(301, "Созвон о сроках", DAY)]);
    open(&mut screen, 301);
    assert!(screen.shows("Трудные места ищет нейросеть, а сейчас она не подключена."));
    assert!(screen.shows("Перебивания:") && screen.shows("Ход разговора"), "counted without anybody's help");
    assert!(!screen.has("Разобрать") && !screen.shows("из 100") && !screen.shows("Моменты"));
    screen.click("Подключить");
    assert_eq!(screen.app().settings_section, Some(Section::Ai));
}

#[test]
fn a_calm_call_has_a_result_and_no_empty_page() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    // The stand-in has nothing to point at, and says so with a dash.
    add(&mut screen, vec![talks::calm(301, "Тихая сверка", DAY)]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    let analysis = analysed(&mut screen, 301);
    assert_eq!((analysis.moments.len(), analysis.unfound), (0, 0));
    assert!(screen.shows("Напряжённых мест нет"));
    assert!(screen.shows("Модель прочитала текст и не нашла мест, где разговор шёл трудно."));
    assert!(screen.shows("Напряжённость: 0 из 100, Спокойно") && screen.shows("Напряжённости ничего не прибавило."));
    assert!(screen.has("Разобрать заново"));
}

#[test]
fn a_model_that_fails_or_answers_something_else_is_no_calm_call() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    talks::the_model_finds("Отказ", "(refuse)");
    talks::the_model_finds("Не о том", "Не могу помочь с этим разговором.\nМожет быть, в другой раз.");
    talks::the_model_finds("Молчание", "(silent)");
    let calls =
        vec![talks::calm(301, "Отказ", DAY), talks::calm(302, "Не о том", DAY), talks::calm(303, "Молчание", DAY)];
    add(&mut screen, calls);

    // The service refuses: why, in its own words, and another try.
    open(&mut screen, 301);
    screen.click("Разобрать");
    screen.wait("the refusal", |app| reading(app, 301).is_some_and(|reading| reading.problem.is_some()));
    let refusal = Trouble::Model(Problem::Said("You have hit your limit".into()));
    assert_eq!(reading(screen.app(), 301).unwrap().problem, Some(refusal));
    assert!(screen.shows("You have hit your limit") && screen.has("Повторить"));
    assert!(!screen.shows("Напряжённых мест нет") && !screen.shows("из 100") && kept(&mut screen, 301).is_none());
    // The file of the stand-in says something else by now, and the same button asks again.
    talks::the_model_finds("Отказ", "-");
    screen.click("Повторить");
    assert_eq!(analysed(&mut screen, 301).moments.len(), 0);
    assert!(screen.shows("Напряжённых мест нет") && !screen.shows("You have hit your limit"));

    // An answer that is neither a moment nor the dash for "none" says nothing about the call.
    open(&mut screen, 302);
    screen.click("Разобрать");
    screen.wait("the answer", |app| reading(app, 302).is_some_and(|reading| reading.problem.is_some()));
    assert_eq!(reading(screen.app(), 302).unwrap().problem, Some(Trouble::Unreadable));
    assert!(screen.shows("Модель ответила не так, как её просили, и прочитать ответ не удалось."));
    assert!(!screen.shows("Напряжённых мест нет") && kept(&mut screen, 302).is_none());

    // And an answer without a word is what the settings call it, not a quiet call.
    open(&mut screen, 303);
    screen.click("Разобрать");
    screen.wait("the silence", |app| reading(app, 303).is_some_and(|reading| reading.problem.is_some()));
    assert_eq!(reading(screen.app(), 303).unwrap().problem, Some(Trouble::Model(Problem::Empty)));
    assert!(screen.shows("Модель ничего не ответила") && screen.has("Повторить"));
    assert!(!screen.shows("Напряжённых мест нет") && kept(&mut screen, 303).is_none());
}

#[test]
fn a_file_is_analysed_when_somebody_asks_and_names_no_speakers() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let interview = screen.app().entry(&id(2)).unwrap().clone();
    let line = &interview.segments[3];
    let words: Vec<&str> = line.text.split_whitespace().take(4).collect();
    let moment = serde_json::json!({
        "at": echo_core::text::timestamp(line.start_time), "who": "others", "kind": "objection", "weight": 1,
        "quote": words.join(" "), "why": "сомнение"
    });
    talks::the_model_finds("Интервью с пользователем", &moment.to_string());
    open(&mut screen, 2);
    assert!(screen.shows("Разбора ещё нет"));
    screen.click("Разобрать");
    let analysis = analysed(&mut screen, 2);
    assert_eq!((analysis.moments.len(), analysis.moments[0].who), (1, None), "nobody is named in a file");
    assert!(said(&screen).contains(&"возражение, слегка".to_owned()), "{:?}", said(&screen));
}

#[test]
fn a_text_that_was_made_again_takes_the_moments_along_whose_words_it_has_lost() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().settings.ai.auto_summary = false;
    let call = talks::analysed(talks::tense(301, "Созвон с другим текстом", DAY), &talks::TENSE_MOMENTS);
    // The recording is written down once more, and two phrases are heard differently this time.
    let mut again = call.clone();
    again.segments[2].text = "Мы ждали макеты каталога в пятницу. Уже среда, а их нет.".into();
    again.segments[14].text = "Если в январе опять всё сдвинется, мы будем искать других.".into();
    add(&mut screen, vec![again.clone()]);
    open(&mut screen, 301);
    // Two moments have nothing to stand on any more: they are gone, the score with them, and the page says why.
    assert!(screen.shows("Текст с тех пор записан заново: 2 места в нём больше не нашлись."));
    assert_eq!(quotes(&screen).len(), 9);
    assert!(!screen.shows("мы уйдём к другим"));
    assert!(screen.shows("Напряжённость: 26 из 100, Разногласия"), "{:?}", said(&screen));

    // The way to a new look is next to those words, and nowhere else on the page.
    assert_eq!(screen.harness.query_all_by_label("Разобрать заново").count(), 1);

    // The exact text of a call that arrives like this is looked at anew without being asked. While it is being
    // written, nobody is offered a look at the text that will not stay.
    talks::the_model_finds("Созвон с другим текстом", &talks::answer(&again, &talks::TENSE_MOMENTS[..2]));
    let session =
        screen.app().add_session_for_test("Созвон с другим текстом.m4a", Source::Entry(Box::new(again.clone())));
    screen.settle();
    assert!(!screen.has("Разобрать заново") && screen.shows("Текст с тех пор записан заново"));
    exact(&mut screen, &session, &again);
    screen.wait("the new look", |app| {
        reading(app, 301).is_none()
            && app.library.entry(&id(301)).is_ok_and(|entry| entry.analysis.is_some_and(|a| a.moments.len() == 1))
    });
    assert!(!screen.shows("Текст с тех пор записан заново"));
    // The same text once more leaves the analysis alone: nothing has been lost.
    talks::the_model_finds("Созвон с другим текстом", "(refuse)");
    let entry = screen.app().library.entry(&id(301)).unwrap();
    let session =
        screen.app().add_session_for_test("Созвон с другим текстом.m4a", Source::Entry(Box::new(entry.clone())));
    exact(&mut screen, &session, &entry);
    assert!(reading(screen.app(), 301).is_none());
}

#[test]
fn a_look_at_a_text_that_is_replaced_meanwhile_is_begun_anew_for_the_text_that_stays() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().settings.ai.auto_summary = false;
    // Nothing by itself here: somebody has asked for this look.
    screen.app().settings.ai.auto_analysis = false;
    let old = talks::tense(301, "Созвон с заменой текста", DAY);
    let stays = format!("{}\n(stay)", talks::answer(&old, &talks::TENSE_MOMENTS[..2]));
    talks::the_model_finds("Созвон с заменой текста", &stays);
    add(&mut screen, vec![old.clone()]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    screen.wait("two moments", |app| reading(app, 301).is_some_and(|reading| reading.moments.len() == 2));

    // The model is still reading when the recording is written down once more, and one phrase is heard differently.
    let mut again = old.clone();
    again.segments[2].text = "Мы ждали макеты каталога в пятницу. Уже среда, а их нет.".into();
    talks::the_model_finds("Созвон с заменой текста", &talks::answer(&again, &talks::TENSE_MOMENTS[..4]));
    screen.app().library.add(&again).unwrap();
    let session = screen.app().add_session_for_test("Созвон с заменой текста.m4a", Source::Entry(Box::new(old)));
    exact(&mut screen, &session, &again);
    // The look at the old text is given up, and the new one is asked about: its first quote is not there any more.
    let analysis = analysed(&mut screen, 301);
    assert_eq!((analysis.moments.len(), analysis.unfound), (3, 1));
    assert!(!screen.shows("Сегодня среда, и их всё ещё нет") && screen.shows("это наша задержка, извините"));
}

#[test]
fn a_new_look_that_fails_leaves_the_analysis_from_before_where_it_was() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let call = talks::tense(301, "Созвон с отказом", DAY);
    talks::the_model_finds("Созвон с отказом", "(refuse)");
    add(&mut screen, vec![talks::analysed(call, &talks::TENSE_MOMENTS)]);
    open(&mut screen, 301);
    let before = kept(&mut screen, 301);
    screen.click("Разобрать заново");
    screen.wait("the refusal", |app| reading(app, 301).is_some_and(|reading| reading.problem.is_some()));
    // Why it has failed, and under it everything as it was: the score, its parts and the moments.
    assert!(screen.shows("You have hit your limit") && screen.has("Повторить"));
    assert!(screen.shows("Напряжённость: 71 из 100, Напряжённо") && quotes(&screen).len() == 11);
    assert_eq!(kept(&mut screen, 301), before);
    let (failure, score) = (place(&screen, "Повторить"), place(&screen, "Из чего сложилось"));
    assert!(failure.bottom() < score.top());
}

#[test]
fn a_new_look_takes_the_place_of_the_old_one_and_stays_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    let call = talks::tense(301, "Созвон с новым взглядом", DAY);
    talks::the_model_finds("Созвон с новым взглядом", &talks::answer(&call, &talks::TENSE_MOMENTS[..3]));
    add(&mut screen, vec![talks::analysed(call, &talks::TENSE_MOMENTS)]);
    open(&mut screen, 301);
    assert_eq!(quotes(&screen).len(), 11);
    // The way to a new look stands at the foot of the page, where "write again" stands under a summary.
    let (again, page) = (place(&screen, "Разобрать заново"), place(&screen, "Ход разговора"));
    assert!(again.top() > page.bottom());
    screen.click("Разобрать заново");
    let analysis = analysed(&mut screen, 301);
    assert_eq!((analysis.moments.len(), analysis.unfound), (3, 0));
    assert_eq!(quotes(&screen).len(), 3);
    drop(screen);

    // The next start of Echo: the analysis is in the library, and an older recording is as it was.
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    open(&mut screen, 301);
    assert_eq!(quotes(&screen).len(), 3);
    assert!(screen.shows("Напряжённость: 25 из 100, Разногласия"), "{:?}", said(&screen));
    let file = home.path().join("library/.echo").join(format!("{}.json", id(1)));
    let before = std::fs::read(&file).unwrap();
    open(&mut screen, 1);
    assert!(screen.shows("Разбора ещё нет") && screen.has("Разобрать"));
    assert!(screen.shows("Я говорю:"), "what is counted needs no model and no new file");
    assert_eq!(std::fs::read(&file).unwrap(), before, "looking at it changes nothing");
}

// The switch

#[test]
fn the_settings_have_a_switch_for_the_analysis_next_to_the_one_for_summaries() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    screen.act(Action::OpenSettings(Some(Section::Ai)));
    // The switch at the right end of each row, under the name of the row.
    let switch = |screen: &Screen, row: &str| screen.harness.get_all_by_label(row).last().unwrap().rect();
    let (summaries, analysis) =
        (switch(&screen, "Собирать итоги после созвона"), switch(&screen, "Разбирать созвоны после записи"));
    assert!(summaries.bottom() <= analysis.top() && (summaries.right() - analysis.right()).abs() < 1.0);
    assert!(screen.app().settings.ai.auto_analysis, "on, until somebody says no");
    screen.harness.get_all_by_label("Разбирать созвоны после записи").last().unwrap().click();
    screen.settle();
    assert!(!screen.app().settings.ai.auto_analysis);
    let saved = Settings::load(&home.path().join("settings.json"));
    assert!(!saved.ai.auto_analysis && saved.ai.auto_summary, "kept, and the summaries keep their switch");
}

// The overview

#[test]
fn the_overview_says_how_tense_the_analysed_calls_were_and_a_dot_opens_the_analysis() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().overview.zone = Some(season::moscow());
    // Nobody has looked at any call: there is nothing to say, and no card.
    tall(&mut screen);
    season::overview(&mut screen);
    assert!(!screen.shows("Напряжённость") && !screen.shows("Самые напряжённые"));

    let at = |day: u32| format!("2026-12-{day:02}T10:00:00.000Z");
    add(
        &mut screen,
        vec![
            talks::analysed(talks::tense(301, "Созвон о сроках", &at(21)), &talks::TENSE_MOMENTS),
            talks::analysed(talks::calm(302, "Сверка каталога", &at(22)), &talks::CALM_MOMENTS),
            talks::analysed(talks::tense(303, "Созвон о правках", &at(15)), &talks::TENSE_MOMENTS[..6]),
            talks::analysed(talks::tense(304, "Давний созвон", "2026-10-01T10:00:00.000Z"), &talks::TENSE_MOMENTS),
            talks::analysed(talks::tense(305, "Первый созвон", "2026-11-23T10:00:00.000Z"), &talks::TENSE_MOMENTS[..6]),
            talks::analysed(talks::calm(306, "Второй созвон", "2026-11-23T12:00:00.000Z"), &talks::CALM_MOMENTS),
            talks::analysed(talks::calm(307, "Третий созвон", "2026-11-23T14:00:00.000Z"), &[]),
        ],
    );
    season::counted(&mut screen);
    // The calls of the last thirty days, with their average: 71, 3, 43, and 43, 3 and 0 on the first of them.
    assert!(screen.shows("Напряжённость") && screen.shows("в среднем 27 · 6 разобранных созвонов"));
    // The parts of the scale are named in the margin of the chart, the tense one at the top, where no dot can lie
    // on a name: not even the dot of a call on the first of the thirty days, which stands next to its name.
    let first = "Первый созвон, 23.11.2026: 43 из 100, разногласия";
    let first = screen.harness.get_all_by_label(first).next().unwrap().rect();
    let names = ["Напряжённо", "Разногласия", "Спокойно"].map(|name| place(&screen, name));
    let heading = place(&screen, "Напряжённость");
    for name in names {
        assert!(name.right() <= first.left() && name.left() >= heading.left() - 0.5, "{name:?} {first:?} {heading:?}");
    }
    assert!(names[0].bottom() <= names[1].top() && names[1].bottom() <= names[2].top(), "{names:?}");
    assert!((first.center().y - names[1].center().y).abs() < 11.0, "{first:?} {:?}", names[1]);
    // The three calls of that day stand side by side in the place of their day, and none of them on a name.
    let same_day = ["Первый созвон, 23.11.2026: 43", "Второй созвон, 23.11.2026: 3", "Третий созвон, 23.11.2026: 0"];
    // The dot of a call comes before its row among the most tense.
    let same_day = same_day.map(|call| screen.harness.query_all_by_label_contains(call).next().unwrap().rect());
    assert!(same_day.windows(2).all(|pair| pair[0].center().x < pair[1].center().x), "{same_day:?}");
    assert!(same_day[2].center().x - same_day[0].center().x < 30.0, "{same_day:?}");
    assert!(same_day.iter().all(|dot| names.iter().all(|name| name.right() <= dot.left())), "{same_day:?} {names:?}");
    let dots =
        ["Созвон о сроках, 21.12.2026: 71 из 100, напряжённо", "Сверка каталога, 22.12.2026: 3 из 100, спокойно"];
    let places = dots.map(|dot| screen.harness.get_all_by_label(dot).next().unwrap().rect());
    assert!(places[0].center().x < places[1].center().x, "the 21st stands left of the 22nd: {places:?}");
    assert!(places[0].center().y < places[1].center().y - 40.0, "and the tense call stands high above the calm one");
    // The most tense by name, the most tense first. A calm call is not among them.
    assert!(screen.shows("Самые напряжённые"));
    let rows =
        ["Созвон о сроках, 21.12.2026: 71 из 100, напряжённо", "Созвон о правках, 15.12.2026: 43 из 100, разногласия"];
    let tops = rows.map(|row| screen.harness.get_all_by_label(row).last().unwrap().rect().top());
    assert!(tops[0] < tops[1], "{tops:?}");
    assert_eq!(screen.harness.query_all_by_label("Сверка каталога, 22.12.2026: 3 из 100, спокойно").count(), 1);

    // A dot leads to the analysis of its call, and the number there is the same.
    screen.harness.get_all_by_label(dots[0]).next().unwrap().click();
    screen.settle();
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(301)), Tab::Analysis));
    assert!(screen.shows("Напряжённость: 71 из 100, Напряжённо"));
    // And so does a name among the most tense.
    screen.click("Обзор");
    season::counted(&mut screen);
    screen.harness.get_all_by_label(rows[1]).last().unwrap().click();
    screen.settle();
    assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(303)), Tab::Analysis));

    // All time has the call of October as well.
    screen.click("Обзор");
    season::counted(&mut screen);
    screen.click("Всё время");
    season::counted(&mut screen);
    assert!(screen.shows("7 разобранных созвонов"));
}

// The smallest window, and the four languages

/// Every text of the page of a recording that is painted and read aloud, with its place. The signs on the line of
/// the call are left out: two moments that follow each other closely stand closely.
fn texts_on(screen: &Screen, page: Rect) -> Vec<(String, Rect)> {
    let texts = screen.harness.query_all_by_role(Role::Label).map(|node| {
        let text = node.accesskit_node().value().or_else(|| node.accesskit_node().label());
        (text.unwrap_or_default(), node.rect())
    });
    texts.filter(|(text, rect)| page.contains(rect.center()) && !text.contains(": «")).collect()
}

/// Fails if two of these lie on each other, or if one of them leaves its part of the window.
fn apart(what: &str, parts: &[(String, Rect)], within: Rect) {
    for (index, (name, rect)) in parts.iter().enumerate() {
        assert!(rect.width() > 0.0 && rect.height() > 0.0, "{what}: {name} has no size: {rect:?}");
        assert!(within.expand(0.5).contains_rect(*rect), "{what}: {name} leaves the page: {rect:?} in {within:?}");
        for (other, place) in &parts[index + 1..] {
            // Edges may touch. Half a point is what the rounding of a position can add.
            assert!(
                !rect.shrink(0.5).intersects(place.shrink(0.5)),
                "{what}: {name} {rect:?} lies on {other} {place:?}"
            );
        }
    }
}

#[test]
fn in_the_smallest_window_nothing_of_the_analysis_lies_on_anything_else_in_any_language() {
    for navigation in [Navigation::Left, Navigation::Top] {
        for (language, code, _) in Language::ALL {
            let what = format!("{navigation:?} {code}");
            let mut screen = Screen::with_navigation(navigation == Navigation::Left, common::installed(), navigation);
            screen.app().language = language;
            let t = language.strings();
            connected(&mut screen);
            let calls = vec![
                talks::analysed(talks::tense(301, "Созвон о сроках", DAY), &talks::TENSE_MOMENTS),
                talks::analysed(talks::calm(302, "Короткая сверка", DAY), &[]),
            ];
            add(&mut screen, calls);
            screen.harness.set_size(MIN_SIZE);
            screen.act(Action::Show(View::Entry(id(301))));
            screen.click(&t.tab_analysis);
            let names = screen.app().speaker_names();
            let (me, others) = (names.me.to_owned(), names.others.to_owned());

            // The page between the row of the parts and the player. Everything on it stays inside, side by side.
            let page = Rect::from_min_max(
                egui::pos2(place(&screen, &t.tab_text).left() - 40.0, place(&screen, &t.tab_analysis).bottom()),
                egui::pos2(MIN_SIZE.x, place(&screen, &t.play).top()),
            );
            let level = [&t.analysis_calm, &t.analysis_working, &t.analysis_tense][2];
            let out_of = fill(&t.analysis_out_of, &[("n", "71")]);
            let score = fill(&t.named_value, &[("name", &t.analysis_score), ("value", &format!("{out_of}, {level}"))]);
            let part = |name: &str, value: &str| fill(&t.named_value, &[("name", name), ("value", value)]);
            let rows = [
                score,
                t.analysis_estimate.clone(),
                t.analysis_made_of.clone(),
                part(&t.analysis_part_tension, "5, +72"),
                part(&t.analysis_part_objections, "2, +9"),
                part(&t.analysis_part_interruptions, "3, +2"),
                part(&t.analysis_part_relief, "2, \u{2212}12"),
                part(&t.analysis_total, "71"),
                t.analysis_timeline.clone(),
                me.clone(),
                others.clone(),
            ];
            let found: Vec<(String, Rect)> = rows
                .iter()
                .map(|row| {
                    let node = screen.harness.query_all_by_label(row).next();
                    (row.clone(), node.unwrap_or_else(|| panic!("{what}: {row} is not on the page")).rect())
                })
                .collect();
            apart(&format!("{what}, the score"), &found, page);
            // The two cards stand side by side, or the second under the first, and never across each other.
            let (first, second) = (found[0].1, found[2].1);
            assert!(second.left() > first.right() || second.top() > first.bottom(), "{what}: {first:?} {second:?}");

            // The rest of the page, in a window that is as narrow and shows all of it at once: every text down to
            // the last tile keeps to itself and to the page.
            screen.harness.set_size(egui::vec2(MIN_SIZE.x, 2400.0));
            screen.settle();
            let page = Rect::from_min_max(page.min, egui::pos2(MIN_SIZE.x, place(&screen, &t.play).top()));
            let texts = texts_on(&screen, page);
            let has = |words: &str| texts.iter().any(|(text, _)| text == words);
            assert!(texts.len() > 50 && has(&t.analysis_how) && has(&t.analysis_moments), "{what}: {}", texts.len());
            assert!(texts.iter().any(|(text, _)| text.starts_with(&t.analysis_pause)), "{what}: the last tile");
            apart(&format!("{what}, the whole page"), &texts, page);
            // So do the pills above the list.
            let pill = |name: &str, count: usize| format!("{name} {count}");
            let pills = [
                pill(&t.filter_all, 11),
                pill(&t.analysis_part_tension, 5),
                pill(&t.analysis_part_objections, 2),
                pill(&t.analysis_part_relief, 2),
                pill(&t.analysis_agreements, 2),
            ];
            let pills: Vec<(String, Rect)> = pills.iter().map(|pill| (pill.clone(), place(&screen, pill))).collect();
            apart(&format!("{what}, the pills"), &pills, page);

            // A window of 720 by 480, which is less than Echo lets its window be: there the page has about 400
            // points, less than beside a wide video. The cards stand under each other, the tiles two in a row and
            // the signs are named in two rows, and still nothing lies on anything else or leaves the page.
            let left = place(&screen, &t.tab_text).left() - 16.0;
            let page = |screen: &Screen| {
                let top = place(screen, &t.tab_analysis).bottom();
                Rect::from_min_max(egui::pos2(left, top), egui::pos2(720.0, place(screen, &t.play).top()))
            };
            screen.harness.set_size(egui::vec2(720.0, 3200.0));
            screen.settle();
            let texts = texts_on(&screen, page(&screen));
            assert!(texts.len() > 50, "{what}: {}", texts.len());
            apart(&format!("{what}, 720 wide"), &texts, page(&screen));
            // The parts of the score stand under it there, with the whole width of the page for their rows.
            let of = |name: &str| texts.iter().find(|(text, _)| text == name).map(|(_, place)| *place).unwrap();
            let (score, made_of, total) = (of(&rows[0]), of(&rows[2]), of(&rows[7]));
            assert!(made_of.top() > score.bottom() && total.width() > 250.0, "{what}: {score:?} {made_of:?} {total:?}");
            // What a window of that height shows of it at first: the score, whole.
            screen.harness.set_size(egui::vec2(720.0, 480.0));
            screen.settle();
            let seen = page(&screen);
            let mut texts = texts_on(&screen, seen);
            texts.retain(|(_, place)| seen.contains_rect(*place));
            assert!(texts.iter().any(|(text, _)| text.starts_with(&t.analysis_score)), "{what}: {texts:?}");
            apart(&format!("{what}, 720 by 480"), &texts, seen);
            // A calm call in such a window: the words under its title take two lines, and keep away from what
            // follows them.
            screen.harness.set_size(egui::vec2(720.0, 3200.0));
            screen.act(Action::Show(View::Entry(id(302))));
            let texts = texts_on(&screen, page(&screen));
            apart(&format!("{what}, a calm call, 720 wide"), &texts, page(&screen));
            let (hint, next) = (place(&screen, &t.analysis_no_moments_hint), place(&screen, &t.analysis_how));
            assert!(next.top() - hint.bottom() >= 20.0, "{what}: {hint:?} {next:?}");
        }
    }
}

#[test]
fn nothing_holds_up_the_window_while_a_model_reads_a_call_of_three_hours() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let phrase = |index: usize| Segment {
        id: format!("line {index}"),
        start_time: index as f64 * 4.0,
        end_time: index as f64 * 4.0 + 3.6,
        text: "И какой у вас срок по этой части работы".into(),
        speaker: Some(if index.is_multiple_of(2) { Speaker::Others } else { Speaker::Me }),
    };
    let call = talks::tense(301, "Трёхчасовой созвон", DAY);
    let call = Entry { segments: (0..2700).map(phrase).collect(), audio_duration: Some(10_800.0), ..call };
    talks::the_model_finds("Трёхчасовой созвон", "(stay)");
    add(&mut screen, vec![call]);
    open(&mut screen, 301);
    screen.click("Разобрать");
    screen.wait("the model", |app| reading(app, 301).is_some());
    // Thirty pictures of the page with its 2700 lines on the line of the call, while the model is at work. The
    // lines were counted when the page was opened, and are not counted again for a picture.
    let (start, counts) = (Instant::now(), screen.app().analysis.counts);
    screen.harness.run_steps(30);
    assert_eq!(screen.app().analysis.counts, counts);
    assert!(start.elapsed() < Duration::from_secs(10), "thirty pictures took {:?}", start.elapsed());
    assert!(screen.shows("Ищу моменты в тексте…") && screen.shows("Перебивания:"));
    // And another mode opens at once.
    screen.click("Обзор");
    assert_eq!(screen.app().mode, Mode::Overview);
}
