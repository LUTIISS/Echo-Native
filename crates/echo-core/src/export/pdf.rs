//! A transcript on A4 pages, with its letters inside the file.
//!
//! Only the letters that are used go in, so an hour of talk stays far below a megabyte. Every sign of the text gets a
//! number of its own in the file, and the file says which letter each number stands for. So what somebody selects,
//! copies or searches is what was said, also where two letters share one drawing or the font has none at all.

use std::collections::HashMap;
use std::io::Write as _;

use anyhow::{Context as _, Result};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo, UnicodeCmap};
use pdf_writer::{Content, Filter, Finish as _, Name, Pdf, Rect, Ref, Str, TextStr};
use sha2::{Digest as _, Sha256};
use ttf_parser::gsub::{SingleSubstitution, SubstitutionSubtable};
use ttf_parser::{Face, GlyphId, Tag};
use unicode_normalization::char::is_combining_mark;

use super::prose::{Block, Kind};
use super::{Words, heading, lines, meta, one_line, written};
use crate::model::Entry;
use crate::text::composed;

/// A4, in the points that a PDF counts in: 72 to an inch.
const WIDTH: f32 = 595.28;
const HEIGHT: f32 = 841.89;
/// The empty edge on every side, a little over two centimetres.
const MARGIN: f32 = 62.0;
/// Between a time, with the space that follows it, and its text. Preview and Safari keep the two on one line only
/// while they stand about as close as words do. Further apart they take the times for a column of their own, and a
/// copy of a page is all of its times first and all of its text after them.
const AFTER_TIME: f32 = 1.5;
/// How far above the lower edge the number of a page stands.
const NUMBER: f32 = 34.0;
/// From one row of text to the next.
const LEADING: f32 = 15.5;
/// How far a point of a list stands in for every step of its depth.
const STEP: f32 = 12.0;
/// Between a heading inside the summary and what stands above and below it. It belongs to what follows.
const ABOVE_HEADING: f32 = 14.0;
const BELOW_HEADING: f32 = 5.0;
/// The room that a heading wants under it on its page: the distance to its text and three rows of that. With
/// room for two, a paragraph of three would go to the next page as a whole, so that no row of it stands alone.
const COMPANY: f32 = 10.0 + 3.0 * LEADING;

/// Static cuts of Inter: a PDF cannot hold the variable font that the interface uses.
const FONTS: [(&str, &[u8]); 2] = [
    ("Inter-Regular", include_bytes!("../../../../assets/fonts/Inter-Regular.ttf")),
    ("Inter-SemiBold", include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf")),
];

#[derive(Clone, Copy, PartialEq)]
enum Weight {
    Regular,
    Semibold,
}

/// How a piece of text looks.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    weight: Weight,
    size: f32,
    /// From black, 0, to white, 1.
    gray: f32,
    /// Figures of one width, so that the times stand under each other.
    tabular: bool,
}

const HEADING: Look = Look { weight: Weight::Semibold, size: 20.0, gray: 0.0, tabular: false };
/// Gray that still reads well on paper and on a screen.
const META: Look = Look { weight: Weight::Regular, size: 9.5, gray: 0.42, tabular: false };
const TIME: Look = Look { weight: Weight::Regular, size: 9.0, gray: 0.42, tabular: true };
const NAME: Look = Look { weight: Weight::Semibold, size: 10.5, gray: 0.0, tabular: false };
const TEXT: Look = Look { weight: Weight::Regular, size: 10.5, gray: 0.0, tabular: false };
/// The heading of a part of the document: the summary, and the conversation after it.
const PART: Look = Look { weight: Weight::Semibold, size: 13.0, gray: 0.0, tabular: false };
/// A heading inside the summary.
const SUBHEADING: Look = Look { weight: Weight::Semibold, size: 11.0, gray: 0.0, tabular: false };
/// The sign in front of a point of a list. Its figures have one width, so "1." and "2." end at one edge.
const SIGN: Look = Look { tabular: true, ..TEXT };

/// The name of the recording as a heading, what is known about it, the summary if there is one, every line with its
/// time and speaker, and the number of the page where there is more than one. The summary comes first, as in the
/// document for Word.
pub fn pdf(entry: &Entry, words: &Words) -> Result<Vec<u8>> {
    // A letter that came in two pieces, like "й" from the name of a file on a Mac, is one drawing in the font.
    let title = composed(&heading(entry));
    let mut sheets = Sheets::new()?;
    sheets.fill(&title, entry, words);
    sheets.file(&title)
}

/// A piece of text in one look. `x` and `y` say where its first letter stands on the line, counted from the lower
/// left corner of the page, as a PDF does.
struct Piece {
    look: Look,
    x: f32,
    y: f32,
    /// The numbers that its signs have in the font of the file.
    signs: Vec<u16>,
}

/// One font of the file: the signs in use, each with a number.
struct Font {
    name: &'static str,
    file: &'static [u8],
    face: Face<'static>,
    /// In the order of their numbers. The first one is the empty box that stands for a missing drawing.
    signs: Vec<Sign>,
    numbers: HashMap<(char, bool), u16>,
}

struct Sign {
    /// What somebody gets who copies it.
    letter: Option<char>,
    glyph: GlyphId,
    /// In thousandths of the size of the text.
    width: f32,
}

impl Font {
    fn new(name: &'static str, file: &'static [u8]) -> Result<Self> {
        let face = Face::parse(file, 0).with_context(|| format!("cannot read the font {name}"))?;
        let mut font = Self { name, file, face, signs: Vec::new(), numbers: HashMap::new() };
        font.signs.push(Sign { letter: None, glyph: GlyphId(0), width: font.width(GlyphId(0)) });
        Ok(font)
    }

    fn width(&self, glyph: GlyphId) -> f32 {
        f32::from(self.face.glyph_hor_advance(glyph).unwrap_or(0)) * 1000.0 / f32::from(self.face.units_per_em())
    }

    /// The number of a letter. Every letter has its own, also those without a drawing: they all look like the empty
    /// box, and each is still copied as itself.
    fn sign(&mut self, letter: char, tabular: bool) -> u16 {
        if let Some(number) = self.numbers.get(&(letter, tabular)) {
            return *number;
        }
        let glyph = self.glyph(letter, tabular);
        // The file counts signs in two bytes. Whatever comes after that many different ones is a box.
        let Ok(number) = u16::try_from(self.signs.len()) else { return 0 };
        self.signs.push(Sign { letter: Some(letter), glyph, width: self.width(glyph) });
        self.numbers.insert((letter, tabular), number);
        number
    }

    /// The drawing of a letter, or the empty box where the font has none.
    fn glyph(&self, letter: char, tabular: bool) -> GlyphId {
        // A kind of space that the font does not know is still a space, not a box.
        let space = || if letter.is_whitespace() { self.face.glyph_index(' ') } else { None };
        let glyph = self.face.glyph_index(letter).or_else(space).unwrap_or(GlyphId(0));
        if tabular { self.tabular(glyph) } else { glyph }
    }

    /// The figure of the same width as all the others, where the font has one for this glyph.
    fn tabular(&self, glyph: GlyphId) -> GlyphId {
        let Some(table) = self.face.tables().gsub else { return glyph };
        let features = table.features.into_iter().filter(|feature| feature.tag == Tag::from_bytes(b"tnum"));
        for lookup in features.flat_map(|feature| feature.lookup_indices).filter_map(|index| table.lookups.get(index)) {
            for subtable in lookup.subtables.into_iter::<SubstitutionSubtable>() {
                let other = match subtable {
                    SubstitutionSubtable::Single(SingleSubstitution::Format1 { coverage, delta }) => {
                        coverage.get(glyph).map(|_| GlyphId(glyph.0.wrapping_add_signed(delta)))
                    }
                    SubstitutionSubtable::Single(SingleSubstitution::Format2 { coverage, substitutes }) => {
                        coverage.get(glyph).and_then(|index| substitutes.get(index))
                    }
                    _ => None,
                };
                if let Some(other) = other {
                    return other;
                }
            }
        }
        glyph
    }
}

/// The pages while they fill up.
struct Sheets {
    fonts: [Font; 2],
    /// How high a capital letter is, as a part of the size of the text.
    capital: f32,
    pages: Vec<Vec<Piece>>,
    /// How much of the last page is taken, from its upper margin down.
    taken: f32,
}

impl Sheets {
    fn new() -> Result<Self> {
        let [regular, semibold] = FONTS;
        let fonts = [Font::new(regular.0, regular.1)?, Font::new(semibold.0, semibold.1)?];
        let face = &fonts[0].face;
        let capital = f32::from(face.capital_height().unwrap_or(face.ascender())) / f32::from(face.units_per_em());
        Ok(Self { fonts, capital, pages: vec![Vec::new()], taken: 0.0 })
    }

    /// Sets the whole document, from the heading to the numbers of the pages.
    fn fill(&mut self, title: &str, entry: &Entry, words: &Words) {
        if !title.is_empty() {
            let rows = self.rows(&[(HEADING, title)], 0.0);
            self.set(rows, HEADING, 26.0, 0.0);
        }
        let meta = composed(&meta(entry, words));
        if !meta.is_empty() {
            let rows = self.rows(&[(META, &meta)], 0.0);
            self.set(rows, META, 14.0, 4.0);
        }
        let lines: Vec<_> = lines(entry, words).collect();
        // How far the next thing stands below what is there. At first that is the head of the document.
        let mut gap = 22.0;
        let summary = written(entry);
        if !summary.is_empty() {
            // What a heading takes along to the next page: the headings right after it, and some text.
            let company = |from: usize| {
                let headings = summary[from..].iter().take_while(|block| block.kind == Kind::Heading).count();
                (ABOVE_HEADING + LEADING) * headings as f32 + COMPANY
            };
            gap = self.part(words.summary, gap, company(0));
            for (place, block) in summary.iter().enumerate() {
                // The first one stands under the heading of its part.
                let above = place.checked_sub(1).map(|above| &summary[above]);
                self.written(block, above.map_or(gap, |above| distance(above, block)), company(place + 1));
            }
            if !lines.is_empty() {
                gap = self.part(words.text, 26.0, COMPANY);
            }
        }
        // With a space of its own, so that a copy reads "12:34 Text" whatever a program makes of the distance.
        let times: Vec<_> = lines.iter().map(|line| self.signs(TIME, &format!("{} ", line.time))).collect();
        // The times end at one edge, in a column as wide as the longest of them: after a hundred minutes they grow.
        let column = times.iter().map(|(_, width)| *width).fold(0.0, f32::max) + AFTER_TIME;
        for (line, (signs, width)) in lines.into_iter().zip(times) {
            // The space after the name is bold as well, so the text begins right where the bold ends.
            let name = line.name.map(|name| composed(&format!("{name}: ")));
            let text = composed(&line.text);
            let parts = [name.as_deref().map(|name| (NAME, name)), Some((TEXT, text.as_str()))];
            let mut rows = self.rows(&parts.into_iter().flatten().collect::<Vec<_>>(), column);
            rows[0].insert(0, Piece { look: TIME, x: MARGIN + column - AFTER_TIME - width, y: 0.0, signs });
            self.set(rows, TEXT, LEADING, gap);
            gap = 5.0;
        }
        self.number();
    }

    /// The heading of a part of the document, `gap` below what is there. Returns how far the next thing stands
    /// below: the same distance again where there is no word for a heading.
    fn part(&mut self, title: &str, gap: f32, company: f32) -> f32 {
        const ROW: f32 = 20.0;
        const BELOW: f32 = 10.0;
        let title = composed(&one_line(title));
        if title.is_empty() {
            return gap;
        }
        let rows = self.rows(&[(PART, &title)], 0.0);
        self.keep(gap + ROW * rows.len() as f32 + company);
        self.set(rows, PART, ROW, gap);
        BELOW
    }

    /// One paragraph of what a model wrote, `gap` below what is there. A heading stays with its `company`.
    fn written(&mut self, block: &Block, gap: f32, company: f32) {
        let is_heading = block.kind == Kind::Heading;
        // The file has no slanted letters and none of one width, so such words are set like the others.
        let look = |bold: bool| match (is_heading, bold) {
            (true, _) => SUBHEADING,
            (false, true) => NAME,
            (false, false) => TEXT,
        };
        let texts: Vec<(Look, String)> =
            block.spans.iter().map(|span| (look(span.bold), composed(&span.text))).collect();
        let parts: Vec<(Look, &str)> = texts.iter().map(|(look, text)| (*look, text.as_str())).collect();
        let Some(sign) = block.kind.sign() else {
            let rows = self.rows(&parts, 0.0);
            if is_heading {
                self.keep(gap + LEADING * rows.len() as f32 + company);
            }
            return self.set(rows, look(false), LEADING, gap);
        };
        // Like a time, the sign has a space of its own and stands as close to its text as one word to the next:
        // further apart, a copy of the page would be all of its signs first and all of its points after them.
        let (signs, width) = self.signs(SIGN, &format!("{sign} "));
        // A task that is done and one that is not begin at the same place, whatever their signs.
        let column = match block.kind {
            Kind::Task(_) => ["□ ", "✓ "].map(|sign| self.measure(SIGN, sign)).into_iter().fold(0.0, f32::max),
            _ => width,
        };
        let left = STEP * block.depth as f32;
        let mut rows = self.rows(&parts, left + column + AFTER_TIME);
        rows[0].insert(0, Piece { look: SIGN, x: MARGIN + left + column - width, y: 0.0, signs });
        self.set(rows, TEXT, LEADING, gap);
    }

    /// Goes on to the next page unless this much room is left on this one: enough for a heading and what it takes
    /// along. A heading at the foot of a page, with its text on the next one, belongs to nothing.
    fn keep(&mut self, room: f32) {
        if self.taken > 0.0 && HEIGHT - 2.0 * MARGIN - self.taken < room {
            self.pages.push(Vec::new());
            self.taken = 0.0;
        }
    }

    /// The number of a letter in the font of this look, and how wide it is there, in points.
    fn sign(&mut self, look: Look, letter: char) -> (u16, f32) {
        let font = &mut self.fonts[look.weight as usize];
        let number = font.sign(letter, look.tabular);
        (number, font.signs[usize::from(number)].width * look.size / 1000.0)
    }

    /// How wide a short text would be. Its signs get no numbers: the file holds only what stands on a page.
    fn measure(&self, look: Look, text: &str) -> f32 {
        let font = &self.fonts[look.weight as usize];
        let widths = text.chars().map(|letter| font.width(font.glyph(letter, look.tabular)));
        widths.sum::<f32>() * look.size / 1000.0
    }

    /// A short text as it is, and how wide it is.
    fn signs(&mut self, look: Look, text: &str) -> (Vec<u16>, f32) {
        let signs: Vec<(u16, f32)> = text.chars().map(|letter| self.sign(look, letter)).collect();
        (signs.iter().map(|(number, _)| *number).collect(), signs.iter().map(|(_, width)| width).sum())
    }

    /// Breaks text into rows that fit between `indent` and the right margin. Each part has a look of its own, and
    /// one follows the other without anything between them: a word may begin in one look and end in another. There
    /// is always a first row, even with nothing in it.
    fn rows(&mut self, parts: &[(Look, &str)], indent: f32) -> Vec<Vec<Piece>> {
        let room = WIDTH - 2.0 * MARGIN - indent;
        let mut rows = vec![Vec::<Piece>::new()];
        // Where the last row ends, counted from the indent.
        let mut end = 0.0;
        let add = |rows: &mut Vec<Vec<Piece>>, look: Look, number: u16, end: f32| {
            let Some(row) = rows.last_mut() else { return };
            match row.last_mut() {
                Some(piece) if piece.look == look => piece.signs.push(number),
                _ => row.push(Piece { look, x: MARGIN + indent + end, y: 0.0, signs: vec![number] }),
            }
        };
        let letters = parts.iter().flat_map(|&(look, text)| text.chars().map(move |letter| (look, letter)));
        let letters: Vec<(Look, char)> = letters.filter(|(_, letter)| !is_unseen(*letter)).collect();
        for word in letters.split(|(_, letter)| *letter == ' ').filter(|word| !word.is_empty()) {
            let signs: Vec<(u16, f32)> = word.iter().map(|&(look, letter)| self.sign(look, letter)).collect();
            let width: f32 = signs.iter().map(|(_, width)| width).sum();
            // A space looks like what stands in front of it, so a bold name ends where its space ends.
            if let Some(before) = rows.last().and_then(|row| row.last()).map(|piece| piece.look) {
                let (space, gap) = self.sign(before, ' ');
                if end + gap + width > room {
                    rows.push(Vec::new());
                    end = 0.0;
                } else {
                    add(&mut rows, before, space, end);
                    end += gap;
                }
            }
            for (&(look, letter), (number, width)) in word.iter().zip(signs) {
                // A word that is longer than a whole row is cut where the row ends, but never between a letter
                // and the mark above it.
                if end > 0.0 && end + width > room && !is_combining_mark(letter) {
                    rows.push(Vec::new());
                    end = 0.0;
                }
                add(&mut rows, look, number, end);
                end += width;
            }
        }
        rows
    }

    /// Puts rows under what is already there, and goes on to a new page where this one ends.
    fn set(&mut self, rows: Vec<Vec<Piece>>, look: Look, leading: f32, gap: f32) {
        if self.taken > 0.0 {
            self.taken += gap;
        }
        let mut left = rows.len();
        let mut rows = rows.into_iter();
        while left > 0 {
            let fit = ((HEIGHT - 2.0 * MARGIN - self.taken) / leading) as usize;
            let here = share(left, fit, self.taken == 0.0);
            for mut row in rows.by_ref().take(here) {
                // A capital letter stands in the middle of the height of its row.
                let y = HEIGHT - MARGIN - self.taken - (leading + self.capital * look.size) / 2.0;
                row.iter_mut().for_each(|piece| piece.y = y);
                if let Some(page) = self.pages.last_mut() {
                    page.append(&mut row);
                }
                self.taken += leading;
            }
            left -= here;
            if left > 0 {
                self.pages.push(Vec::new());
                self.taken = 0.0;
            }
        }
    }

    /// "3 / 41" at the foot of every page. A single page needs no number.
    fn number(&mut self) {
        let count = self.pages.len();
        if count < 2 {
            return;
        }
        for page in 0..count {
            let (signs, width) = self.signs(TIME, &format!("{} / {count}", page + 1));
            self.pages[page].push(Piece { look: TIME, x: (WIDTH - width) / 2.0, y: NUMBER, signs });
        }
    }

    /// Writes the pages and the fonts down as a PDF.
    fn file(self, title: &str) -> Result<Vec<u8>> {
        let mut pdf = Pdf::new();
        let mut last = 0;
        let mut fresh = || {
            last += 1;
            Ref::new(last)
        };
        let (root, tree, about) = (fresh(), fresh(), fresh());
        // What the same recording gives twice is the same file, so its mark comes from what is in it.
        let mut mark = Sha256::new();
        mark.update(title);

        let names = [Name(b"F1"), Name(b"F2")];
        let mut used = Vec::new();
        for (font, name) in self.fonts.iter().zip(names).filter(|(font, _)| font.signs.len() > 1) {
            let font_ref = fresh();
            embed(&mut pdf, font, font_ref, &mut fresh)?;
            used.push((name, font_ref));
        }

        let mut pages = Vec::new();
        for pieces in &self.pages {
            let mut content = Content::new();
            content.begin_text();
            let mut before: Option<Look> = None;
            for piece in pieces {
                let Look { weight, size, gray, .. } = piece.look;
                if before.map(|look| (look.weight, look.size)) != Some((weight, size)) {
                    content.set_font(names[weight as usize], size);
                }
                if before.map(|look| look.gray) != Some(gray) {
                    content.set_fill_gray(gray);
                }
                before = Some(piece.look);
                content.set_text_matrix([1.0, 0.0, 0.0, 1.0, hundredths(piece.x), hundredths(piece.y)]);
                let bytes: Vec<u8> = piece.signs.iter().flat_map(|number| number.to_be_bytes()).collect();
                content.show(Str(&bytes));
            }
            content.end_text();
            let content = content.finish();
            mark.update(content.as_slice());

            let (page, stream) = (fresh(), fresh());
            pdf.stream(stream, &packed(content.as_slice())?).filter(Filter::FlateDecode);
            let mut sheet = pdf.page(page);
            sheet.parent(tree).media_box(Rect::new(0.0, 0.0, WIDTH, HEIGHT)).contents(stream);
            sheet.resources().fonts().pairs(used.iter().copied());
            sheet.finish();
            pages.push(page);
        }

        pdf.pages(tree).kids(pages.iter().copied()).count(pages.len() as i32);
        // The window of a reader shows the name of the recording, if it has one, and not the name of the file.
        let mut catalog = pdf.catalog(root);
        catalog.pages(tree);
        if !title.is_empty() {
            catalog.viewer_preferences().display_doc_title(true);
        }
        catalog.finish();
        let mut info = pdf.document_info(about);
        info.producer(TextStr(concat!("Echo ", env!("CARGO_PKG_VERSION"))));
        if !title.is_empty() {
            info.title(TextStr(title));
        }
        info.finish();
        let mark = mark.finalize()[..16].to_vec();
        pdf.set_file_id((mark.clone(), mark));
        Ok(pdf.finish())
    }
}

/// How far a paragraph of a summary stands below the one above it. A heading belongs to what follows it, and the
/// points of a list belong together.
fn distance(above: &Block, block: &Block) -> f32 {
    let is_point = |block: &Block| block.kind.sign().is_some();
    match (&above.kind, &block.kind) {
        (_, Kind::Heading) => ABOVE_HEADING,
        (Kind::Heading, _) => BELOW_HEADING,
        _ if is_point(above) && is_point(block) => 4.0,
        _ => 7.0,
    }
}

/// How many of the rows that are left of a paragraph go onto a page with room for `fit` of them. Neither its last row
/// nor its first one stands alone on a page: two go on together, or the paragraph begins on the next page.
fn share(left: usize, fit: usize, page_is_empty: bool) -> usize {
    if fit >= left {
        return left;
    }
    let here = if left - fit == 1 { fit.saturating_sub(1) } else { fit };
    match here {
        // An empty page takes a row in any case, or a row higher than a page would never be set.
        0 | 1 if page_is_empty => 1,
        0 | 1 => 0,
        _ => here,
    }
}

/// Signs that steer a text without being seen: places where a word may be broken or must not be, marks for the
/// direction of writing, and the choice between two drawings of an emoji. As a box each would look like a mistake.
fn is_unseen(letter: char) -> bool {
    let breaks_and_directions = matches!(letter, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}');
    let joins_and_choices = matches!(letter, '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}');
    breaks_and_directions || joins_and_choices
}

/// Positions with two places after the point: a printer cannot tell more, and the file stays small.
fn hundredths(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

fn packed(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::default());
    packer.write_all(bytes)?;
    Ok(packer.finish()?)
}

/// Puts a font into the file: the drawings of the signs in use and nothing else, how wide each one is, and which
/// letter it stands for.
fn embed(pdf: &mut Pdf, font: &Font, type0: Ref, fresh: &mut impl FnMut() -> Ref) -> Result<()> {
    const SYSTEM: SystemInfo = SystemInfo { registry: Str(b"Adobe"), ordering: Str(b"Identity"), supplement: 0 };
    let [descendant, descriptor, file, map, letters] = [(); 5].map(|()| fresh());

    let mut glyphs = subsetter::GlyphRemapper::new();
    let places: Vec<u8> = font.signs.iter().flat_map(|sign| glyphs.remap(sign.glyph.0).to_be_bytes()).collect();
    let subset = subsetter::subset(font.file, 0, &glyphs).with_context(|| format!("cannot cut {}", font.name))?;
    // Six letters in front of the name say that this is a part of the font, and which one.
    let tag: String = Sha256::digest(&subset)[..6].iter().map(|byte| char::from(b'A' + byte % 26)).collect();
    let name = format!("{tag}+{}", font.name);
    let name = Name(name.as_bytes());

    pdf.type0_font(type0)
        .base_font(name)
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(descendant)
        .to_unicode(letters);
    let mut cid = pdf.cid_font(descendant);
    cid.subtype(CidFontType::Type2).base_font(name).system_info(SYSTEM).font_descriptor(descriptor);
    cid.cid_to_gid_map_stream(map);
    cid.widths().consecutive(0, font.signs.iter().map(|sign| sign.width));
    cid.finish();

    let face = &font.face;
    let scaled = |units: i16| f32::from(units) * 1000.0 / f32::from(face.units_per_em());
    let bounds = face.global_bounding_box();
    let weight = f32::from(face.weight().to_number());
    pdf.font_descriptor(descriptor)
        .name(name)
        .flags(FontFlags::SYMBOLIC)
        .bbox(Rect::new(scaled(bounds.x_min), scaled(bounds.y_min), scaled(bounds.x_max), scaled(bounds.y_max)))
        .italic_angle(0.0)
        .ascent(scaled(face.ascender()))
        .descent(scaled(face.descender()))
        .cap_height(scaled(face.capital_height().unwrap_or(face.ascender())))
        // A TrueType font does not say how thick its stems are. This is the estimate that other writers use.
        .stem_v(10.0 + 0.244 * (weight - 50.0))
        .font_file2(file);
    pdf.stream(file, &packed(&subset)?).filter(Filter::FlateDecode).pair(Name(b"Length1"), subset.len() as i32);
    pdf.stream(map, &packed(&places)?).filter(Filter::FlateDecode);

    let mut cmap = UnicodeCmap::<u16>::new(Name(b"Custom"), SYSTEM);
    for (number, sign) in font.signs.iter().enumerate() {
        if let (Ok(number), Some(letter)) = (u16::try_from(number), sign.letter) {
            cmap.pair(number, letter);
        }
    }
    pdf.cmap(letters, &packed(cmap.finish().as_slice())?).filter(Filter::FlateDecode);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Segment, Summary};
    use crate::text::SpeakerNames;

    /// Measured with the program that Preview, Safari and the preview of the Finder read a PDF with. Up to five
    /// points from the last figure of a time, a text is on the line of its time. From six points on, all times of a
    /// page come first in a copy and all texts after them, and a search for "12:34 Привет" finds nothing.
    #[test]
    fn a_time_stands_as_close_to_its_text_as_one_word_to_the_next() {
        let said = |start: f64, text: &str| Segment {
            id: String::new(),
            start_time: start,
            end_time: start,
            text: text.into(),
            speaker: Some(crate::model::Speaker::Me),
        };
        let mut entry: Entry = serde_json::from_str(r#"{"id":"a","fileName":"Созвон","createdAt":""}"#).unwrap();
        // Times of five, six and seven signs in one column, with a name in front of the text and without one.
        entry.segments = vec![said(5.0, "Привет"), said(6000.0, "Сто минут"), said(71_111.0, "Почти сутки")];
        let names = Some(SpeakerNames { me: "Я", others: "Собеседники" });
        for names in [names, None] {
            let words = Words {
                names,
                date: "",
                length: "",
                text: "",
                summary: "",
                questions: "",
                hint_at: "",
                what_to_say: "",
            };
            let mut sheets = Sheets::new().unwrap();
            sheets.fill("Созвон", &entry, &words);
            let page = &sheets.pages[0];
            let times: Vec<usize> = (0..page.len()).filter(|place| page[*place].look == TIME).collect();
            assert_eq!(times.len(), 3);
            for place in times {
                let (time, text) = (&page[place], &page[place + 1]);
                let signs = &sheets.fonts[0].signs;
                // Without the space at its end: that one is not seen.
                let figures: f32 = time.signs.iter().rev().skip(1).map(|sign| signs[usize::from(*sign)].width).sum();
                let between = text.x - (time.x + figures * TIME.size / 1000.0);
                assert!((3.5..=4.5).contains(&between) && text.y == time.y, "{between} points");
            }
            // The longest time begins at the margin, and every text at the same place.
            let begins: Vec<f32> = page.iter().filter(|piece| piece.look == TIME).map(|piece| piece.x).collect();
            assert!(begins[0] > begins[1] && begins[1] > begins[2] && begins[2] == MARGIN, "{begins:?}");
        }
    }

    /// A recording with nothing but what a model wrote about it.
    fn summed_up(summary: &str) -> Entry {
        let mut entry: Entry = serde_json::from_str(r#"{"id":"a","fileName":"Созвон","createdAt":""}"#).unwrap();
        entry.summary = Some(Summary { text: summary.into(), model: String::new(), created_at: String::new() });
        entry
    }

    const HEADINGS: Words = Words {
        names: None,
        date: "",
        length: "",
        text: "Текст",
        summary: "Итоги",
        questions: "",
        hint_at: "",
        what_to_say: "",
    };

    /// The same measure as for a time: further away than a word, the signs of a page are a column of their own.
    #[test]
    fn the_sign_of_a_point_stands_as_close_to_its_text_as_one_word_to_the_next() {
        let entry = summed_up("- [x] Готово\n- [ ] Сделать\n- Пункт\n  - Глубже\n9. Девятый\n12) Двенадцатый");
        let mut sheets = Sheets::new().unwrap();
        sheets.fill("Созвон", &entry, &HEADINGS);
        let page = &sheets.pages[0];
        let signs: Vec<usize> = (0..page.len()).filter(|place| page[*place].look == SIGN).collect();
        assert_eq!(signs.len(), 6);
        let glyphs = &sheets.fonts[0].signs;
        for place in &signs {
            let (sign, text) = (&page[*place], &page[*place + 1]);
            // Without the space at its end: that one is not seen.
            let seen: f32 = sign.signs.iter().rev().skip(1).map(|sign| glyphs[usize::from(*sign)].width).sum();
            let between = text.x - (sign.x + seen * SIGN.size / 1000.0);
            assert!((3.5..=4.9).contains(&between) && text.y == sign.y, "{between} points");
        }
        let begins = |point: usize| (page[signs[point]].x, page[signs[point] + 1].x);
        // A task that is done and one that is not begin at one place, though a check mark is narrower than a box.
        assert!(begins(0).1 == begins(1).1 && begins(0).0 > begins(1).0, "{:?} and {:?}", begins(0), begins(1));
        // A point inside another stands a step further in, sign and text.
        assert_eq!((begins(3).0 - begins(2).0, begins(3).1 - begins(2).1), (STEP, STEP));
        assert_eq!(begins(1).0, MARGIN, "and the outer ones begin at the margin");
        // A long number pushes its text along instead of running into it.
        assert!(begins(5).1 > begins(4).1 && begins(4).0 == MARGIN && begins(5).0 == MARGIN);

        // The check mark is measured for every task, to keep them in step. Where no task is done, it is not in the file.
        let mut sheets = Sheets::new().unwrap();
        sheets.fill("Созвон", &summed_up("- [ ] Сделать"), &HEADINGS);
        let letters: String = sheets.fonts[0].signs.iter().filter_map(|sign| sign.letter).collect();
        assert!(letters.contains('□') && !letters.contains('✓'), "{letters}");
    }

    #[test]
    fn a_heading_is_never_the_last_thing_on_a_page() {
        // How many pieces of a look a page has under a height, not counting the number of the page at its foot.
        let below = |page: &[Piece], look: Look, y: f32| {
            page.iter().filter(|piece| piece.look == look && piece.y < y && piece.y > NUMBER).count()
        };
        // A paragraph of one row, of two, and so on: the rule about single rows treats each length in its own way.
        for sentences in 1..=5 {
            let text = "Берём первый вариант, а второй показываем на небольшой группе покупателей. ".repeat(sentences);
            let rows = Sheets::new().unwrap().rows(&[(TEXT, &text)], 0.0).len();
            let said = Segment { id: String::new(), start_time: 5.0, end_time: 9.0, text: text.clone(), speaker: None };
            // One more paragraph above each time, so that the headings come to stand at every height of the page.
            for paragraphs in 0..60 {
                let above: String = (0..paragraphs).map(|number| format!("Абзац {number}.\n\n")).collect();
                for (headings, count) in [("## Решения\n", 1), ("## Решения\n### Главное\n", 2)] {
                    let mut entry = summed_up(&format!("{above}{headings}{text}"));
                    entry.segments = vec![said.clone()];
                    let mut sheets = Sheets::new().unwrap();
                    sheets.fill("Созвон", &entry, &HEADINGS);
                    let case = format!("{rows} rows under {count}, {paragraphs} paragraphs above");
                    // Headings that follow each other stay together, with two rows of their text at the least.
                    let has_heading = |page: &&Vec<Piece>| page.iter().any(|piece| piece.look == SUBHEADING);
                    let pages: Vec<&Vec<Piece>> = sheets.pages.iter().filter(has_heading).collect();
                    assert_eq!(pages.len(), 1, "{case}");
                    let headings = pages[0].iter().filter(|piece| piece.look == SUBHEADING).map(|piece| piece.y);
                    assert_eq!(headings.clone().count(), count, "{case}");
                    assert!(below(pages[0], TEXT, headings.fold(f32::MAX, f32::min)) >= rows.min(2), "{case}");
                    // The heading above the conversation takes the first line along, which begins with its time.
                    let part =
                        |page: &Vec<Piece>| page.iter().rev().find(|piece| piece.look == PART).map(|piece| piece.y);
                    let (page, heading) = sheets.pages.iter().rev().find_map(|page| Some((page, part(page)?))).unwrap();
                    assert!(below(page, TIME, heading) == 1 && below(page, TEXT, heading) >= rows.min(2), "{case}");
                }
            }
        }
    }

    #[test]
    fn neither_the_first_nor_the_last_row_of_a_paragraph_stands_alone() {
        // (rows left, room on the page, the page is empty) and how many of them stay on this page.
        for ((left, fit, page_is_empty), here) in [
            ((3, 10, false), 3),
            ((5, 4, false), 3),
            ((5, 3, false), 3),
            ((5, 1, false), 0),
            ((2, 1, false), 0),
            ((3, 2, false), 0),
            ((1, 0, false), 0),
            ((100, 46, true), 46),
            ((47, 46, true), 45),
            ((2, 1, true), 1),
            ((1, 0, true), 1),
        ] {
            assert_eq!(share(left, fit, page_is_empty), here, "{left} rows left, room for {fit}");
        }
    }
}
