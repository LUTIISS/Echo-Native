//! Echo reads documents in another copy of itself, so that a broken one cannot end a recording.

use echo_core::documents::{self, Project};
use echo_core::{Folder, Library};

/// A page that draws a form, which draws itself, which draws itself...
fn endless_pdf() -> Vec<u8> {
    let form = "/Resources << /XObject << /F 4 0 R >> >>";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] {form} /Contents 5 0 R >>"),
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] {form} /Length 6 >>\nstream\n/F Do\n\nendstream"),
        "<< /Length 6 >>\nstream\n/F Do\n\nendstream".to_owned(),
    ];
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut places = String::from("0000000000 65535 f \n");
    for (index, object) in objects.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let start = pdf.len();
    pdf += &format!("xref\n0 6\n{places}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n");
    pdf.into_bytes()
}

#[test]
fn a_document_that_kills_its_reader_does_no_harm() {
    documents::READER.set(env!("CARGO_BIN_EXE_echo").into()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path().join("library")).unwrap();
    let files = dir.path().join("Документы");
    std::fs::create_dir(&files).unwrap();
    std::fs::write(files.join("1 Бриф.txt"), "Срок 12 дней\nЦена 180 000").unwrap();
    std::fs::write(files.join("2 Кольцо.pdf"), endless_pdf()).unwrap();
    std::fs::write(files.join("3 Скан.pdf"), "not a pdf").unwrap();
    std::fs::write(files.join("4 Итог.md"), "Готово").unwrap();
    let folder: Folder = library.create_folder("Пекарня", None).unwrap();
    let project = Project::open(&library, &Folder { documents: vec![files], ..folder }, |_, _| {}).unwrap();
    let texts: Vec<&str> = project.documents.iter().map(|document| document.text.as_str()).collect();
    assert_eq!(texts, ["Срок 12 дней\nЦена 180 000", "", "", "Готово"]);
    let problems: Vec<_> = project.documents.iter().map(|document| document.problem.as_deref()).collect();
    println!("{problems:?}");
    assert!(problems[1].is_some() && problems[2].is_some());
}
