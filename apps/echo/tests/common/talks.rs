//! Made-up calls for the analysis: one that was tense, one that was calm, and one with a single side. Nobody real is
//! in them. With each comes what a model would have pointed at, as the stand-in for Claude Code is told to answer.
#![allow(dead_code, reason = "every test file uses its own part")]

use echo_core::analysis::{Analysis, Moment};
use echo_core::model::EntryKind;
use echo_core::{Entry, Segment, Speaker, text};

use crate::common::id;

const ME: Speaker = Speaker::Me;
const OTHERS: Speaker = Speaker::Others;

fn lines(said: &[(Speaker, f64, f64, &str)]) -> Vec<Segment> {
    let line = |(index, (who, from, to, text)): (usize, &(Speaker, f64, f64, &str))| Segment {
        id: format!("line {index}"),
        start_time: *from,
        end_time: *to,
        text: (*text).to_owned(),
        speaker: Some(*who),
    };
    said.iter().enumerate().map(line).collect()
}

fn call(number: u32, name: &str, created: &str, seconds: f64, segments: Vec<Segment>) -> Entry {
    let words: usize = segments.iter().map(|line| line.text.split_whitespace().count()).sum();
    let json = serde_json::json!({
        "id": id(number), "fileName": format!("{name}.m4a"), "fileExtension": "m4a", "createdAt": created,
        "detectedLanguage": "Russian", "audioDuration": seconds, "transcriptionDuration": seconds / 14.6,
        "wordCount": words, "characterCount": words * 6,
    });
    let entry: Entry = serde_json::from_value(json).unwrap();
    Entry { kind: Some(EntryKind::Meeting), segments, ..entry }
}

/// A call about a delivery that is late. The other side is annoyed, cuts me short three times and names a
/// condition. An apology, a date in writing and a report every evening take the heat out.
pub fn tense(number: u32, name: &str, created: &str) -> Entry {
    let said = [
        (OTHERS, 2.0, 9.0, "Добрый день. Времени у нас мало, давайте сразу к делу."),
        (ME, 10.0, 13.0, "Добрый день, конечно."),
        (OTHERS, 14.0, 26.0, "Мы ждали макеты каталога в пятницу. Сегодня среда, и их всё ещё нет."),
        (
            ME,
            27.0,
            41.0,
            "Да, это наша задержка, извините. Каталог готов, показываю сейчас, а корзину пришлю в понедельник.",
        ),
        (
            OTHERS,
            39.5,
            52.0,
            "Понимаете, вы это уже второй раз говорите. В прошлом месяце было то же самое с главной страницей.",
        ),
        (
            ME,
            54.0,
            66.0,
            "Вы правы, сроки мы тогда сорвали. В этот раз задержка на три рабочих дня, и я называю её прямо.",
        ),
        (
            OTHERS,
            68.0,
            84.0,
            "Три дня для нас большая разница: у пекарни запуск рекламы привязан к дате. Марина уже перенесла съёмку.",
        ),
        (ME, 86.0, 101.0, "Понимаю. Давайте я покажу, что готово, и вы скажете, чего не хватает для запуска."),
        (OTHERS, 103.0, 109.0, "Хорошо, показывайте."),
        (
            ME,
            111.0,
            170.0,
            "Вот каталог: карточки, фильтры по категориям и поиск. На телефоне карточки идут в два столбца, цена и кнопка всегда на экране. Фотографии грузятся по одной, первая сразу. Корзина пока в виде схемы: шаги оформления те же, что мы обсуждали, но без оплаты картой.",
        ),
        (
            OTHERS,
            172.0,
            186.0,
            "Без оплаты картой это не корзина. Мы договаривались, что к запуску оплата будет работать.",
        ),
        (
            ME,
            187.0,
            204.0,
            "Оплата будет в понедельник вместе с корзиной. Сегодня я показываю то, что можно проверить руками.",
        ),
        (OTHERS, 201.5, 214.0, "Нет, подождите. В понедельник или к запуску? Это разные вещи."),
        (ME, 216.0, 226.0, "В понедельник, двадцать восьмого. К запуску останется три дня на проверку."),
        (
            OTHERS,
            228.0,
            245.0,
            "Если в январе снова будет сдвиг, мы уйдём к другим, говорю сразу. Нам нужен подрядчик, который держит даты.",
        ),
        (
            ME,
            248.0,
            262.0,
            "Услышал. Двадцать восьмое я подтверждаю письменно сегодня же, с перечнем того, что войдёт.",
        ),
        (OTHERS, 264.0, 272.0, "Хорошо. Пришлите до вечера."),
        (
            ME,
            275.0,
            300.0,
            "И предложение, чтобы вам было спокойнее: до запуска я каждый вечер присылаю короткий отчёт, что сделано и что осталось.",
        ),
        (OTHERS, 302.0, 312.0, "Это хорошая мысль, давайте так. Отчёт Марине и мне."),
        (ME, 314.0, 322.0, "Договорились, вам обоим."),
        (
            OTHERS,
            324.0,
            345.0,
            "Теперь по каталогу. Фильтры мне нравятся. А почему у хлеба нет веса в карточке? Покупатели спрашивают.",
        ),
        (ME, 347.0, 362.0, "Вес есть в описании, но вы правы, его надо вынести к цене. Поправлю сегодня."),
        (OTHERS, 364.0, 380.0, "И фотографии. Часть снята на тёмном фоне, часть на светлом, вместе смотрится неровно."),
        (
            ME,
            381.0,
            398.0,
            "Это те, что прислала съёмочная группа. Могу выровнять фон обработкой, но лучше переснять четыре позиции.",
        ),
        (OTHERS, 396.2, 410.0, "Переснимать некогда, я же сказала, съёмку уже переносили."),
        (ME, 412.0, 424.0, "Тогда выровняю обработкой, к пятнице пришлю на согласование."),
        (OTHERS, 426.0, 436.0, "К пятнице подойдёт. Спасибо."),
        (
            ME,
            438.0,
            470.0,
            "По срокам ещё раз, чтобы не было разночтений: сегодня каталог и письмо, в пятницу фотографии, в понедельник корзина с оплатой.",
        ),
        (OTHERS, 472.0, 480.0, "Да, так и запишем."),
        (ME, 482.0, 490.0, "Спасибо, что сказали прямо про январь."),
        (OTHERS, 492.0, 500.0, "Лучше сейчас, чем потом. До связи."),
        (ME, 501.0, 504.0, "До связи."),
    ];
    call(number, name, created, 508.0, lines(&said))
}

/// What a model points at in that call, as (the line, the kind, the weight, the quote, why). The last one is made
/// up: nobody has said it, and Echo has to throw it away.
pub const TENSE_MOMENTS: [(usize, &str, u8, &str, &str); 12] = [
    (2, "tension", 2, "Сегодня среда, и их всё ещё нет", "упрёк за сорванный срок"),
    (3, "relief", 1, "это наша задержка, извините", "признание и извинение"),
    (4, "tension", 1, "вы это уже второй раз говорите", "упрёк в повторении"),
    (6, "objection", 1, "Три дня для нас большая разница", "возражение по сроку"),
    (10, "objection", 2, "Без оплаты картой это не корзина", "несогласие с объёмом работ"),
    (12, "tension", 1, "Нет, подождите. В понедельник или к запуску", "требование точного ответа"),
    (14, "tension", 3, "Если в январе снова будет сдвиг, мы уйдём к другим", "условие с угрозой ухода"),
    (15, "relief", 2, "Двадцать восьмое я подтверждаю письменно сегодня же", "письменное обязательство снимает спор"),
    (18, "agreement", 1, "Это хорошая мысль, давайте так", "принято предложение об отчётах"),
    (24, "tension", 1, "Переснимать некогда, я же сказала", "резкий ответ на повтор"),
    (28, "agreement", 1, "Да, так и запишем", "сроки подтверждены"),
    (8, "tension", 3, "Это просто безобразие", "придуманная цитата"),
];

/// A short call in which everybody agrees: one question about a date, said calmly, and two things settled.
pub fn calm(number: u32, name: &str, created: &str) -> Entry {
    let said = [
        (OTHERS, 1.0, 8.0, "Привет. Я посмотрела каталог, мне всё нравится."),
        (ME, 9.0, 16.0, "Привет, рад слышать. Тогда пройдёмся по списку?"),
        (OTHERS, 17.0, 30.0, "Давай. Карточки хорошие, фильтры понятные. Вес у хлеба теперь рядом с ценой, спасибо."),
        (
            ME,
            31.0,
            44.0,
            "Фотографии я выровнял обработкой. Посмотрите, пожалуйста, четыре позиции, которые были на тёмном фоне.",
        ),
        (OTHERS, 46.0, 58.0, "Смотрю. Да, так ровно. А корзина точно будет в понедельник?"),
        (ME, 59.5, 70.0, "Да, двадцать восьмого, вместе с оплатой картой. Письмо с перечнем я отправил вчера."),
        (OTHERS, 71.0, 80.0, "Получила, всё сходится. Тогда в понедельник смотрим корзину."),
        (ME, 81.0, 92.0, "Договорились. И отчёт сегодня вечером, как обычно."),
        (OTHERS, 93.0, 99.0, "Отлично. Спасибо, до понедельника."),
        (ME, 100.0, 103.0, "До понедельника."),
    ];
    call(number, name, created, 106.0, lines(&said))
}

/// What a model points at in the calm call: a doubt about a date, and what was settled.
pub const CALM_MOMENTS: [(usize, &str, u8, &str, &str); 2] = [
    (4, "objection", 1, "А корзина точно будет в понедельник", "сомнение в сроке, сказано спокойно"),
    (6, "agreement", 1, "Тогда в понедельник смотрим корзину", "срок подтверждён"),
];

/// A call in which only the microphone was recorded: one side, and nobody to share the talking with.
pub fn one_sided(number: u32, name: &str, created: &str) -> Entry {
    let mine = tense(number, name, created).segments.into_iter().filter(|line| line.speaker == Some(ME));
    call(number, name, created, 508.0, mine.collect())
}

/// What the stand-in for a model answers when it is asked about a call: one line for each of these moments, with
/// the time of its line the way the model is shown it.
pub fn answer(call: &Entry, moments: &[(usize, &str, u8, &str, &str)]) -> String {
    let said = |(line, kind, weight, quote, why): &(usize, &str, u8, &str, &str)| {
        let line = &call.segments[*line];
        let who = if line.speaker == Some(ME) { "me" } else { "others" };
        let at = text::timestamp(line.start_time);
        serde_json::json!({"at": at, "who": who, "kind": kind, "weight": weight, "quote": quote, "why": why})
            .to_string()
    };
    moments.iter().map(said).collect::<Vec<_>>().join("\n")
}

/// Tells the stand-in for Claude Code what to answer when it is asked for the moments of the recording with this
/// name. The folder of the stand-in is shared by every test of a file, so each test names a recording of its own,
/// and the file takes its place in one step: a test next door may be reading it.
pub fn the_model_finds(name: &str, answer: &str) {
    crate::common::use_stand_ins();
    let dir = echo_ai::program::STAND_INS.get().expect("the stand-ins are in their folder");
    let draft = dir.join(format!("{name}.{:?}.draft", std::thread::current().id()));
    std::fs::write(&draft, answer).unwrap();
    std::fs::rename(&draft, dir.join(format!("moments of {name}.txt"))).unwrap();
}

/// One time that the stand-in was asked for the moments of a recording: what its program was started with, the
/// instructions it was given, and the message with the recording.
pub struct Asked {
    pub arguments: String,
    pub instructions: String,
    pub message: String,
}

/// Every time the stand-in was asked about the recording with this name, in the order of the asking.
pub fn asked_about(name: &str) -> Vec<Asked> {
    let file = echo_ai::program::STAND_INS.get().unwrap().join(format!("asked about {name}.txt"));
    let read = |line: &str| {
        let asked: serde_json::Value = serde_json::from_str(line).unwrap();
        let part = |key: &str| asked[key].as_str().unwrap_or_default().to_owned();
        Asked { arguments: part("arguments"), instructions: part("instructions"), message: part("message") }
    };
    std::fs::read_to_string(file).unwrap_or_default().lines().map(read).collect()
}

/// The same recording after a model has looked at it: with the moments of its answer that are in the text.
pub fn analysed(call: Entry, moments: &[(usize, &str, u8, &str, &str)]) -> Entry {
    let mut found: Vec<Moment> = Vec::new();
    let mut unfound = 0;
    for line in answer(&call, moments).lines() {
        if echo_core::analysis::take(&mut found, line, &call.segments) == echo_core::analysis::Line::Unfound {
            unfound += 1;
        }
    }
    let analysis =
        Analysis { moments: found, model: "Claude Opus".into(), created_at: "2026-12-22T10:00:00Z".into(), unfound };
    Entry { analysis: Some(analysis), ..call }
}
