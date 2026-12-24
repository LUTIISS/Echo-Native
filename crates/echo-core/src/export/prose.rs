//! What a model wrote, taken apart for a page: headings, paragraphs, lists and tasks, and the words that stand out.
//!
//! It is the Markdown that the window shows (`apps/echo/src/markdown.rs`): only what models really use. The window
//! is patient with a text that is still being written. A document gets a finished one, so here a sign that opens
//! nothing stays a sign: "5 * 3" keeps its star.

use super::markdown::fence;
use super::one_line;

/// One paragraph of what a model wrote.
#[derive(Debug, PartialEq)]
pub(super) struct Block {
    pub kind: Kind,
    /// How far a point of a list stands in, from 0 to 3.
    pub depth: usize,
    pub spans: Vec<Span>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Kind {
    Heading,
    Text,
    Bullet,
    /// With the number as it was written: "3." or "3)".
    Number(String),
    /// A task, and whether it is done.
    Task(bool),
}

impl Kind {
    /// What stands in front of a point of a list. The font of a PDF has a drawing for each of these signs. Word
    /// borrows the check mark from another font where its own has none.
    pub fn sign(&self) -> Option<&str> {
        match self {
            Self::Heading | Self::Text => None,
            Self::Bullet => Some("•"),
            Self::Number(number) => Some(number),
            Self::Task(false) => Some("□"),
            Self::Task(true) => Some("✓"),
        }
    }
}

/// A piece of a paragraph in one look.
#[derive(Debug, PartialEq)]
pub(super) struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
}

/// The paragraphs of a text in their order, without the empty lines and the rules between them.
pub(super) fn blocks(markdown: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    // The fence of the piece of code that a line is in. In there a `#` is a comment and a star is a star.
    let mut code: Option<&str> = None;
    for line in markdown.lines() {
        match (code, fence(line)) {
            (Some(open), Some(close)) if close.starts_with(open) && line.trim() == close => code = None,
            (None, Some(open)) => code = Some(open),
            (Some(_), _) => {
                let spans = vec![Span { text: one_line(line), bold: false, italic: false }];
                blocks.push(Block { kind: Kind::Text, depth: 0, spans });
            }
            (None, None) => blocks.extend(block(line)),
        }
    }
    blocks.retain(|block| block.spans.iter().any(|span| !span.text.is_empty()));
    blocks
}

fn block(line: &str) -> Option<Block> {
    let content = line.trim_start();
    // An empty line, or a rule across the page.
    if content.chars().all(|sign| matches!(sign, '-' | '*' | '_') || sign.is_whitespace()) {
        return None;
    }
    let (kind, text) = kind(content);
    // As deep as the window shows it: a step for every three spaces, and for a tab.
    let is_point = kind.sign().is_some();
    let depth = if is_point { (line.len() - content.len()).div_ceil(3).min(3) } else { 0 };
    Some(Block { kind, depth, spans: spans(&one_line(text)) })
}

fn kind(line: &str) -> (Kind, &str) {
    let marks = line.bytes().take_while(|sign| *sign == b'#').count();
    if (1..=6).contains(&marks) && line[marks..].starts_with(' ') {
        // Models like to make a heading bold as well.
        return (Kind::Heading, line[marks..].trim_matches([' ', '*']));
    }
    if let Some(text) = ["- ", "* ", "• "].iter().find_map(|sign| line.strip_prefix(sign)) {
        let text = text.trim_start();
        return match text.get(..3) {
            Some("[ ]") => (Kind::Task(false), &text[3..]),
            Some("[x]" | "[X]") => (Kind::Task(true), &text[3..]),
            _ => (Kind::Bullet, text),
        };
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=3).contains(&digits) && line[digits..].starts_with([')', '.']) && line[digits + 1..].starts_with(' ') {
        return (Kind::Number(line[..=digits].to_owned()), &line[digits + 2..]);
    }
    (Kind::Text, line)
}

/// The pieces of a line, each in one look, without the signs that give them their looks.
fn spans(text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let (mut bold, mut italic) = (false, false);
    // The row of signs that has opened a piece of code. Nothing in there is a sign, and it is shown as text.
    let mut code: Option<&str> = None;
    let mut before: Option<char> = None;
    let mut rest = text;
    while let Some(letter) = rest.chars().next() {
        let after = |length: usize| rest[length..].chars().next();
        let is_word = |sign: Option<char>| sign.is_some_and(char::is_alphanumeric);
        let is_text = |sign: Option<char>| sign.is_some_and(|sign| !sign.is_whitespace());
        // How many letters of the text are a sign of Markdown here.
        let mut length = 0;
        if letter == '`' {
            let row = &rest[..rest.len() - rest.trim_start_matches('`').len()];
            match code {
                Some(open) if rest.starts_with(open) => (code, length) = (None, open.len()),
                None if rest[row.len()..].contains(row) => (code, length) = (Some(row), row.len()),
                _ => {}
            }
        } else if code.is_some() {
        } else if letter == '\\' && after(1).is_some_and(|sign| sign.is_ascii_punctuation()) {
            // The sign after it is meant as itself.
            rest = &rest[1..];
        } else if matches!(letter, '*' | '_') {
            let twice = if letter == '*' { "**" } else { "__" };
            let once = &twice[..1];
            // Only a sign that has its partner further on, right behind a letter, opens something. And an
            // underscore inside a word belongs to the word: my_file_name.
            let has_partner = |mark: &str| {
                let later = &rest[mark.len()..];
                later.match_indices(mark).any(|(place, _)| is_text(later[..place].chars().next_back()))
            };
            let is_outside_word = |neighbour: Option<char>| letter == '*' || !is_word(neighbour);
            let opens = |mark: &str| is_text(after(mark.len())) && is_outside_word(before) && has_partner(mark);
            let closes = |mark: &str| is_text(before) && is_outside_word(after(mark.len()));
            let turns = |on: bool, mark: &str| if on { closes(mark) } else { opens(mark) };
            if rest.starts_with(twice) && turns(bold, twice) {
                (bold, length) = (!bold, 2);
            // Two signs that have made nothing bold do not slant anything either.
            } else if turns(italic, once) && (italic || after(1) != Some(letter)) {
                (italic, length) = (!italic, 1);
            }
        }
        let shown = if length > 0 { None } else { rest.chars().next() };
        if let Some(letter) = shown {
            match spans.last_mut() {
                Some(span) if (span.bold, span.italic) == (bold, italic) => span.text.push(letter),
                _ => spans.push(Span { text: letter.into(), bold, italic }),
            }
            length = letter.len_utf8();
        }
        before = rest[..length].chars().next_back();
        rest = &rest[length..];
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span {
        Span { text: text.into(), bold: false, italic: false }
    }

    fn bold(text: &str) -> Span {
        Span { bold: true, ..plain(text) }
    }

    fn italic(text: &str) -> Span {
        Span { italic: true, ..plain(text) }
    }

    /// What a block says, with `*` around its bold words and `_` around its slanted ones.
    fn said(block: &Block) -> String {
        let marked = |span: &Span| match (span.bold, span.italic) {
            (true, true) => format!("*_{}_*", span.text),
            (true, false) => format!("*{}*", span.text),
            (false, true) => format!("_{}_", span.text),
            (false, false) => span.text.clone(),
        };
        block.spans.iter().map(marked).collect()
    }

    /// The same text that the test of the window reads, so the page and the window agree on what is what.
    #[test]
    fn a_summary_is_taken_apart_the_way_the_window_shows_it() {
        let text = "## Кратко\nРешили **быстро**.\n\n- пункт\n  * вложенный\n- [ ] сделать [01:05]\n- [x] готово\n\
                    3. третий\n---\n2026. Год";
        let read: Vec<_> =
            blocks(text).iter().map(|block| (block.kind.sign().map(str::to_owned), block.depth, said(block))).collect();
        let point = |sign: &str, depth: usize, text: &str| (Some(sign.to_owned()), depth, text.to_owned());
        assert_eq!(
            read,
            [
                (None, 0, "Кратко".to_owned()),
                (None, 0, "Решили *быстро*.".to_owned()),
                point("•", 0, "пункт"),
                point("•", 1, "вложенный"),
                point("□", 0, "сделать [01:05]"),
                point("✓", 0, "готово"),
                point("3.", 0, "третий"),
                (None, 0, "2026. Год".to_owned()),
            ]
        );
        let kinds: Vec<Kind> = blocks(text).into_iter().map(|block| block.kind).collect();
        assert_eq!(kinds[0], Kind::Heading);
        assert_eq!(kinds[1], Kind::Text);
        assert_eq!(kinds[6], Kind::Number("3.".into()));
    }

    #[test]
    fn headings_lists_and_tasks_are_told_from_text_that_only_looks_like_them() {
        let kinds = |text: &str| blocks(text).into_iter().map(|block| (block.kind, block.depth)).collect::<Vec<_>>();
        assert_eq!(
            kinds("# Раз\n###### Шесть\n## **Жирный**"),
            [(Kind::Heading, 0), (Kind::Heading, 0), (Kind::Heading, 0)]
        );
        assert_eq!(said(&blocks("## **Жирный**")[0]), "Жирный");
        // A tag, seven signs, and a number that ends a sentence.
        assert_eq!(kinds("#работа\n####### семь\n2026 год. Итоги\n1.б"), [0; 4].map(|depth| (Kind::Text, depth)));
        assert_eq!(
            kinds("1) первый\n12. двенадцатый"),
            [(Kind::Number("1)".into()), 0), (Kind::Number("12.".into()), 0)]
        );
        assert_eq!(kinds("- [X] раз\n• два\n* три"), [(Kind::Task(true), 0), (Kind::Bullet, 0), (Kind::Bullet, 0)]);
        // A box that is no box, and brackets in the text of a task.
        assert_eq!(said(&blocks("- [x] вписать [ ] в форму")[0]), "вписать [ ] в форму");
        assert_eq!(blocks("- [y] не задача")[0].kind, Kind::Bullet);
        // Lines from Windows, a tab, and a list that is deeper than a page can show.
        assert_eq!(
            kinds("## Итог\r\n- [ ] раз\r\n\t- два\r\n            - на дне"),
            [(Kind::Heading, 0), (Kind::Task(false), 0), (Kind::Bullet, 1), (Kind::Bullet, 3)]
        );
        // Text that stands in keeps its place at the margin: only a list has steps.
        assert_eq!(kinds("   Просто текст"), [(Kind::Text, 0)]);
        // Nothing to show: empty lines, rules, a point without a word.
        assert_eq!(kinds(" \n\n---\n***\n- \n**\n\t\n"), []);
    }

    #[test]
    fn words_stand_out_without_the_signs_around_them() {
        for (written, read) in [
            ("Срок **12 дней** [62:05]", vec![plain("Срок "), bold("12 дней"), plain(" [62:05]")]),
            (
                "__жирный__ и _наклонный_ и *тоже*",
                vec![bold("жирный"), plain(" и "), italic("наклонный"), plain(" и "), italic("тоже")],
            ),
            ("***важно***", vec![Span { bold: true, italic: true, text: "важно".into() }]),
            ("**Марина:** макеты", vec![bold("Марина:"), plain(" макеты")]),
            ("слово**жирное**слово", vec![plain("слово"), bold("жирное"), plain("слово")]),
            // Code is shown as text, and nothing in it is a sign.
            ("Запустите `cargo test **x**` сейчас", vec![plain("Запустите cargo test **x** сейчас")]),
            ("`a*b` и `c_d`", vec![plain("a*b и c_d")]),
        ] {
            assert_eq!(spans(written), read, "{written}");
        }
    }

    #[test]
    fn a_sign_that_opens_nothing_stays_in_the_text() {
        for kept in [
            "5 * 3 = 15",
            "Цена* указана без НДС",
            "my_file_name и snake_case",
            "**Важно",
            "Важно**",
            "a ** b ** c",
            "один ` знак",
            "_",
            "*",
            "**",
            "`",
            "C:\\Users\\matvey",
            "[ссылка](https://example.com/a_b)",
        ] {
            assert_eq!(spans(kept), [plain(kept)], "{kept}");
        }
        // A sign with a line in front of it is meant as itself, and the line is not shown.
        assert_eq!(spans(r"5 \* 3 и \_так\_ и \\"), [plain(r"5 * 3 и _так_ и \")]);
        assert_eq!(spans(r"\*не курсив\*"), [plain("*не курсив*")]);
        assert_eq!(spans(""), []);
    }

    #[test]
    fn a_piece_of_code_stays_text_line_by_line() {
        let text = "Запустите:\n```sh\n# не заголовок\n- не список **и не жирный**\n```\n# Итог";
        let read: Vec<_> = blocks(text).iter().map(|block| (block.kind.sign().is_some(), said(block))).collect();
        assert_eq!(
            read,
            [
                (false, "Запустите:".to_owned()),
                (false, "# не заголовок".to_owned()),
                (false, "- не список **и не жирный**".to_owned()),
                (false, "Итог".to_owned()),
            ]
        );
        assert_eq!(blocks(text)[3].kind, Kind::Heading);
        // Cut off in its code: the rest is code, and nothing is lost.
        assert_eq!(blocks("```\ncargo run").len(), 1);
    }

    /// A summary is whatever a model has written. Nothing in it may end the making of a document.
    #[test]
    fn any_text_can_be_taken_apart() {
        let odd = [
            "",
            " ",
            "#",
            "####",
            "- ",
            "- [",
            "- [x",
            "- [ ]",
            "•",
            "1.",
            "12)",
            "999. ",
            "**",
            "***",
            "****",
            "_",
            "__",
            "`",
            "``",
            "\\",
            "\\\\",
            "*a",
            "a*",
            "**a*",
            "*a**",
            "_a__b_",
            "```rust\nlet x = 1;\n```",
            "~~~\n~~~",
            "| a | b |\n|---|---|",
            "> цитата",
            "Привет 👋🏽 **мир** _курсив_ `код` [01:02]",
            "مرحبا **بالعالم** [00:05]",
            "и\u{306}**и\u{306}**",
            "строка\r\n- [ ] задача\r\n",
        ];
        for text in odd {
            for cut in (0..=text.len()).filter(|cut| text.is_char_boundary(*cut)) {
                // No letter is lost or made up: what is left out are only signs of Markdown.
                let read: String =
                    blocks(&text[..cut]).iter().flat_map(|block| &block.spans).map(|span| &*span.text).collect();
                assert!(read.chars().all(|letter| text.contains(letter)), "{text:?} cut at {cut}: {read:?}");
            }
        }
        let long = "слово ".repeat(20_000);
        assert_eq!(blocks(&long).len(), 1);
        assert_eq!(blocks(&long)[0].spans.len(), 1);
    }
}
