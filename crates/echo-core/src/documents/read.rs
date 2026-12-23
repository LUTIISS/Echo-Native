//! Gets the text out of a file.

use std::io::Read as _;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use calamine::{Data, Reader as _};
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;

pub const EXTENSIONS: [&str; 10] = ["pdf", "docx", "pptx", "xlsx", "xls", "ods", "txt", "md", "csv", "srt"];

/// A book has about two million letters. Beyond that it is data, not a document.
const LONGEST: usize = 4_000_000;

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

pub(super) fn is_readable(path: &Path) -> bool {
    EXTENSIONS.contains(&extension(path).as_str())
}

/// Runs on a thread of its own, because a broken document may crash it or keep it busy forever.
pub fn read(path: &Path) -> Result<String> {
    const PATIENCE: Duration = Duration::from_secs(60);
    const STACK: usize = 64 << 20;
    let (sender, result) = mpsc::channel();
    let path = path.to_owned();
    std::thread::Builder::new().name("document".into()).stack_size(STACK).spawn(move || {
        let _ = sender.send(text_of(&path));
    })?;
    match result.recv_timeout(PATIENCE) {
        Ok(text) => text,
        Err(mpsc::RecvTimeoutError::Timeout) => bail!("this document takes too long to read"),
        Err(mpsc::RecvTimeoutError::Disconnected) => bail!("this document is damaged"),
    }
}

fn text_of(path: &Path) -> Result<String> {
    let text = match extension(path).as_str() {
        "pdf" => pdf_extract::extract_text_from_mem(&std::fs::read(path)?).map_err(|error| anyhow!("{error}"))?,
        "docx" => office(path, |name| name == "word/document.xml")?,
        "pptx" => office(path, |name| name.starts_with("ppt/slides/slide"))?,
        "xlsx" | "xls" | "ods" => table(path)?,
        _ => {
            // Four bytes for a letter at the most. A log of some gigabytes must not be taken into memory to be cut.
            let mut bytes = Vec::new();
            std::fs::File::open(path)?.take(LONGEST as u64 * 4).read_to_end(&mut bytes)?;
            plain(&bytes)?
        }
    };
    let mut text = tidy(&text);
    if text.is_empty() {
        bail!("there is no text in this file, only pictures");
    }
    text.truncate(text.floor_char_boundary(LONGEST));
    Ok(text)
}

/// Files of Word and PowerPoint are archives of XML. `wanted` picks the parts that hold the text.
fn office(path: &Path, wanted: impl Fn(&str) -> bool) -> Result<String> {
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path)?))?;
    let mut parts: Vec<String> =
        archive.file_names().flatten().filter(|name| wanted(name)).map(|name| name.into_owned()).collect();
    // slide2 comes before slide10.
    parts.sort_by_key(|name| (name.len(), name.clone()));
    let mut text = String::new();
    for part in parts {
        let mut xml = String::new();
        archive.by_name(&part)?.take(LONGEST as u64 * 20).read_to_string(&mut xml)?;
        text += &xml_text(&xml)?;
        text += "\n\n";
    }
    Ok(text)
}

fn xml_text(xml: &str) -> Result<String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut text = String::new();
    let mut is_text = false;
    let mut cells = 0;
    loop {
        match reader.read_event()? {
            Event::Start(tag) => match tag.local_name().as_ref() {
                "t" => is_text = true,
                "tc" => cells += 1,
                _ => {}
            },
            Event::Empty(tag) => match tag.local_name().as_ref() {
                "tab" => text.push('\t'),
                "br" | "cr" => text.push('\n'),
                _ => {}
            },
            Event::Text(piece) if is_text => text += &piece,
            Event::GeneralRef(reference) if is_text => match reference.resolve_char_ref()? {
                Some(letter) => text.push(letter),
                None => text += resolve_predefined_entity(&reference).unwrap_or_default(),
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                "t" => is_text = false,
                // A row of a table stays on one line.
                "p" => text.push(if cells > 0 { ' ' } else { '\n' }),
                "tc" => {
                    cells -= 1;
                    text += "| ";
                }
                "tr" => text.push('\n'),
                _ => {}
            },
            Event::Eof => return Ok(text),
            _ => {}
        }
    }
}

fn table(path: &Path) -> Result<String> {
    let mut book = calamine::open_workbook_auto(path)?;
    let mut text = String::new();
    for name in book.sheet_names() {
        let sheet = book.worksheet_range(&name).with_context(|| format!("cannot read the sheet {name}"))?;
        text += &format!("{name}\n");
        for row in sheet.rows() {
            let cells: Vec<String> = row.iter().map(cell).collect();
            if cells.iter().any(|cell| !cell.is_empty()) {
                text += cells.join(" | ").trim_end_matches([' ', '|']);
                text.push('\n');
            }
            if text.len() > LONGEST {
                return Ok(text);
            }
        }
        text.push('\n');
    }
    Ok(text)
}

fn cell(cell: &Data) -> String {
    match cell {
        Data::Empty | Data::Error(_) => String::new(),
        Data::DateTime(time) => match time.to_ymd_hms_milli() {
            (year, month, day, 0, 0, ..) => format!("{day:02}.{month:02}.{year}"),
            (year, month, day, hour, minute, ..) => format!("{day:02}.{month:02}.{year} {hour:02}:{minute:02}"),
        },
        other => other.to_string(),
    }
}

/// What the bytes from 0x80 to 0xBF mean in Windows-1251. Above them come the letters from А to я, in the order of
/// Unicode.
#[rustfmt::skip]
const WINDOWS_1251: [char; 64] = [
    'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ',
    'ђ', '‘', '’', '“', '”', '•', '–', '—', ' ', '™', 'љ', '›', 'њ', 'ќ', 'ћ', 'џ',
    '\u{a0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{ad}', '®', 'Ї',
    '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
];

/// UTF-8, UTF-16 with its mark in front, or the encoding that Russian Windows used before both.
fn plain(bytes: &[u8]) -> Result<String> {
    // What the PowerShell of Windows and the "Unicode text" of Excel write.
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return Ok(utf16(rest, u16::from_le_bytes));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return Ok(utf16(rest, u16::from_be_bytes));
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    // No text has a zero in it. A picture or a program that was given the name of a text file does.
    if bytes.contains(&0) {
        bail!("this is not a text file");
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Ok(text.to_owned());
    }
    let text = String::from_utf8_lossy(bytes);
    // In the old encoding nearly every letter is a mistake in UTF-8, and hardly any is right by accident. A file with
    // more right letters than wrong ones is UTF-8 that was cut in the middle of a letter or glued together.
    let mistakes = text.chars().filter(|letter| *letter == char::REPLACEMENT_CHARACTER).count();
    let right = text.chars().filter(|letter| !letter.is_ascii()).count() - mistakes;
    if right >= mistakes {
        return Ok(text.into_owned());
    }
    let windows_1251 = |byte: &u8| match *byte {
        byte @ 0..=0x7f => char::from(byte),
        byte @ 0x80..=0xbf => WINDOWS_1251[usize::from(byte - 0x80)],
        byte @ 0xc0..=0xff => char::from_u32(0x410 + u32::from(byte - 0xc0)).unwrap_or(' '),
    };
    Ok(bytes.iter().map(windows_1251).collect())
}

/// Removes trailing spaces and more than one empty line in a row. PDFs are full of both.
fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    let mut empty = 0;
    for line in text.lines().map(str::trim_end) {
        empty = if line.trim().is_empty() { empty + 1 } else { 0 };
        if empty < 2 {
            tidy += line;
            tidy.push('\n');
        }
    }
    tidy.trim().to_owned()
}
