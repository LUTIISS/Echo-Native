use std::io::Write as _;

use super::*;

/// The smallest file that Word or PowerPoint would write.
fn office_file(path: &Path, parts: &[(&str, &str)]) {
    let mut archive = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, xml) in parts {
        archive.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(xml.as_bytes()).unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn reads_word_and_powerpoint() {
    let dir = tempfile::tempdir().unwrap();
    let word = dir.path().join("Договор.docx");
    let paragraph = |text: &str| format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>");
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(text));
    let xml = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"w\"><w:body>{}{}<w:tbl><w:tr>{}{}</w:tr></w:tbl></w:body></w:document>",
        paragraph("Прототип &amp; тесты"),
        paragraph("Срок &#8212; 12 дней"),
        cell("Этап"),
        cell("Цена"),
    );
    office_file(&word, &[("word/document.xml", &xml), ("word/styles.xml", "<x><w:t>нет</w:t></x>")]);
    assert_eq!(read(&word).unwrap(), "Прототип & тесты\nСрок — 12 дней\nЭтап | Цена |");

    let slides = dir.path().join("Показ.pptx");
    let slide =
        |text: &str| format!("<p:sld xmlns:p=\"p\" xmlns:a=\"a\"><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>");
    let parts = [("ppt/slides/slide10.xml", slide("Десятый")), ("ppt/slides/slide2.xml", slide("Второй"))];
    office_file(&slides, &parts.each_ref().map(|(name, xml)| (*name, xml.as_str())));
    assert_eq!(read(&slides).unwrap(), "Второй\n\nДесятый");
}

#[test]
fn reads_old_russian_text_and_admits_what_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old.txt");
    std::fs::write(&old, [0xcf, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2, 0x20, 0xb9, 0x31]).unwrap();
    assert_eq!(read(&old).unwrap(), "Привет №1");
    let broken = dir.path().join("broken.pdf");
    std::fs::write(&broken, "%PDF-1.4 nonsense").unwrap();
    assert!(read(&broken).is_err());
}

fn project(dir: &Path, files: &[(&str, &str)]) -> (Library, Folder) {
    let documents = dir.join("Документы");
    std::fs::create_dir_all(documents.join("node_modules")).unwrap();
    for (name, text) in files {
        std::fs::write(documents.join(name), text).unwrap();
    }
    std::fs::write(documents.join("node_modules/readme.md"), "чужое").unwrap();
    std::fs::write(documents.join("photo.png"), "нет").unwrap();
    let library = Library::open(dir.join("Echo")).unwrap();
    let folder = library.create_folder("Пекарня", None).unwrap();
    library.set_project(&folder.id, "Приложение для пекарни «Колос»".into(), vec![documents]).unwrap();
    let folder = library.metadata().folder(&folder.id).unwrap().clone();
    (library, folder)
}

#[test]
fn finds_the_passage_that_answers_the_question() {
    let dir = tempfile::tempdir().unwrap();
    let filler = "Общие положения о порядке взаимодействия сторон и хранении переписки.\n\n".repeat(60);
    let offer = format!(
        "{filler}Прототип приложения делаем за 12 рабочих дней.\n\n{filler}Поддержка стоит 30 000 рублей в месяц.\n\n{filler}"
    );
    let (library, folder) = project(dir.path(), &[("Предложение.md", &offer), ("Заметки.txt", &filler)]);
    let mut progress = Vec::new();
    let project = Project::open(&library, &folder, |done, all| progress.push((done, all))).unwrap();
    assert_eq!(progress, [(0, 2), (1, 2), (2, 2)], "only the two documents, not the rest of the folder");

    let first = |question: &str| project.passages(question, 1800).concat();
    assert!(first("А сколько дней уйдёт на прототипы?").contains("12 рабочих дней"));
    assert!(first("сколько будет стоить поддержка").contains("30 000 рублей"));
    assert!(first("сколько будет стоить поддержка").starts_with("[Предложение.md]"));
    assert_eq!(first("погода на Марсе"), "");

    assert!(!project.fits(10_000) && project.background(10_000).len() < 10_000);
    assert!(project.background(1_000_000).contains("30 000 рублей"), "everything, if there is room");
}

/// For the summary of a call: what helps to understand it, and not everything there is.
#[test]
fn a_digest_has_what_belongs_to_what_was_said_and_leaves_the_rest_of_the_project_out() {
    let dir = tempfile::tempdir().unwrap();
    let offer = "Прототип каталога: 12 рабочих дней, 180 000 рублей. Макеты готовит Марина в Figma.\n\n".repeat(3);
    let recipes = "Тесто для ржаного хлеба замешивают вечером, утром ставят в печь.\n\n".repeat(400);
    let (library, folder) = project(dir.path(), &[("Предложение.txt", &offer), ("Рецепты.txt", &recipes)]);
    let project = Project::open(&library, &folder, |_, _| {}).unwrap();
    let digest = project.digest("[00:14] Others: А сколько дней займёт прототип каталога и сколько это рублей?", 4_000);
    assert!(digest.starts_with("# Project: "), "{digest}");
    assert!(digest.contains("[Предложение.txt]") && digest.contains("12 рабочих дней"), "{digest}");
    assert!(digest.contains("Names and terms") && digest.contains("Figma"), "{digest}");
    assert!(!digest.contains("ржаного хлеба"), "nobody has spoken about bread");
    assert!(project.background(200_000).len() > 5 * digest.len());
    // Nothing that belongs to it: the project in a few words, and no announcement of nothing.
    let nothing = project.digest("Алло, слышно?", 4_000);
    assert!(nothing.starts_with("# Project: ") && !nothing.contains("From the documents"), "{nothing}");
}

#[test]
fn only_changed_documents_are_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let (library, folder) = project(dir.path(), &[("a.txt", "Первый"), ("b.txt", "Второй")]);
    Project::open(&library, &folder, |_, _| {}).unwrap();
    // What Echo remembers differs from the file. If it is used, the file has not been read.
    let cache = library.project_path(&folder.id);
    let remembered =
        std::fs::read_to_string(&cache).unwrap().replace("Первый", "Запомнено").replace("Второй", "Запомнено");
    std::fs::write(&cache, remembered).unwrap();
    std::fs::write(dir.path().join("Документы/b.txt"), "Второй, исправленный").unwrap();
    let project = Project::open(&library, &folder, |_, _| {}).unwrap();
    let texts: Vec<&str> = project.documents.iter().map(|document| document.text.as_str()).collect();
    assert_eq!(texts, ["Запомнено", "Второй, исправленный"]);
    library.delete_folder(&folder.id).unwrap();
    assert!(!cache.exists());
}

#[test]
fn names_for_the_recognizer_are_names() {
    let dir = tempfile::tempdir().unwrap();
    let text = "Макеты готовит Марина в Figma. Вчера Марина показала их команде Acme.\n\
                Макеты в Figma смотрит команда. Потом с Acme созвонится Марина и обсудит макеты.\n"
        .to_owned()
        + &"Ещё немного обычного текста о работе над приложением и сроках. ".repeat(6);
    let (library, folder) = project(dir.path(), &[("План.txt", &text)]);
    let names = Project::open(&library, &folder, |_, _| {}).unwrap().names();
    assert_eq!(names, "Пекарня, Марина, Acme, Figma.");
}

/// A PDF with one page and one line on it, as small as the format allows.
fn pdf(line: &str) -> Vec<u8> {
    let page = format!("BT /F1 12 Tf 72 720 Td ({line}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_owned(),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
    ];
    let mut file = "%PDF-1.4\n".to_owned();
    let mut places = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        places.push(file.len());
        file += &format!("{} 0 obj\n{object}\nendobj\n", number + 1);
    }
    let table = file.len();
    file += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for place in places {
        file += &format!("{place:010} 00000 n \n");
    }
    file += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n", objects.len() + 1);
    file.into_bytes()
}

/// The smallest file that Excel would open: one sheet, with these rows.
fn workbook(path: &Path, rows: &str) {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const LINKS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let book = format!(
        "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{LINKS}\">\
         <sheets><sheet name=\"Смета\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
    );
    let links = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"{LINKS}/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"
    );
    // The second style is a date.
    let styles = format!(
        "<styleSheet xmlns=\"{MAIN}\">\
         <cellXfs count=\"2\"><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/></cellXfs></styleSheet>"
    );
    let sheet = format!("<worksheet xmlns=\"{MAIN}\"><sheetData>{rows}</sheetData></worksheet>");
    let package = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"{LINKS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
    );
    let parts = [
        ("_rels/.rels", package.as_str()),
        ("xl/workbook.xml", book.as_str()),
        ("xl/_rels/workbook.xml.rels", links.as_str()),
        ("xl/styles.xml", styles.as_str()),
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
    ];
    office_file(path, &parts);
}

#[test]
fn reads_pdf_and_excel() {
    let dir = tempfile::tempdir().unwrap();
    let offer = dir.path().join("Предложение.pdf");
    std::fs::write(&offer, pdf("The prototype takes 12 working days.")).unwrap();
    assert_eq!(read(&offer).unwrap(), "The prototype takes 12 working days.");

    let estimate = dir.path().join("Смета 2026.xlsx");
    let word = |cell: &str, text: &str| format!("<c r=\"{cell}\" t=\"inlineStr\"><is><t>{text}</t></is></c>");
    let rows = format!(
        "<row r=\"1\">{}{}{}</row>\
         <row r=\"2\">{}<c r=\"B2\"><v>120000</v></c><c r=\"C2\" s=\"1\"><v>46023</v></c></row>\
         <row r=\"4\">{}<c r=\"B4\"><v>120000.5</v></c></row>",
        word("A1", "Этап"),
        word("B1", "Цена"),
        word("C1", "Срок"),
        word("A2", "Прототип"),
        word("A4", "Итого"),
    );
    workbook(&estimate, &rows);
    // A row with nothing in it is left out, and a date reads the way it is written in Russia.
    assert_eq!(read(&estimate).unwrap(), "Смета\nЭтап | Цена | Срок\nПрототип | 120000 | 01.01.2026\nИтого | 120000.5");
}

#[test]
fn text_is_read_in_every_encoding_that_windows_has_written_it_in() {
    let dir = tempfile::tempdir().unwrap();
    let read_bytes = |name: &str, bytes: &[u8]| {
        let file = dir.path().join(name);
        std::fs::write(&file, bytes).unwrap();
        read(&file).map_err(|error| error.to_string())
    };
    let text = "Срок — 12 дней, «под ключ».";
    // Notepad of today, and Notepad of yesterday with its mark in front.
    assert_eq!(read_bytes("utf8.txt", text.as_bytes()).as_deref(), Ok(text));
    assert_eq!(read_bytes("mark.txt", &[b"\xef\xbb\xbf", text.as_bytes()].concat()).as_deref(), Ok(text));
    // The PowerShell of Windows, and "Unicode text" from Excel: two bytes for every letter, either way round.
    let utf16 =
        |unit: fn(u16) -> [u8; 2], mark: &[u8]| [mark.to_vec(), text.encode_utf16().flat_map(unit).collect()].concat();
    assert_eq!(read_bytes("utf16.txt", &utf16(u16::to_le_bytes, b"\xff\xfe")).as_deref(), Ok(text));
    assert_eq!(read_bytes("utf16be.csv", &utf16(u16::to_be_bytes, b"\xfe\xff")).as_deref(), Ok(text));
    // Windows-1251, with the signs that a typist uses: quotes of both kinds, a dash, dots, a number sign.
    let old = b"\xd1\xf0\xee\xea \x97 12 \xe4\xed\xe5\xe9\x85 \xab\xef\xee\xe4 \xea\xeb\xfe\xf7\xbb, \
                \x93\xea\xe0\xea \xe5\xf1\xf2\xfc\x94 \xb9 5, 20\xb0";
    assert_eq!(read_bytes("old.txt", old).as_deref(), Ok("Срок — 12 дней… «под ключ», “как есть” № 5, 20°"));
    // And with the letters of its neighbours.
    assert_eq!(
        read_bytes("kyiv.txt", b"\xcf\xf0\xe8\xe2\xb3\xf2, \xd3\xea\xf0\xe0\xbf\xed\xee!").as_deref(),
        Ok("Привіт, Україно!")
    );

    // A file that was cut in the middle of a letter is still what it was, up to that letter.
    let cut = &text.as_bytes()[..text.len() - 2];
    assert_eq!(read_bytes("cut.md", cut).as_deref(), Ok("Срок — 12 дней, «под ключ\u{fffd}"));
    assert_eq!(
        read_bytes("short.txt", b"Total for M\xc3\xbcller: 5 \xe2\x82").as_deref(),
        Ok("Total for Müller: 5 \u{fffd}")
    );
    // A text that was damaged before somebody saved it again is what it is: nothing in it is guessed anew.
    assert_eq!(read_bytes("saved.txt", "abc \u{fffd}\u{fffd}".as_bytes()).as_deref(), Ok("abc \u{fffd}\u{fffd}"));
    // One word of Russian in the old encoding is not taken for a mistake in the new one.
    assert_eq!(read_bytes("price.csv", b"Total;5 \xf0\xf3\xe1.").as_deref(), Ok("Total;5 руб."));
}

#[test]
fn what_is_no_document_says_so_instead_of_becoming_nonsense() {
    let dir = tempfile::tempdir().unwrap();
    let problem = |name: &str, bytes: &[u8]| {
        let file = dir.path().join(name);
        std::fs::write(&file, bytes).unwrap();
        read(&file).map(|text| text.chars().take(40).collect::<String>()).map_err(|error| error.to_string())
    };
    let nothing = Err("there is no text in this file, only pictures".to_owned());
    assert_eq!(problem("empty.txt", b""), nothing);
    assert_eq!(problem("spaces.md", " \n\t\r\n  \n".as_bytes()), nothing);
    assert_eq!(problem("mark only.txt", b"\xef\xbb\xbf"), nothing);
    // A picture and a program that somebody has given the name of a text.
    let picture =
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x02\x00\x00\x00\x02\x00\x08\x06\x00\x00\x00\xf4x\xd4\xfa";
    assert_eq!(problem("Скриншот.txt", picture), Err("this is not a text file".to_owned()));
    assert_eq!(
        problem("setup.csv", b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff"),
        Err("this is not a text file".to_owned())
    );
    // A text with the name of something else, and something else with the name of a document.
    assert!(problem("notes.pdf", "Просто заметки".as_bytes()).is_err());
    assert!(problem("notes.docx", "Просто заметки".as_bytes()).is_err());
    assert!(problem("notes.xlsx", "Этап;Цена".as_bytes()).is_err());
    assert!(problem("half.pdf", &pdf("Half a file")[..200]).is_err());
    // An archive that is no document, and a document without its text.
    office_file(&dir.path().join("archive.docx"), &[("readme.txt", "not a document")]);
    assert!(read(&dir.path().join("archive.docx")).is_err());
    office_file(&dir.path().join("garbled.pptx"), &[("ppt/slides/slide1.xml", "<p:sld><a:t>Текст</a:wrong></p:sld>")]);
    assert!(read(&dir.path().join("garbled.pptx")).is_err());
    assert!(read(&dir.path().join("no such file.txt")).is_err());
    // A slide that ends in the middle still has its words.
    office_file(&dir.path().join("cut.pptx"), &[("ppt/slides/slide1.xml", "<p:sld><a:p><a:r><a:t>Обрыв на полусло")]);
    assert_eq!(read(&dir.path().join("cut.pptx")).unwrap(), "Обрыв на полусло");
}

#[test]
fn a_book_is_read_to_its_limit_and_cut_between_letters() {
    let dir = tempfile::tempdir().unwrap();
    let book = dir.path().join("Война и мир.txt");
    // Five million bytes: three for the sign, two for the letter, one for the end of the line.
    let line = "€я\n";
    std::fs::write(&book, line.repeat(5_000_000 / line.len())).unwrap();
    let text = read(&book).unwrap();
    assert!(text.len() <= 4_000_000 && text.len() > 3_999_990, "{} bytes", text.len());
    assert!(text.starts_with("€я\n€я\n") && text.lines().all(|line| matches!(line, "€я" | "€" | "")));
}

fn opened(library: &Library, folder: &Folder) -> Project {
    Project::open(library, folder, |_, _| {}).unwrap()
}

#[test]
fn a_document_that_cannot_be_read_does_not_cost_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        ("1 пустой.txt", ""),
        ("2 договор.md", "Срок 12 дней"),
        ("3 исчезнет.txt", "Был и нет"),
        ("4 смета.csv", "Этап;Цена"),
    ];
    let (library, folder) = project(dir.path(), &files);
    std::fs::write(dir.path().join("Документы/5 сломан.pdf"), "%PDF-1.4 nonsense").unwrap();
    let vanishing = dir.path().join("Документы/3 исчезнет.txt");
    // The file is there when the folder is looked through, and gone when its turn comes.
    let project = Project::open(&library, &folder, |done, _| {
        if done == 2 {
            std::fs::remove_file(&vanishing).unwrap();
        }
    })
    .unwrap();
    let read: Vec<(String, &str, bool)> = project
        .documents
        .iter()
        .map(|document| (document.name(), document.text.as_str(), document.problem.is_some()))
        .collect();
    assert_eq!(
        read,
        [
            ("1 пустой.txt".to_owned(), "", true),
            ("2 договор.md".to_owned(), "Срок 12 дней", false),
            ("3 исчезнет.txt".to_owned(), "", true),
            ("4 смета.csv".to_owned(), "Этап;Цена", false),
            ("5 сломан.pdf".to_owned(), "", true),
        ]
    );
    assert_eq!(project.documents[0].problem.as_deref(), Some("there is no text in this file, only pictures"));
    // The model hears about the two that could be read, and about nothing else.
    let background = project.background(100_000);
    assert!(background.contains("## 2 договор.md\nСрок 12 дней") && background.contains("## 4 смета.csv"));
    assert!(!background.contains("пустой") && !background.contains("сломан") && !background.contains("исчезнет"));
    assert!(project.passages("какой срок", 2000).concat().contains("Срок 12 дней"));

    // The next time the one that is gone is forgotten, and what could not be read is not tried again.
    let cache = library.project_path(&folder.id);
    let remembered = std::fs::read_to_string(&cache).unwrap().replace("only pictures", "remembered");
    std::fs::write(&cache, remembered).unwrap();
    let again = opened(&library, &folder);
    assert_eq!(again.documents.len(), 4);
    assert_eq!(again.documents[0].problem.as_deref(), Some("there is no text in this file, remembered"));
}

#[test]
fn a_damaged_memory_of_the_documents_is_made_anew() {
    let dir = tempfile::tempdir().unwrap();
    let (library, folder) = project(dir.path(), &[("a.txt", "Первый"), ("b.txt", "Второй")]);
    opened(&library, &folder);
    let cache = library.project_path(&folder.id);
    for damage in ["", "{ not json", "[{\"path\": 5}]", "null"] {
        std::fs::write(&cache, damage).unwrap();
        let project = opened(&library, &folder);
        let texts: Vec<&str> = project.documents.iter().map(|document| document.text.as_str()).collect();
        assert_eq!(texts, ["Первый", "Второй"], "after {damage:?}");
        assert!(std::fs::read_to_string(&cache).unwrap().contains("Второй"), "after {damage:?}");
    }
    // Documents on a disk that is not plugged in today: nothing to read, and nothing to stumble over.
    let away = Folder {
        documents: vec![dir.path().join("Другой диск"), dir.path().join("нет.txt")], ..folder.clone()
    };
    let project = opened(&library, &away);
    assert!(project.documents.is_empty());
    assert_eq!(project.background(10_000), "# Project: Пекарня\n\nПриложение для пекарни «Колос»\n");
    assert_eq!(project.passages("что угодно", 10_000), [] as [&str; 0]);
    assert_eq!(project.names(), "Пекарня.");
}

#[test]
fn every_document_is_found_once_however_the_user_has_chosen_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Проект");
    let deep = root.join("Договоры").join("2026").join("Январь");
    std::fs::create_dir_all(&deep).unwrap();
    for folder in ["node_modules", "target", "__pycache__", ".git"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("чужое.md"), "не наше").unwrap();
    }
    let files = [
        "Б.txt",
        "А.MD",
        "В.Pdf",
        "~$В.docx",
        ".скрытый.txt",
        "фото.png",
        "без расширения",
        "Договоры/2026/Январь/акт.docx",
    ];
    for file in files {
        std::fs::write(root.join(file), "x").unwrap();
    }
    let names = |sources: &[PathBuf]| -> Vec<String> {
        let found = collect(sources);
        found.iter().map(|path| path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect()
    };
    // What Echo can read, whatever the case of its ending, in the order of the names.
    assert_eq!(names(std::slice::from_ref(&root)), ["А.MD", "Б.txt", "В.Pdf", "Договоры/2026/Январь/акт.docx"]);
    // The same folder twice, a file of it once more, and a folder inside it: still every document once.
    let twice =
        [root.join("А.MD"), root.clone(), root.clone(), root.join("Договоры"), root.join("Б.txt"), root.join("нет")];
    let found = names(&twice);
    assert_eq!(found.len(), 4, "{found:?}");
    assert_eq!(found[0], "А.MD", "in the order of the user's choice");
    // A file that Echo cannot read is not taken either when it is chosen by name.
    assert_eq!(collect(&[root.join("фото.png"), root.join("без расширения")]), [] as [PathBuf; 0]);

    // Somebody chooses a folder with more documents than a project can use.
    let many = dir.path().join("Архив");
    std::fs::create_dir(&many).unwrap();
    for number in 0..520 {
        std::fs::write(many.join(format!("{number:03}.txt")), "x").unwrap();
    }
    let found = collect(std::slice::from_ref(&many));
    assert_eq!(found.len(), 500);
    assert!(found.first().unwrap().ends_with("000.txt") && found.last().unwrap().ends_with("499.txt"), "by name");
}

/// A second way to a folder or a file. Every system has its own word for it, and Windows allows it only to some users.
fn link(to: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    let made = match to.is_dir() {
        true => std::os::windows::fs::symlink_dir(to, link),
        false => std::os::windows::fs::symlink_file(to, link),
    };
    #[cfg(not(windows))]
    let made = std::os::unix::fs::symlink(to, link);
    made.is_ok()
}

#[test]
fn a_folder_that_leads_back_into_itself_is_read_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Проект");
    std::fs::create_dir_all(root.join("Договоры")).unwrap();
    std::fs::write(root.join("Договоры").join("акт.txt"), "Акт").unwrap();
    std::fs::write(root.join("план.md"), "План").unwrap();
    // Two ways back to the top, as the folders of apps on a Mac have them, and a second name for one file.
    let links = [
        link(&root, &root.join("Договоры").join("наверх")),
        link(&root, &root.join("снова")),
        link(&root.join("план.md"), &root.join("ярлык.md")),
    ];
    if links.contains(&false) {
        return println!("this user may not make links, so there is nothing to get lost in");
    }
    let found = collect(std::slice::from_ref(&root));
    let mut names: Vec<String> =
        found.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names.len(), 2, "{found:?}");
    assert_eq!(names[0], "акт.txt");
    assert!(names[1] == "план.md" || names[1] == "ярлык.md");
}

#[test]
fn the_background_keeps_to_its_room_whatever_is_in_the_project() {
    let dir = tempfile::tempdir().unwrap();
    // Russian letters take two bytes, and a cut must never go through one. Names of files are long as well.
    let text = "Общие положения о порядке взаимодействия сторон. ".repeat(40);
    let files: Vec<(String, &str)> = (0..60)
        .map(|number| (format!("Приложение № {number:02} к договору об оказании услуг.txt"), text.as_str()))
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (name.as_str(), *text)).collect();
    let (library, folder) = project(dir.path(), &files);
    let project = opened(&library, &folder);
    let everything = project.background(usize::MAX).len();
    for room in [0, 1, 50, 199, 200, 1000, 8000, 15_000, 133_333, everything - 1, everything, everything + 1, 1_000_000]
    {
        let background = project.background(room);
        let fits = project.fits(room);
        assert_eq!(fits, room >= everything, "{room}");
        assert_eq!(fits, background.len() == everything, "{room}: all of it or the beginnings");
        // The name of the project and what the user wrote about it are always said.
        assert!(background.starts_with("# Project: Пекарня\n\nПриложение для пекарни «Колос»\n"), "{room}");
        assert!(background.len() <= room.max(120), "{room}: {} bytes", background.len());
        let passages = project.passages("порядок взаимодействия сторон", room);
        assert!(passages.concat().len() <= room, "{room}");
    }
    // A model with a short memory hears the beginning of as many documents as fit.
    let short = project.background(8000);
    assert!(short.contains("Only the beginning of each") && short.matches("\n## ").count() > 20, "{short}");
    assert!(short.contains("## Приложение № 00 к договору об оказании услуг.txt\nОбщие положения"));
}

#[test]
fn a_text_is_cut_into_passages_without_losing_or_breaking_a_letter() {
    let texts = [
        // Paragraphs, one endless line, no spaces at all, signs of four bytes, and nothing but empty lines.
        "Первый абзац договора.\n\n".repeat(300),
        "слово ".repeat(3000),
        "я".repeat(5000),
        "🙂".repeat(1500) + "\n\n" + &"€".repeat(1500),
        "\n\n \n".repeat(1000) + "Конец",
        "Коротко".to_owned(),
        String::new(),
    ];
    for text in texts {
        let places = search::passages(&text);
        let mut end = 0;
        for place in &places {
            assert!(place.start >= end && place.end > place.start, "one after another: {places:?}");
            assert!(text.is_char_boundary(place.start) && text.is_char_boundary(place.end));
            assert!(place.len() <= 1600, "{} bytes", place.len());
            assert!(text[end..place.start].trim().is_empty(), "only emptiness is left out");
            end = place.end;
        }
        assert!(text[end..].trim().is_empty());
        // And the same text as a document of a project: found, and given back in one piece.
        let documents =
            [Document { path: "Текст.txt".into(), size: 0, modified: 0, text: text.clone(), problem: None }];
        let index = search::Index::new(&documents);
        for passage in index.find("абзац слово конец коротко", 8) {
            assert!(!text[passage.place.clone()].trim().is_empty());
        }
    }
}

#[test]
fn words_are_found_in_any_form_and_in_both_languages() {
    let dir = tempfile::tempdir().unwrap();
    let filler = "Общие положения о порядке взаимодействия и хранении переписки.\n\n".repeat(40);
    let files = [
        ("Сроки.md", format!("{filler}Все этапы сдаём в оговорённые сроки, ёлка стоит до января.\n\n{filler}")),
        ("Deploy.txt", format!("{filler}The servers are deployed on Fridays, never before a release.\n\n{filler}")),
        ("Смета за ноябрь.txt", filler.clone()),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (*name, text.as_str())).collect();
    let (library, folder) = project(dir.path(), &files);
    let project = opened(&library, &folder);
    let first = |question: &str| project.passages(question, 2500).first().cloned().unwrap_or_default();
    assert!(first("В какой срок сдаётся этап?").contains("оговорённые сроки"));
    assert!(first("когда уберут елку").contains("ёлка стоит"), "ё and е are one letter");
    assert!(first("Когда деплоят сервер? deploying servers").contains("deployed on Fridays"));
    // The name of a file says what it is about, also when its text does not.
    assert!(first("смету за ноябрь покажи").starts_with("[Смета за ноябрь.txt]"));
    // Words that every text has say nothing, and neither does a question without words.
    assert_eq!(first("что это и как так"), "");
    assert_eq!(first("?! ... 12"), "");
    assert_eq!(first(""), "");
    assert_eq!(project.passages("сроки", 10), [] as [&str; 0], "no room, no passage");
}
