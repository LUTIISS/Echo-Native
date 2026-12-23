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
        _ => plain(&std::fs::read(path)?),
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

/// UTF-8, or the encoding that Russian Windows used before it.
fn plain(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let windows_1251 = |byte: &u8| match *byte {
        byte @ 0..=0x7f => char::from(byte),
        byte @ 0xc0..=0xff => char::from_u32(0x410 + u32::from(byte - 0xc0)).unwrap_or(' '),
        0xa8 => 'Ё',
        0xb8 => 'ё',
        0xab => '«',
        0xbb => '»',
        0x96 | 0x97 => '–',
        0xb9 => '№',
        _ => ' ',
    };
    std::str::from_utf8(bytes).map_or_else(|_| bytes.iter().map(windows_1251).collect(), str::to_owned)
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
