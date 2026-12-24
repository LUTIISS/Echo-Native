//! A recording as Markdown, as a Word document and as a PDF.
//!
//! What is written is read back by the reader that Echo has for the documents of a project, so a letter that got
//! lost on the way shows up here. How a page looks no test can tell: `ECHO_EXPORTS=folder cargo test -p echo-core
//! --test export` saves a made-up call in all three kinds into that folder, and the hard cases as PDF, to be opened
//! in the programs they are meant for.

use std::io::Read as _;
use std::path::Path;
use std::time::{Duration, Instant};

use echo_core::export::{self, Words};
use echo_core::text::SpeakerNames;
use echo_core::{Entry, Note, Segment, Speaker, Summary, documents};

const WORDS: Words = Words {
    names: Some(SpeakerNames { me: "Я", others: "Собеседники" }),
    date: "22.12.2026",
    length: "",
    text: "Текст",
    summary: "Итоги",
    questions: "Вопросы",
    hint_at: "Подсказка в {time}",
    what_to_say: "Что сказать сейчас",
};
/// The same words for the short call. How long it was is said by whoever asks for the document, in their language.
const TIMED: Words = Words { length: "1 ч 2 мин", ..WORDS };
const NO_NAMES: Words = Words { names: None, ..TIMED };

fn recording(name: &str, segments: Vec<Segment>) -> Entry {
    let mut entry: Entry =
        serde_json::from_str(r#"{"id":"a","fileName":"","createdAt":"2026-12-22T09:30:00.000Z"}"#).unwrap();
    entry.file_name = name.into();
    entry.segments = segments;
    entry
}

fn said(start: f64, speaker: Option<Speaker>, text: &str) -> Segment {
    Segment { id: format!("{start}"), start_time: start, end_time: start + 2.0, text: text.into(), speaker }
}

/// A short call: both sides, a line of somebody unknown, and a time past the hour.
fn call() -> Entry {
    let lines = vec![
        said(0.0, Some(Speaker::Others), "Всем привет, давайте начнём."),
        said(62.4, Some(Speaker::Me), "Привет! Меня слышно?"),
        said(3725.0, None, "Да, слышно хорошо. Щёлкните «Ещё», чтобы увидеть объём."),
    ];
    Entry {
        audio_duration: Some(3740.0),
        detected_language: Some("Russian".into()),
        ..recording("Созвон с Мариной.m4a", lines)
    }
}

/// What the short call says in a document for Word or in a PDF, as their reader gives it back.
const CALL: &str = "Созвон с Мариной\n\
                    22.12.2026 · 1 ч 2 мин · Russian\n\
                    00:00\tСобеседники: Всем привет, давайте начнём.\n\
                    01:02\tЯ: Привет! Меня слышно?\n\
                    62:05\tДа, слышно хорошо. Щёлкните «Ещё», чтобы увидеть объём.";

/// What Echo's own reader of documents makes of a file. It lies in a folder with Russian letters and a space, as the
/// folder of a real user may.
fn read_back(name: &str, bytes: &[u8]) -> String {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("Мои документы").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, bytes).unwrap();
    documents::read(&file).unwrap()
}

/// A PDF breaks its lines at the edge of the page, so its text is compared word by word.
fn words_of(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

/// The pages of a PDF, each as the commands that draw it.
fn pages(pdf: &[u8]) -> Vec<String> {
    let find = |bytes: &[u8], wanted: &[u8]| bytes.windows(wanted.len()).position(|window| window == wanted);
    let mut pages = Vec::new();
    let mut rest = pdf;
    while let Some(start) = find(rest, b"\nstream\n") {
        let after = find(&rest[..start], b"/Length ").map(|place| &rest[place + 8..start]).unwrap();
        let digits = after.iter().take_while(|sign| sign.is_ascii_digit()).count();
        let length: usize = std::str::from_utf8(&after[..digits]).unwrap().parse().unwrap();
        let packed = &rest[start + 8..start + 8 + length];
        let mut commands = String::new();
        // Fonts and tables are packed the same way, and are no text.
        if flate2::read::ZlibDecoder::new(packed).read_to_string(&mut commands).is_ok() && commands.starts_with("BT") {
            pages.push(commands);
        }
        rest = &rest[start + 8 + length..];
    }
    pages
}

/// Where the pieces of text of a page begin: from its left edge and from its lower one, in points.
fn places(page: &str) -> Vec<(f32, f32)> {
    let numbers = |line: &str| line.split(' ').map(|number| number.parse().unwrap()).collect::<Vec<f32>>();
    page.lines().filter_map(|line| line.strip_suffix(" Tm")).map(|line| (numbers(line)[4], numbers(line)[5])).collect()
}

/// Saves a document where somebody has asked for it.
fn keep(name: &str, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("ECHO_EXPORTS") {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(Path::new(&folder).join(name), bytes).unwrap();
    }
}

#[test]
fn markdown_reads_well_as_it_is_and_wherever_it_is_shown() {
    assert_eq!(
        export::markdown(&call(), &TIMED),
        "# Созвон с Мариной\n\n\
         *22.12.2026 · 1 ч 2 мин · Russian*\n\n\
         [00:00] **Собеседники:** Всем привет, давайте начнём.\n\n\
         [01:02] **Я:** Привет! Меня слышно?\n\n\
         [62:05] Да, слышно хорошо. Щёлкните «Ещё», чтобы увидеть объём.\n"
    );
    // Only what is known stands under the heading. The length is said in the words that come with the request: the
    // number that the recording carries is not turned into "62m 20s" here.
    let unknown = Entry { detected_language: None, ..call() };
    assert!(export::markdown(&unknown, &WORDS).starts_with("# Созвон с Мариной\n\n*22.12.2026*\n\n[00:00]"));
    let english = Words { date: "", length: "1 h 2 min", ..WORDS };
    assert!(export::markdown(&unknown, &english).starts_with("# Созвон с Мариной\n\n*1 h 2 min*\n\n[00:00]"));
    let nothing = Words { date: "", length: " ", ..WORDS };
    assert!(export::markdown(&unknown, &nothing).starts_with("# Созвон с Мариной\n\n[00:00]"));
    // A date written out in German would begin a numbered list if it stood there bare.
    let german = Words { date: "22. Dezember 2026", ..WORDS };
    assert!(export::markdown(&unknown, &german).contains("\n\n*22. Dezember 2026*\n\n"));
}

#[test]
fn the_summary_and_the_questions_follow_the_conversation_in_markdown() {
    let summary = Summary {
        text: "## Коротко\nДоговорились о сроках.\n\n## Задачи\n- [ ] Марина пришлёт макеты до четверга [01:02].\n"
            .into(),
        model: "Claude".into(),
        created_at: "2026-12-22T10:40:00.000Z".into(),
    };
    let notes = vec![
        Note {
            question: "Какой срок у прототипа?".into(),
            answer: "Двенадцать рабочих дней [01:02].".into(),
            at: None,
            model: None,
        },
        // A hint during the call: one that answers the others, and one that the user asked for with the button.
        Note {
            question: "А что *с оплатой*?".into(),
            answer: "- Оплата после макетов.\n- Счёт в пятницу.".into(),
            at: Some(754.0),
            model: None,
        },
        Note {
            question: String::new(), answer: "Спросить про сроки.".into(), at: Some(3725.9), model: None
        },
    ];
    let studied = Entry { summary: Some(summary), notes, ..call() };
    let markdown = export::markdown(&studied, &WORDS);
    let after = markdown.split_once("чтобы увидеть объём.\n\n").unwrap().1;
    assert_eq!(
        after,
        "## Итоги\n\n\
         ### Коротко\nДоговорились о сроках.\n\n### Задачи\n- [ ] Марина пришлёт макеты до четверга [01:02].\n\n\
         ## Вопросы\n\n\
         ### Какой срок у прототипа?\n\nДвенадцать рабочих дней [01:02].\n\n\
         ### А что \\*с оплатой\\*?\n\n*Подсказка в 12:34*\n\n- Оплата после макетов.\n- Счёт в пятницу.\n\n\
         ### Что сказать сейчас\n\n*Подсказка в 62:05*\n\nСпросить про сроки.\n"
    );
    // Nothing is announced that is not there.
    let plain = export::markdown(&call(), &WORDS);
    assert!(!plain.contains("Итоги") && !plain.contains("Вопросы") && !plain.contains("##"));
    let empty = Summary { text: " \n".into(), model: String::new(), created_at: String::new() };
    assert_eq!(export::markdown(&Entry { summary: Some(empty), ..call() }, &WORDS), plain);
}

/// The parts that make an archive a document for Word, each of them XML that a strict reader takes.
fn parts_of(docx: &[u8]) -> std::collections::HashMap<String, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let names: Vec<String> = archive.file_names().flatten().map(|name| name.into_owned()).collect();
    let expected = [
        "[Content_Types].xml",
        "_rels/.rels",
        "word/document.xml",
        "word/_rels/document.xml.rels",
        "word/styles.xml",
        "word/settings.xml",
    ];
    assert_eq!(names, expected);
    let mut parts = std::collections::HashMap::new();
    for name in names {
        let mut xml = String::new();
        archive.by_name(&name).unwrap().read_to_string(&mut xml).unwrap();
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\""), "{name}");
        let mut reader = quick_xml::Reader::from_str(&xml);
        reader.config_mut().check_end_names = true;
        let mut open = 0;
        loop {
            match reader.read_event().unwrap_or_else(|error| panic!("{name}: {error}")) {
                quick_xml::events::Event::Start(_) => open += 1,
                quick_xml::events::Event::End(_) => open -= 1,
                quick_xml::events::Event::Eof => break,
                _ => {}
            }
        }
        assert_eq!(open, 0, "{name} closes everything it opens");
        parts.insert(name, xml);
    }
    parts
}

#[test]
fn word_gets_a_whole_document_and_gives_back_every_letter() {
    let docx = export::docx(&call(), &TIMED).unwrap();
    assert_eq!(read_back("Созвон с Мариной.docx", &docx), CALL);

    let parts = parts_of(&docx);
    // Every part is named in the list of contents, and reached from the part that needs it.
    for part in ["/word/document.xml", "/word/styles.xml", "/word/settings.xml"] {
        assert!(parts["[Content_Types].xml"].contains(&format!("PartName=\"{part}\"")), "{part}");
    }
    assert!(parts["_rels/.rels"].contains("Target=\"word/document.xml\""));
    for target in ["styles.xml", "settings.xml"] {
        assert!(parts["word/_rels/document.xml.rels"].contains(&format!("Target=\"{target}\"")), "{target}");
    }
    // Every style that the text uses is there, and the name of the recording is a heading for the outline.
    let (document, styles) = (&parts["word/document.xml"], &parts["word/styles.xml"]);
    for style in ["Heading1", "Subtitle", "List", "SubtleEmphasis"] {
        assert!(document.contains(&format!("w:val=\"{style}\"")), "{style} is used");
        assert!(styles.contains(&format!("w:styleId=\"{style}\"")), "{style} is known");
    }
    assert!(
        document.contains("<w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t xml:space=\"preserve\">Созвон с Мариной<")
    );
    assert!(document.contains("<w:b/><w:bCs/></w:rPr><w:t xml:space=\"preserve\">Я: </w:t>"), "the name is bold");
    assert!(document.contains("<w:pgSz w:w=\"11906\" w:h=\"16838\"/>"), "A4");
}

#[test]
fn a_pdf_gives_back_every_word_with_its_russian_letters() {
    let pdf = export::pdf(&call(), &TIMED).unwrap();
    assert_eq!(words_of(&read_back("Созвон с Мариной.pdf", &pdf)), words_of(CALL));

    assert!(pdf.starts_with(b"%PDF-1.") && pdf.ends_with(b"%%EOF"));
    let raw = String::from_utf8_lossy(&pdf);
    // Both fonts are inside, cut down to the letters in use, with a table that says which letter is which.
    for font in ["+Inter-Regular", "+Inter-SemiBold"] {
        assert_eq!(raw.matches(font).count(), 3, "{font}");
    }
    assert_eq!((raw.matches("/FontFile2 ").count(), raw.matches("/ToUnicode ").count()), (2, 2));
    assert!(pdf.len() < 40_000, "{} bytes: whole, the two fonts alone are 830 000", pdf.len());
    // The name of the recording is the title of the window that shows it. It is written in pairs of bytes.
    let title: Vec<u8> = "Созвон с Мариной".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let title: String = title.iter().map(|byte| format!("{byte:02X}")).collect();
    assert!(raw.contains(&format!("/Title <FEFF{title}>")) && raw.contains("/DisplayDocTitle true"));
}

/// The short call with what a model wrote about it: headings, a bold and a slanted word, points on two levels,
/// a task that is done and one that is not, numbers, and moments of the recording.
fn summed_up() -> Entry {
    let text = "## Коротко\nДоговорились о сроках: **12 дней** на прототип.\n\n\
                ## Решения\n- Берём первый вариант. [01:02]\n  - Второй проверим позже.\n\n\
                ## Задачи\n- [x] Марина пришлёт макеты до четверга [01:02].\n- [ ] Я проверю *контраст* подписей.\n\
                1. Сначала макеты.\n2. Потом тексты, 5 * 3 страницы.\n";
    let summary = Summary { text: text.into(), model: "Claude".into(), created_at: "2026-12-22T10:40:00.000Z".into() };
    Entry { summary: Some(summary), ..call() }
}

/// What that says in a document for Word or in a PDF, as their reader gives it back.
const SUMMED_UP: &str = "Созвон с Мариной\n\
                         22.12.2026 · 1 ч 2 мин · Russian\n\
                         Итоги\n\
                         Коротко\n\
                         Договорились о сроках: 12 дней на прототип.\n\
                         Решения\n\
                         • Берём первый вариант. [01:02]\n\
                         • Второй проверим позже.\n\
                         Задачи\n\
                         ✓ Марина пришлёт макеты до четверга [01:02].\n\
                         □ Я проверю контраст подписей.\n\
                         1. Сначала макеты.\n\
                         2. Потом тексты, 5 * 3 страницы.\n\
                         Текст\n\
                         00:00\tСобеседники: Всем привет, давайте начнём.\n\
                         01:02\tЯ: Привет! Меня слышно?\n\
                         62:05\tДа, слышно хорошо. Щёлкните «Ещё», чтобы увидеть объём.";

#[test]
fn the_summary_stands_before_the_conversation_in_a_document_for_word() {
    let docx = export::docx(&summed_up(), &TIMED).unwrap();
    keep("Созвон с итогами.docx", &docx);
    assert_eq!(read_back("Созвон с итогами.docx", &docx), SUMMED_UP);

    let parts = parts_of(&docx);
    let (document, styles) = (&parts["word/document.xml"], &parts["word/styles.xml"]);
    for style in ["Heading1", "Subtitle", "Heading2", "Heading3", "BodyText", "ListParagraph", "List", "SubtleEmphasis"]
    {
        assert!(document.contains(&format!("w:val=\"{style}\"")), "{style} is used");
        assert!(styles.contains(&format!("w:styleId=\"{style}\"")), "{style} is known");
    }
    // Both parts are headings for the outline, and what the model has put under headings stands a step below them.
    for (style, heading) in
        [("Heading2", "Итоги"), ("Heading3", "Коротко"), ("Heading3", "Задачи"), ("Heading2", "Текст")]
    {
        let paragraph =
            format!("<w:pStyle w:val=\"{style}\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{heading}</w:t>");
        assert!(document.contains(&paragraph), "{heading} is a {style}");
    }
    assert!(document.contains("<w:b/><w:bCs/></w:rPr><w:t xml:space=\"preserve\">12 дней</w:t>"), "bold stays bold");
    assert!(document.contains("<w:i/><w:iCs/></w:rPr><w:t xml:space=\"preserve\">контраст</w:t>"), "and slanted too");
    assert!(!document.contains("**") && !document.contains("## ") && !document.contains("[x]"), "no sign of Markdown");
    // A point of a list is its sign, a space and its text. Its further rows begin under the text: as far in as the
    // sign with its space is wide in Arial. One point inside another stands 12 points further in.
    for (sign, left, hanging) in [("•", 132, 132), ("•", 372, 132), ("✓", 185, 185), ("□", 185, 185), ("1.", 234, 234)]
    {
        let point = format!(
            "<w:pStyle w:val=\"ListParagraph\"/><w:ind w:left=\"{left}\" w:hanging=\"{hanging}\"/></w:pPr>\
             <w:r><w:t xml:space=\"preserve\">{sign} </w:t></w:r>"
        );
        assert!(document.contains(&point), "{sign} at {left}");
    }
    // A tab is half an inch in the previews of macOS and iOS. Only the times of the three lines are followed by one.
    assert_eq!(document.matches("<w:tab/>").count(), 3);
}

#[test]
fn the_summary_stands_before_the_conversation_in_a_pdf() {
    let pdf = export::pdf(&summed_up(), &TIMED).unwrap();
    keep("Созвон с итогами.pdf", &pdf);
    let back = read_back("Созвон с итогами.pdf", &pdf);
    assert_eq!(words_of(&back), words_of(SUMMED_UP));
    // Every paragraph of the summary is a line of its own, with its sign in front of it.
    let read: Vec<String> = back.lines().map(|line| words_of(line).join(" ")).collect();
    for line in ["Итоги", "Коротко", "• Берём первый вариант. [01:02]", "✓ Марина пришлёт макеты до четверга [01:02]."]
    {
        assert!(read.iter().any(|read| read == line), "{line:?} in {read:?}");
    }
    assert_eq!(pages(&pdf).len(), 1);
    assert!(pdf.len() < 45_000, "{} bytes", pdf.len());
}

#[test]
fn nothing_is_announced_in_a_document_that_is_not_there() {
    // Without a summary there is no heading for one, and none above the conversation either.
    for bytes in [export::docx(&call(), &TIMED).unwrap(), export::pdf(&call(), &TIMED).unwrap()] {
        let kind = if bytes.starts_with(b"PK") { "docx" } else { "pdf" };
        let back = read_back(&format!("Созвон.{kind}"), &bytes);
        assert!(!back.contains("Итоги") && !back.contains("Текст"), "{back}");
    }
    // A summary that says nothing is none: the documents are the same to the last byte.
    for nothing in [" \n", "---", "\n\n***\n"] {
        let empty = Summary { text: nothing.into(), model: String::new(), created_at: String::new() };
        let entry = Entry { summary: Some(empty), ..call() };
        assert_eq!(export::docx(&entry, &TIMED).unwrap(), export::docx(&call(), &TIMED).unwrap(), "{nothing:?}");
        assert_eq!(export::pdf(&entry, &TIMED).unwrap(), export::pdf(&call(), &TIMED).unwrap(), "{nothing:?}");
    }
    // A summary of a recording that has lost its lines: there is no conversation to put a heading on.
    let alone = Entry { segments: Vec::new(), ..summed_up() };
    let expected = SUMMED_UP.split_once("\nТекст\n").unwrap().0;
    assert_eq!(read_back("Итоги.docx", &export::docx(&alone, &TIMED).unwrap()), expected);
    assert_eq!(words_of(&read_back("Итоги.pdf", &export::pdf(&alone, &TIMED).unwrap())), words_of(expected));
    // Whoever has no words for the headings gets the two parts without them.
    let wordless = Words { summary: "", text: " ", ..TIMED };
    let expected = SUMMED_UP.replace("\nИтоги\n", "\n").replace("\nТекст\n", "\n");
    assert_eq!(read_back("Без слов.docx", &export::docx(&summed_up(), &wordless).unwrap()), expected);
    assert_eq!(
        words_of(&read_back("Без слов.pdf", &export::pdf(&summed_up(), &wordless).unwrap())),
        words_of(&expected)
    );
}

#[test]
fn what_would_break_a_page_arrives_in_a_summary_as_it_was_written() {
    let text = "## Отчёт <Q&A> & \"R&D\"\nЦена <b>со скидкой</b> & доставка: 5 > 3, ]]> </w:t> &#0; &lt;\n\
                - my_file_name и C:\\Users\n- `cargo test` и \\*не курсив\\*\n```\n# не заголовок <w:p/>\n```";
    let summary = Summary { text: text.into(), model: String::new(), created_at: String::new() };
    let entry = Entry { summary: Some(summary), ..recording("Шум.wav", Vec::new()) };
    let expected = "Шум\n22.12.2026\nИтоги\nОтчёт <Q&A> & \"R&D\"\n\
                    Цена <b>со скидкой</b> & доставка: 5 > 3, ]]> </w:t> &#0; &lt;\n\
                    • my_file_name и C:\\Users\n• cargo test и *не курсив*\n# не заголовок <w:p/>";
    let (docx, pdf) = (export::docx(&entry, &WORDS).unwrap(), export::pdf(&entry, &WORDS).unwrap());
    parts_of(&docx);
    assert_eq!(read_back("Шум.docx", &docx), expected);
    assert_eq!(words_of(&read_back("Шум.pdf", &pdf)), words_of(expected));
}

#[test]
fn a_long_summary_goes_on_to_the_next_page_and_keeps_its_margins() {
    // Sixty parts, each with a heading, a paragraph that takes several rows, and three points.
    let part = |number: usize| {
        format!(
            "## Часть {number}\nВ части №{number} обсудили **сроки**, бюджет и состав команды, а ещё долго спорили о том, \
             нужно ли показывать прототип заказчику до конца недели или лучше подождать текстов от редактора.\n\
             - Первое решение части {number}: берём вариант с ценой и кнопкой на экране, а галерею оставляем \
             в карточке, чтобы покупателю не приходилось возвращаться назад.\n- Второе.\n  - С уточнением.\n"
        )
    };
    let text: String = (0..60).map(part).collect();
    let summary = Summary { text, model: String::new(), created_at: String::new() };
    let entry = Entry { summary: Some(summary), ..call() };
    let (docx, pdf) = (export::docx(&entry, &TIMED).unwrap(), export::pdf(&entry, &TIMED).unwrap());
    keep("Длинные итоги.docx", &docx);
    keep("Длинные итоги.pdf", &pdf);
    let back = words_of(&read_back("Длинные итоги.pdf", &pdf)).join(" ");
    let numbers: Vec<usize> =
        back.split('№').skip(1).map(|rest| rest.split(' ').next().unwrap().parse().unwrap()).collect();
    assert_eq!(numbers, (0..60).collect::<Vec<_>>(), "every part once, in its order");
    assert!(back.contains("• С уточнением. Текст 00:00 Собеседники:"), "the conversation follows the summary");

    let pages = pages(&pdf);
    assert!((10..18).contains(&pages.len()), "{} pages", pages.len());
    // Page after page, the PDF says what the document for Word says, and besides that only the numbers of its pages.
    let mut paper: Vec<&str> = back.split(' ').collect();
    for page in (1..=pages.len()).rev() {
        let number = [page.to_string(), "/".to_owned(), pages.len().to_string()];
        let place = paper.windows(3).rposition(|words| words == number).unwrap();
        paper.drain(place..place + 3);
    }
    assert!(paper == words_of(&read_back("Длинные итоги.docx", &docx)), "the two documents say different things");
    // No heading is the last thing on its page, with its text on the next one.
    for page in 1..=pages.len() {
        let above = back.split(&format!(" {page} / {} ", pages.len())).next().unwrap();
        let last: Vec<&str> = above.rsplit(' ').take(2).collect();
        assert!(last[1] != "Часть" && last[0] != "Итоги" && last[0] != "Текст", "page {page} ends with {last:?}");
    }
    for (number, page) in pages.iter().enumerate() {
        let (text, foot): (Vec<_>, Vec<_>) = places(page).into_iter().partition(|(_, up)| *up > 40.0);
        let ups = text.iter().map(|(_, up)| *up);
        let (lowest, highest) = (ups.clone().fold(f32::MAX, f32::min), ups.fold(0.0, f32::max));
        assert!(
            text.iter().all(|(left, _)| *left >= 62.0) && lowest >= 62.0 && highest <= 779.9,
            "page {}: {lowest} to {highest}",
            number + 1
        );
        assert_eq!(foot.len(), 1, "page {}: its number", number + 1);
    }
}

#[test]
fn the_names_of_the_speakers_can_be_left_out() {
    let expected = "Созвон с Мариной\n\
                    22.12.2026 · 1 ч 2 мин · Russian\n\
                    00:00\tВсем привет, давайте начнём.\n\
                    01:02\tПривет! Меня слышно?\n\
                    62:05\tДа, слышно хорошо. Щёлкните «Ещё», чтобы увидеть объём.";
    let markdown = export::markdown(&call(), &NO_NAMES);
    assert!(markdown.contains("\n\n[01:02] Привет! Меня слышно?\n\n") && !markdown.contains("**"), "{markdown}");
    assert_eq!(read_back("Без имён.docx", &export::docx(&call(), &NO_NAMES).unwrap()), expected);
    assert_eq!(words_of(&read_back("Без имён.pdf", &export::pdf(&call(), &NO_NAMES).unwrap())), words_of(expected));
    // Without a bold name the second font is not needed for anything but the heading.
    let named = export::pdf(&call(), &TIMED).unwrap();
    assert!(export::pdf(&call(), &NO_NAMES).unwrap().len() < named.len());

    // Other names than the usual ones, with a space in them.
    let teams =
        Words { names: Some(SpeakerNames { me: "Наша команда", others: "Заказчик" }), ..WORDS };
    assert!(export::markdown(&call(), &teams).contains("[01:02] **Наша команда:** Привет!"));
    assert!(
        read_back("Команды.docx", &export::docx(&call(), &teams).unwrap()).contains("01:02\tНаша команда: Привет!")
    );
    let pdf = read_back("Команды.pdf", &export::pdf(&call(), &teams).unwrap());
    assert!(pdf.contains("Заказчик: Всем привет") && pdf.contains("Наша команда: Привет!"), "{pdf}");
}

#[test]
fn what_would_break_markdown_or_xml_arrives_as_it_was_said() {
    let hard = "Цена <b>*со скидкой*</b> & доставка: 5 > 3, \"R&D\" и 'my_file' — [музыка] &amp; `код` C:\\Users";
    let lines =
        vec![said(5.0, Some(Speaker::Me), hard), said(9.0, Some(Speaker::Others), "]]> <w:p/> </w:t> &#0; &lt;")];
    let names = Words { names: Some(SpeakerNames { me: "Я & <мы>", others: "*Они*" }), ..WORDS };
    let entry = recording("Отчёт <Q&A> #1 *final*.m4a", lines);

    let markdown = export::markdown(&entry, &names);
    assert!(markdown.starts_with("# Отчёт \\<Q&A> #1 \\*final\\*\n\n"), "{markdown}");
    assert!(markdown.contains(
        "[00:05] **Я & \\<мы>:** Цена \\<b>\\*со скидкой\\*\\</b> & доставка: 5 > 3, \"R&D\" и 'my\\_file' — \
         \\[музыка\\] \\&amp; \\`код\\` C:\\\\Users\n\n"
    ));
    assert!(markdown.contains("[00:09] **\\*Они\\*:** \\]\\]> \\<w:p/> \\</w:t> \\&#0; \\&lt;\n"), "{markdown}");

    let expected = format!(
        "Отчёт <Q&A> #1 *final*\n22.12.2026\n00:05\tЯ & <мы>: {hard}\n00:09\t*Они*: ]]> <w:p/> </w:t> &#0; &lt;"
    );
    let (docx, pdf) = (export::docx(&entry, &names).unwrap(), export::pdf(&entry, &names).unwrap());
    keep("Трудные знаки.docx", &docx);
    keep("Трудные знаки.pdf", &pdf);
    assert_eq!(read_back("Отчёт.docx", &docx), expected);
    assert_eq!(words_of(&read_back("Отчёт.pdf", &pdf)), words_of(&expected));

    // Signs that only steer a teletype have no place in XML: with one of them inside, Word opens nothing at all.
    // They are left out, a line that was broken in two is one again, and the letters around them stay.
    let noise = vec![said(0.0, None, "Раз\u{0}два\u{1b}[0m три\u{b}\u{fffe}\u{ffff}\r\nчетыре\tпять")];
    let entry = recording("Шум.wav", noise);
    assert_eq!(
        read_back("Шум.docx", &export::docx(&entry, &WORDS).unwrap()),
        "Шум\n22.12.2026\n00:00\tРаздва[0m три четыре пять"
    );
    assert_eq!(
        export::markdown(&entry, &WORDS),
        "# Шум\n\n*22.12.2026*\n\n[00:00] Раздва\\[0m три\u{fffe}\u{ffff} четыре пять\n"
    );
    let pdf = read_back("Шум.pdf", &export::pdf(&entry, &WORDS).unwrap());
    assert!(pdf.contains("Раздва[0m три") && pdf.ends_with("четыре пять"), "{pdf:?}");
}

#[test]
fn a_recording_without_a_word_is_still_a_document() {
    let silent = Entry { audio_duration: Some(74.0), ..recording("Тишина.m4a", Vec::new()) };
    let words = Words { length: "1 мин 14 с", ..WORDS };
    assert_eq!(export::markdown(&silent, &words), "# Тишина\n\n*22.12.2026 · 1 мин 14 с*\n");
    assert_eq!(read_back("Тишина.docx", &export::docx(&silent, &words).unwrap()), "Тишина\n22.12.2026 · 1 мин 14 с");
    let pdf = export::pdf(&silent, &words).unwrap();
    assert_eq!(words_of(&read_back("Тишина.pdf", &pdf)), ["Тишина", "22.12.2026", "·", "1", "мин", "14", "с"]);
    assert_eq!(pages(&pdf).len(), 1);

    // Nothing is known but the name, and then not even that. Lines that say nothing keep their time.
    let nothing = Words { date: "", ..WORDS };
    let bare = recording("Тишина", vec![said(3.0, Some(Speaker::Me), " "), said(8.0, None, "")]);
    assert_eq!(export::markdown(&bare, &nothing), "# Тишина\n\n[00:03] **Я:**\n\n[00:08]\n");
    assert_eq!(read_back("Тишина.docx", &export::docx(&bare, &nothing).unwrap()), "Тишина\n00:03\tЯ:\n00:08");
    assert_eq!(
        words_of(&read_back("Тишина.pdf", &export::pdf(&bare, &nothing).unwrap())),
        ["Тишина", "00:03", "Я:", "00:08"]
    );
    let nameless = recording("", Vec::new());
    assert_eq!(export::markdown(&nameless, &nothing), "# \n");
    assert!(export::docx(&nameless, &nothing).unwrap().starts_with(b"PK"));
    let pdf = export::pdf(&nameless, &nothing).unwrap();
    let raw = String::from_utf8_lossy(&pdf);
    assert!(pages(&pdf).len() == 1 && !raw.contains("/FontFile2") && !raw.contains("/Title"), "an empty page: {raw}");
}

#[test]
fn five_thousand_lines_come_out_whole_and_without_a_wait() {
    let line = |number: usize| {
        let speaker = if number.is_multiple_of(3) { Speaker::Me } else { Speaker::Others };
        let text = format!("Реплика №{number}: макеты будут к четвергу, а тексты пришлю сегодня до вечера.");
        said(number as f64 * 7.3, Some(speaker), &text)
    };
    let long =
        Entry { audio_duration: Some(36_500.0), ..recording("Марафон.m4a", (0..5000).map(line).collect()) };
    let timed = |what: &str, make: &dyn Fn() -> Vec<u8>| {
        let started = Instant::now();
        let made = make();
        let took = started.elapsed();
        println!("5000 lines as {what}: {} ms, {} bytes", took.as_millis(), made.len());
        // A few seconds on a slow and busy computer. Half a minute would mean that every line costs more than the
        // one before it.
        assert!(took < Duration::from_secs(30), "{what} took {took:?}");
        made
    };
    let markdown = timed("markdown", &|| export::markdown(&long, &WORDS).into_bytes());
    let docx = timed("docx", &|| export::docx(&long, &WORDS).unwrap());
    let pdf = timed("pdf", &|| export::pdf(&long, &WORDS).unwrap());
    keep("Пять тысяч строк.pdf", &pdf);

    // Every line once, in its order, with the time that it has ten hours into the recording.
    let numbers = |text: &str| -> Vec<usize> {
        let numbered = text.split_whitespace().filter_map(|word| word.strip_prefix('№'));
        numbered.map(|number| number.trim_end_matches(':').parse().unwrap()).collect()
    };
    let all: Vec<usize> = (0..5000).collect();
    let markdown = String::from_utf8(markdown).unwrap();
    assert_eq!(numbers(&markdown), all);
    assert!(markdown.ends_with(
        "[608:12] **Собеседники:** Реплика №4999: макеты будут к четвергу, а тексты пришлю сегодня до вечера.\n"
    ));
    let word = read_back("Марафон.docx", &docx);
    assert_eq!((numbers(&word), word.lines().count()), (all.clone(), 5002));
    assert!(
        word.ends_with(
            "608:12\tСобеседники: Реплика №4999: макеты будут к четвергу, а тексты пришлю сегодня до вечера."
        )
    );
    let text = words_of(&read_back("Марафон.pdf", &pdf)).join(" ");
    assert_eq!(numbers(&text), all);
    assert!(
        text.contains("608:12 Собеседники: Реплика №4999: макеты будут к четвергу, а тексты пришлю сегодня до вечера.")
    );

    // Every page keeps to its margins, is filled to the foot, and says which of how many it is.
    let pages = pages(&pdf);
    assert!((200..240).contains(&pages.len()), "{} pages", pages.len());
    assert!(pdf.len() < 1_000_000, "{} bytes", pdf.len());
    for (number, page) in pages.iter().enumerate() {
        let (text, foot): (Vec<_>, Vec<_>) = places(page).into_iter().partition(|(_, up)| *up > 40.0);
        let ups = text.iter().map(|(_, up)| *up);
        let (lowest, highest) = (ups.clone().fold(f32::MAX, f32::min), ups.fold(0.0, f32::max));
        assert!(
            text.iter().all(|(left, _)| *left >= 62.0) && lowest >= 62.0 && highest <= 779.9,
            "page {}",
            number + 1
        );
        // No more room is left at the foot than the next line with its second row would have needed.
        assert!(
            highest > 755.0 && (lowest < 105.0 || number + 1 == pages.len()),
            "page {}: {lowest} to {highest}",
            number + 1
        );
        // One piece stands below the text: the number of the page, in the middle.
        assert!(
            foot.len() == 1 && (270.0..300.0).contains(&foot[0].0) && foot[0].1 == 34.0,
            "page {}: {foot:?}",
            number + 1
        );
    }
    assert!(text.contains(&format!(" 1 / {} ", pages.len())) && text.ends_with(&format!(" {0} / {0}", pages.len())));
}

#[test]
fn a_word_longer_than_a_line_is_cut_and_not_lost() {
    let long: String = "Превысокомногорассмотрительствующий".chars().cycle().take(700).collect();
    let text = format!("Слово: {long} и всё.");
    let entry = recording("Длинное слово.m4a", vec![said(0.0, Some(Speaker::Me), &text)]);
    assert!(export::markdown(&entry, &WORDS).contains(&format!("[00:00] **Я:** {text}\n")));
    assert_eq!(
        read_back("Слово.docx", &export::docx(&entry, &WORDS).unwrap()),
        format!("Длинное слово\n22.12.2026\n00:00\tЯ: {text}")
    );

    let pdf = export::pdf(&entry, &WORDS).unwrap();
    keep("Длинное слово.pdf", &pdf);
    let back = read_back("Слово.pdf", &pdf);
    // Put together again, the pieces are the word. No piece is longer than a line can hold.
    let pieces: Vec<&str> = back.split_once("Слово:").unwrap().1.split_whitespace().collect();
    let (pieces, tail) = pieces.split_at(pieces.len() - 2);
    assert_eq!((pieces.concat(), tail), (long.clone(), ["и", "всё."].as_slice()));
    assert!(pieces.len() >= 9 && pieces.iter().all(|piece| piece.chars().count() <= 90), "{pieces:?}");
    // It begins on a line of its own, and every line begins where the text does.
    let page = &pages(&pdf)[0];
    let starts: Vec<f32> = places(page).iter().skip(5).map(|(left, _)| *left).collect();
    assert!(starts.len() >= 10 && starts.iter().all(|left| *left == starts[0]), "{starts:?}");

    // A name of a file without a single space is the same case, in the big letters of the heading.
    let entry = recording(&format!("{long}.m4a"), Vec::new());
    let pdf = export::pdf(&entry, &WORDS).unwrap();
    let back = read_back("Имя.pdf", &pdf);
    assert_eq!(words_of(&back).concat(), format!("{long}22.12.2026"));
    assert!(back.lines().count() > 15, "{back}");
}

#[test]
fn a_sign_that_the_font_lacks_is_a_box_on_paper_and_itself_in_a_copy() {
    // Japanese, Arabic, an emoji with the sign that picks its drawing, and a letter that came in two pieces.
    let text = "Привет, 日本語 и مرحبا 🎧\u{fe0f} и\u{306}од";
    let entry = recording("🎧 Подкаст 日本.mp3", vec![said(0.0, Some(Speaker::Others), text)]);
    let pdf = export::pdf(&entry, &WORDS).unwrap();
    keep("Знаки без рисунка.pdf", &pdf);
    // Echo's reader takes the letters in the order of the file. A program that expects Arabic to be drawn from the
    // right turns such a word around: with no drawings for it, the PDF does not lay it out that way.
    let back = read_back("Подкаст.pdf", &pdf);
    assert_eq!(
        words_of(&back),
        words_of("🎧 Подкаст 日本 22.12.2026 00:00 Собеседники: Привет, 日本語 и مرحبا 🎧 йод")
    );
    // The boxes cost next to nothing: all of them are one drawing.
    let plain = recording("Подкаст.mp3", vec![said(0.0, Some(Speaker::Others), "Привет, и йод")]);
    let without = export::pdf(&plain, &WORDS).unwrap().len();
    assert!(pdf.len() < without + 400, "{} bytes more for ten boxes", pdf.len() - without);

    // Word and Markdown leave the choice of a font to whoever opens them, so they keep every sign as it is.
    assert!(export::markdown(&entry, &WORDS).contains(&format!("[00:00] **Собеседники:** {text}\n")));
    assert!(read_back("Подкаст.docx", &export::docx(&entry, &WORDS).unwrap()).ends_with(text));
}

#[test]
fn the_same_recording_gives_the_same_file_again() {
    // No clock and no chance is in them, so a second export is not a change for whoever keeps files in step.
    let call = call();
    assert_eq!(export::docx(&call, &WORDS).unwrap(), export::docx(&call, &WORDS).unwrap());
    assert_eq!(export::pdf(&call, &WORDS).unwrap(), export::pdf(&call, &WORDS).unwrap());
    assert_ne!(export::pdf(&call, &WORDS).unwrap(), export::pdf(&call, &NO_NAMES).unwrap());
}

/// An hour of two people talking about a redesign: about nine thousand words, as people say them in that time. No
/// two phrases are alike, but each is put together from the same few dozen pieces.
fn an_hour_long_call(word: &mut dyn FnMut(&str) -> String) -> Entry {
    const BEGINNINGS: [&str; 12] = [
        "Смотрите,",
        "Да,",
        "Хорошо,",
        "Кстати,",
        "Честно говоря,",
        "По моим данным,",
        "Если коротко,",
        "Как и договаривались,",
        "Судя по отзывам,",
        "Я проверила:",
        "Насколько я помню,",
        "Важный момент:",
    ];
    const THINGS: [&str; 12] = [
        "карточка товара",
        "новая галерея",
        "кнопка покупки",
        "тёмная тема",
        "страница оплаты",
        "мобильная версия",
        "форма заявки",
        "рассылка для новых покупателей",
        "лента отзывов",
        "строка поиска",
        "корзина",
        "страница каталога в iOS",
    ];
    const STATES: [&str; 12] = [
        "выглядит лучше, чем мы ожидали,",
        "пока не готова к релизу,",
        "требует ещё одного круга правок,",
        "уже прошла тестирование,",
        "вызывает вопросы у поддержки,",
        "работает медленнее на старых телефонах,",
        "нравится почти всем участникам интервью,",
        "ломается при длинных названиях,",
        "стала заметно проще,",
        "ждёт текстов от редактора,",
        "упирается в ограничения платёжной системы,",
        "почти не отличается от макета в Figma,",
    ];
    const ENDINGS: [&str; 12] = [
        "поэтому предлагаю показать её на демо в четверг.",
        "и это нужно исправить до конца спринта.",
        "так что переносим задачу на следующую неделю.",
        "и я бы не стала с этим спешить.",
        "давайте вернёмся к этому после аналитики.",
        "а цифры посмотрим в пятницу, в 15:30.",
        "но решение остаётся за вами.",
        "поэтому сначала спросим у юристов.",
        "и на это уйдёт ещё дня три, не меньше.",
        "так что можно выкатывать на 10 % пользователей.",
        "и об этом стоит написать в итогах встречи.",
        "а остальное обсудим отдельно?",
    ];
    // The same numbers every time, so the same call every time.
    let mut chance = 2026u64;
    let mut pick = move |from: &[&'static str; 12]| {
        chance = chance.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        from[(chance >> 33) as usize % from.len()]
    };
    let mut segments = Vec::new();
    let (mut at, mut turn) = (0.0, 0usize);
    while at < 3600.0 {
        // One to three phrases, as a turn in a talk goes.
        let phrases: Vec<String> = (0..1 + turn % 3)
            .map(|_| [pick(&BEGINNINGS), pick(&THINGS), pick(&STATES), pick(&ENDINGS)].map(&mut *word).join(" "))
            .collect();
        let text = phrases.join(" ");
        let speaker = if turn % 5 < 3 { Speaker::Others } else { Speaker::Me };
        segments.push(said(at, Some(speaker), &text));
        at += 0.4 * text.split_whitespace().count() as f64;
        turn += 1;
    }
    Entry {
        audio_duration: Some(at),
        detected_language: Some("Russian".into()),
        ..recording("Созвон по редизайну.m4a", segments)
    }
}

#[test]
fn an_hour_of_talk_makes_three_small_files() {
    let call = an_hour_long_call(&mut |piece| piece.to_owned());
    let count =
        |call: &Entry| call.segments.iter().map(|segment| segment.text.split_whitespace().count()).sum::<usize>();
    assert!((8500..9500).contains(&count(&call)), "{} words", count(&call));

    let markdown = export::markdown(&call, &WORDS);
    let docx = export::docx(&call, &WORDS).unwrap();
    let pdf = export::pdf(&call, &WORDS).unwrap();
    keep("Созвон по редизайну.md", markdown.as_bytes());
    keep("Созвон по редизайну.docx", &docx);
    keep("Созвон по редизайну.pdf", &pdf);
    let pages = pages(&pdf).len();
    println!(
        "an hour, {} lines: markdown {} bytes, docx {} bytes, pdf {} bytes on {pages} pages",
        call.segments.len(),
        markdown.len(),
        docx.len(),
        pdf.len()
    );
    assert!(pdf.len() < 150_000 && docx.len() < 50_000, "pdf {} bytes, docx {} bytes", pdf.len(), docx.len());
    // Page after page, the PDF says what the document for Word says, and besides that only the numbers of its pages.
    let (word, paper) = (read_back("Созвон.docx", &docx), read_back("Созвон.pdf", &pdf));
    let mut paper = words_of(&paper);
    for page in (1..=pages).rev() {
        let number = [page.to_string(), "/".to_owned(), pages.to_string()];
        let place = paper.windows(3).rposition(|words| words == number).unwrap();
        paper.drain(place..place + 3);
    }
    assert_eq!(paper, words_of(&word));

    // People repeat themselves less than these phrases do, and a text packs the worse the less it repeats. So the
    // same hour once more, with every word spelled in a way of its own: no real call can be harder to pack.
    let mut number = 0u32;
    let mut spell = |piece: &str| {
        let words = piece.split(' ').map(|_| {
            number += 1;
            // Six of the thirty-two small letters, chosen by the number of the word.
            let letter =
                |place: u32| char::from_u32(0x430 + (number.wrapping_mul(2_654_435_761) >> (place * 5)) % 32u32);
            (0..6).filter_map(letter).collect::<String>()
        });
        words.collect::<Vec<_>>().join(" ")
    };
    let unlike = an_hour_long_call(&mut spell);
    let (docx, pdf) = (export::docx(&unlike, &WORDS).unwrap(), export::pdf(&unlike, &WORDS).unwrap());
    println!("the same hour without a word said twice: docx {} bytes, pdf {} bytes", docx.len(), pdf.len());
    assert!(pdf.len() < 400_000 && docx.len() < 200_000, "pdf {} bytes, docx {} bytes", pdf.len(), docx.len());
}
