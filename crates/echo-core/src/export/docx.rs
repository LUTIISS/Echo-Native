//! A Word document, put together by hand: a zip archive with a few small XML files in it.
//!
//! Nothing but what Word, Pages, LibreOffice and Google Docs all understand: paragraphs with styles, a tab after the
//! time, and an indent that keeps a long line next to its time. A point of a list is such a paragraph as well, with
//! its sign written out in front of it. No tab follows that sign: the previews of macOS and iOS make every tab half
//! an inch wide, which suits a time and would tear a point from its sign.

use std::io::{Cursor, Write as _};

use anyhow::Result;
use zip::write::SimpleFileOptions;

use super::prose::{Block, Kind};
use super::{Words, heading, lines, meta, one_line, written};
use crate::model::Entry;

/// The name of the recording as a heading, what is known about it, the summary if there is one, and every line with
/// its time and speaker. The summary comes first: whoever opens the document reads what was decided, and looks up
/// in the lines below how it was said.
pub fn docx(entry: &Entry, words: &Words) -> Result<Vec<u8>> {
    let mut body = paragraph("Heading1", &run("", &heading(entry)));
    let meta = meta(entry, words);
    if !meta.is_empty() {
        body += &paragraph("Subtitle", &run("", &meta));
    }
    let lines: Vec<_> = lines(entry, words).collect();
    let summary = written(entry);
    if !summary.is_empty() {
        body += &part(words.summary);
        body += &summary.iter().map(paragraph_of).collect::<String>();
        if !lines.is_empty() {
            body += &part(words.text);
        }
    }
    for line in lines {
        let time = format!(r#"<w:r><w:rPr><w:rStyle w:val="{TIME}"/></w:rPr><w:t>{}</w:t><w:tab/></w:r>"#, line.time);
        // The space after the name is bold as well, so the text begins right where the bold ends.
        let name = line.name.map(|name| run(BOLD, &format!("{name}: ")));
        body += &paragraph(LINE, &[time, name.unwrap_or_default(), run("", &line.text)].concat());
    }
    let document = DOCUMENT.replace("{body}", &body);

    let parts = [
        ("[Content_Types].xml", CONTENT_TYPES),
        ("_rels/.rels", PACKAGE_LINKS),
        ("word/document.xml", document.as_str()),
        ("word/_rels/document.xml.rels", DOCUMENT_LINKS),
        ("word/styles.xml", STYLES),
        ("word/settings.xml", SETTINGS),
    ];
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    // Without a clock in it, the same recording always gives the same file.
    let options = SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, xml) in parts {
        archive.start_file(name, options)?;
        archive.write_all(xml.as_bytes())?;
    }
    Ok(archive.finish()?.into_inner())
}

fn paragraph(style: &str, runs: &str) -> String {
    format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{runs}</w:p>"#)
}

/// The heading of a part of the document. Nothing for no word: an empty heading would still stand in the outline.
fn part(title: &str) -> String {
    let title = run("", &one_line(title));
    if title.is_empty() { title } else { paragraph("Heading2", &title) }
}

/// One paragraph of what a model wrote.
fn paragraph_of(block: &Block) -> String {
    let look = |bold: bool, italic: bool| match (bold, italic) {
        (true, true) => "<w:rPr><w:b/><w:bCs/><w:i/><w:iCs/></w:rPr>",
        (true, false) => BOLD,
        (false, true) => "<w:rPr><w:i/><w:iCs/></w:rPr>",
        (false, false) => "",
    };
    let runs: String = block.spans.iter().map(|span| run(look(span.bold, span.italic), &span.text)).collect();
    let Some(sign) = block.kind.sign() else {
        return paragraph(if block.kind == Kind::Heading { "Heading3" } else { "BodyText" }, &runs);
    };
    // The further rows of a point begin where its text begins: as far in as its sign and the space after it are
    // wide. The text is 10.5 points high, and distances are counted in twentieths of a point.
    let hanging = ((width(sign) + width(" ")) * 21 + 50) / 100;
    let left = hanging + STEP * block.depth;
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="{POINT}"/><w:ind w:left="{left}" w:hanging="{hanging}"/></w:pPr>{}{runs}</w:p>"#,
        run("", &format!("{sign} "))
    )
}

/// How wide a sign of a list is in Arial, in thousandths of the size of the text.
fn width(sign: &str) -> usize {
    let of = |letter: char| match letter {
        '•' => 350,
        ' ' | '.' => 278,
        ')' => 333,
        // Arial has no check mark. The font that lends one makes it about as wide as the box.
        '□' | '✓' => 604,
        _ => 556,
    };
    sign.chars().map(of).sum()
}

/// A piece of text in one look. Nothing for no text: an empty piece is one more thing a reader may stumble over.
fn run(look: &str, text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!(r#"<w:r>{look}<w:t xml:space="preserve">{}</w:t></w:r>"#, xml(text))
}

/// Text as XML holds it. A sign that XML has no place for is left out: Word refuses the whole file because of one.
fn xml(text: &str) -> String {
    let mut xml = String::with_capacity(text.len());
    for sign in text.chars() {
        match sign {
            '&' => xml += "&amp;",
            '<' => xml += "&lt;",
            '>' => xml += "&gt;",
            '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'.. => xml.push(sign),
            _ => {}
        }
    }
    xml
}

/// Which file of the archive is what.
const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml"
    ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml"
    ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/settings.xml"
    ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>
</Types>
"#;

/// Where the document is in the archive.
const PACKAGE_LINKS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="word/document.xml"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"/>
</Relationships>
"#;

/// What belongs to the document.
const DOCUMENT_LINKS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="styles.xml"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles"/>
  <Relationship Id="rId2" Target="settings.xml"
    Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings"/>
</Relationships>
"#;

/// A4 with two centimetres around. Distances are in twentieths of a point.
const DOCUMENT: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr>
  <w:pgSz w:w="11906" w:h="16838"/>
  <w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134" w:header="709" w:footer="709" w:gutter="0"/>
</w:sectPr></w:body></w:document>
"#;

/// The styles of a line of the conversation, of its time, and of a point of a list. Like the headings and the line
/// under the first of them they carry the names of styles that Word has anyway. So every program lists them in its
/// own language, and nobody finds an English word in a Russian document.
const LINE: &str = "List";
const TIME: &str = "SubtleEmphasis";
const POINT: &str = "ListParagraph";
/// How far a point of a list stands in for every step of its depth: 12 points, as in the PDF.
const STEP: usize = 240;

const BOLD: &str = "<w:rPr><w:b/><w:bCs/></w:rPr>";

/// Arial, because every system and Google Docs have it, with Russian letters and with figures of one width: a font
/// that is missing makes Pages ask and Word choose one of its own. In a line of the conversation the time stands in
/// front, and a long text goes on where its first line began. Sizes are in half points.
///
/// Two things are there for the previews of macOS and iOS, where a document is often seen first. They take the font
/// and the size only from the style of plain text, so it repeats what the document says for everything. And a tab
/// is half an inch to them wherever it should end, so the text begins that far behind a time.
const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault><w:rPr>
      <w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="21"/><w:szCs w:val="21"/>
    </w:rPr></w:rPrDefault>
    <w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="300" w:lineRule="auto"/></w:pPr></w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/><w:qFormat/>
    <w:rPr>
      <w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="21"/><w:szCs w:val="21"/>
    </w:rPr>
  </w:style>
  <w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont">
    <w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/><w:qFormat/>
    <w:pPr>
      <w:keepNext/><w:spacing w:after="80" w:line="264" w:lineRule="auto"/><w:outlineLvl w:val="0"/>
    </w:pPr>
    <w:rPr><w:b/><w:bCs/><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/>
    <w:pPr>
      <w:keepNext/><w:spacing w:before="240" w:after="100" w:line="264" w:lineRule="auto"/><w:outlineLvl w:val="1"/>
    </w:pPr>
    <w:rPr><w:b/><w:bCs/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:uiPriority w:val="9"/><w:unhideWhenUsed/><w:qFormat/>
    <w:pPr><w:keepNext/><w:spacing w:before="200" w:after="60"/><w:outlineLvl w:val="2"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:sz w:val="23"/><w:szCs w:val="23"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Subtitle">
    <w:name w:val="Subtitle"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:uiPriority w:val="11"/><w:qFormat/>
    <w:pPr><w:spacing w:after="360"/></w:pPr>
    <w:rPr><w:color w:val="6B6B6B"/><w:sz w:val="19"/><w:szCs w:val="19"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="List">
    <w:name w:val="List"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/>
    <w:pPr>
      <w:tabs><w:tab w:val="left" w:pos="1200"/></w:tabs>
      <w:spacing w:after="120"/><w:ind w:left="1200" w:hanging="1200"/>
    </w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="BodyText">
    <w:name w:val="Body Text"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/>
    <w:pPr><w:spacing w:after="120"/></w:pPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="ListParagraph">
    <w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="34"/><w:qFormat/>
    <w:pPr><w:spacing w:after="60"/></w:pPr>
  </w:style>
  <w:style w:type="character" w:styleId="SubtleEmphasis">
    <w:name w:val="Subtle Emphasis"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="19"/><w:qFormat/>
    <w:rPr><w:color w:val="6B6B6B"/><w:sz w:val="19"/><w:szCs w:val="19"/></w:rPr>
  </w:style>
</w:styles>
"#;

/// Says that this is a document of today. Without it Word opens the file in the mode for those of 2007.
const SETTINGS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:compat>
    <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>
  </w:compat>
</w:settings>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_goes_into_xml_without_breaking_it() {
        assert_eq!(xml("Прототип & <тесты> \"под ключ\" — 'да'"), "Прототип &amp; &lt;тесты&gt; \"под ключ\" — 'да'");
        // Signs that XML forbids altogether: a file with one of them does not open.
        assert_eq!(xml("a\u{0}b\u{1}c\u{b}d\u{1f}e\u{fffe}f\u{ffff}g"), "abcdefg");
        assert_eq!(xml("таб\tи 🎧 \u{e000}\u{fffd}\u{10ffff}"), "таб\tи 🎧 \u{e000}\u{fffd}\u{10ffff}");
    }
}
