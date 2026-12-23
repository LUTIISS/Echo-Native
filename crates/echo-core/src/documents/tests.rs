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
