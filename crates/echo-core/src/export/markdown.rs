//! Markdown: a text that reads well as it is, and gets headings and bold names wherever it is shown.

use std::borrow::Cow;

use super::{Words, heading, lines, meta, one_line, summary};
use crate::model::Entry;
use crate::text;

/// The name of the recording, what is known about it, every line with its time, and then what the models wrote: the
/// summary, and the questions with their answers.
pub fn markdown(entry: &Entry, words: &Words) -> String {
    let mut blocks = vec![titled(1, &heading(entry))];
    let meta = meta(entry, words);
    if !meta.is_empty() {
        // Slanted, and so never taken for a list: "22. Dezember" alone would begin one.
        blocks.push(format!("*{}*", escaped(&meta)));
    }
    for line in lines(entry, words) {
        // The time stands the way the models point to it, so a moment from the summary is found by searching.
        let name = line.name.map(|name| format!("**{}:**", escaped(&name)));
        let parts = [Some(format!("[{}]", line.time)), name, Some(escaped(&line.text))];
        blocks.push(parts.into_iter().flatten().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" "));
    }
    if let Some(summary) = summary(entry) {
        blocks.push(titled(2, words.summary));
        blocks.push(below(2, &summary.text));
    }
    if !entry.notes.is_empty() {
        blocks.push(titled(2, words.questions));
    }
    for note in &entry.notes {
        let asked = one_line(&note.question);
        blocks.push(titled(3, if asked.is_empty() { words.what_to_say } else { &asked }));
        let given = note.at.map(|at| one_line(&words.hint_at.replace("{time}", &text::timestamp(at))));
        if let Some(given) = given.filter(|given| !given.is_empty()) {
            blocks.push(format!("*{}*", escaped(&given)));
        }
        blocks.push(below(3, &note.answer));
    }
    blocks.retain(|block| !block.is_empty());
    blocks.join("\n\n") + "\n"
}

/// A heading of this depth.
fn titled(depth: usize, text: &str) -> String {
    let mut text = escaped(&one_line(text));
    // Left as it is, a `#` at the end would be taken for the end of the heading and disappear.
    if text.ends_with('#') {
        text.insert(text.len() - 1, '\\');
    }
    format!("{} {text}", "#".repeat(depth))
}

/// What a model wrote, with its headings moved below a heading of this depth. A summary comes with headings of the
/// second depth, and would otherwise stand next to its own title instead of under it.
fn below(depth: usize, markdown: &str) -> String {
    let marks = |line: &str| {
        let marks = line.bytes().take_while(|sign| *sign == b'#').count();
        ((1..=6).contains(&marks) && line[marks..].starts_with(' ')).then_some(marks)
    };
    // The fence of the piece of code that a line is in. A `#` in there is a comment, not a heading.
    let mut code: Option<&str> = None;
    let mut lines: Vec<(Cow<str>, Option<usize>)> = Vec::new();
    for line in markdown.trim().lines() {
        lines.push(if code.is_none() { (shown(line), marks(line)) } else { (line.into(), None) });
        code = match (code, fence(line)) {
            (Some(open), Some(close)) if close.starts_with(open) && line.trim() == close => None,
            (None, open) => open,
            (open, _) => open,
        };
    }
    // An answer that was cut off in the middle of its code would turn everything after it into code as well.
    lines.extend(code.map(|open| (open.into(), None)));
    let highest = lines.iter().filter_map(|(_, marks)| *marks).min();
    let deeper = highest.map_or(0, |highest| (depth + 1).saturating_sub(highest));
    let moved = lines.iter().map(|(line, marks)| match marks {
        Some(marks) => format!("{}{}", "#".repeat((marks + deeper).min(6)), &line[*marks..]),
        None => line.to_string(),
    });
    moved.collect::<Vec<_>>().join("\n")
}

/// A line as everybody gets to see it. One that begins like "[12:34]: да" would be taken for the address of a link:
/// it would not be shown at all, and every [12:34] of the document, the times of the lines among them, would lead
/// to "да".
fn shown(line: &str) -> Cow<'_, str> {
    let begins = line.trim_start();
    match begins.find(']') {
        Some(end) if begins.starts_with('[') && begins[end + 1..].starts_with(':') => {
            format!("{}\\{begins}", &line[..line.len() - begins.len()]).into()
        }
        _ => line.into(),
    }
}

/// The row of signs that begins or ends a piece of code, if this line is one.
pub(super) fn fence(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let sign = line.chars().next().filter(|sign| matches!(sign, '`' | '~'))?;
    let long = line.len() - line.trim_start_matches(sign).len();
    (long >= 3).then(|| &line[..long])
}

/// Text that Markdown shows the way it was said. Only signs that would begin something get a mark, so the file still
/// reads well in a plain editor: "R&D" and "5 > 3" stay as they are.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 8);
    for (place, sign) in text.char_indices() {
        let begins_something = match sign {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '~' => true,
            '&' => names_a_sign(&text[place + 1..]),
            _ => false,
        };
        if begins_something {
            escaped.push('\\');
        }
        escaped.push(sign);
    }
    escaped
}

/// Whether an `&` in front of this would be read as the name of a sign, like `&amp;` or `&#8212;`.
fn names_a_sign(rest: &str) -> bool {
    let name = rest.strip_prefix('#').unwrap_or(rest);
    let end = name.find(|sign: char| !sign.is_ascii_alphanumeric()).unwrap_or(name.len());
    end > 0 && name[end..].starts_with(';')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Note;

    #[test]
    fn only_signs_that_would_begin_something_are_marked() {
        for (said, written) in [
            ("Цена *со скидкой* и my_file", r"Цена \*со скидкой\* и my\_file"),
            ("[музыка] <b>громко</b>", r"\[музыка\] \<b>громко\</b>"),
            (r"C:\Users и `код`", r"C:\\Users и \`код\`"),
            ("~5 минут", r"\~5 минут"),
            ("R&D, Q&A и 5 > 3 & 2 < 4", r"R&D, Q&A и 5 > 3 & 2 \< 4"),
            ("&amp; &#8212; &#x2014; &copy;", r"\&amp; \&#8212; \&#x2014; \&copy;"),
            ("Просто слова. Вопрос? Да! № 5, 100 %", "Просто слова. Вопрос? Да! № 5, 100 %"),
        ] {
            assert_eq!(escaped(said), written);
        }
    }

    #[test]
    fn a_heading_keeps_the_sign_at_its_end() {
        assert_eq!(titled(1, "Урок C#"), r"# Урок C\#");
        assert_eq!(titled(2, "Задача #12 готова"), "## Задача #12 готова");
        assert_eq!(titled(3, "Первая\nстрока\tвопроса"), "### Первая строка вопроса");
    }

    #[test]
    fn headings_of_a_model_move_below_the_title_of_their_part() {
        let summary = "## Коротко\nДоговорились.\n\n### Детали\n- Срок [12:34]\n\n## Задачи\n- [ ] Макет";
        assert_eq!(
            below(2, summary),
            "### Коротко\nДоговорились.\n\n#### Детали\n- Срок [12:34]\n\n### Задачи\n- [ ] Макет"
        );
        // Already deep enough, and never deeper than Markdown goes.
        assert_eq!(below(2, "#### Итог"), "#### Итог");
        assert_eq!(below(3, "# Раз\n###### Шесть"), "#### Раз\n###### Шесть");
        // No headings at all, a tag that only looks like one, and a comment in a piece of code.
        assert_eq!(below(2, "  Просто ответ.\n#работа  "), "Просто ответ.\n#работа");
        let code = "# Письмо\n```sh\n# не заголовок\n~~~\n# и это\n```\n# Итог";
        assert_eq!(below(3, code), "#### Письмо\n```sh\n# не заголовок\n~~~\n# и это\n```\n#### Итог");
    }

    #[test]
    fn a_moment_at_the_beginning_of_a_line_is_never_taken_for_a_link() {
        let answer = "Коротко:\n[12:34]: да\n  [^1]: сноска\n- [ ] задача [01:02]\n[Марина]: макеты\n```\n[a]: b\n```";
        assert_eq!(
            below(3, answer),
            "Коротко:\n\\[12:34]: да\n  \\[^1]: сноска\n- [ ] задача [01:02]\n\\[Марина]: макеты\n```\n[a]: b\n```"
        );
    }

    #[test]
    fn an_answer_that_was_cut_off_in_its_code_does_not_take_the_rest_with_it() {
        assert_eq!(below(3, "Запустите:\n````\ncargo test\n```"), "Запустите:\n````\ncargo test\n```\n````");
        assert_eq!(below(3, "~~~sh\nls"), "~~~sh\nls\n~~~");
        assert_eq!(below(3, "```\nls\n```"), "```\nls\n```", "a whole one stays as it is");
        // In a document the next question is a heading again.
        let cut = Note {
            question: "Как запустить?".into(), answer: "```\ncargo run".into(), at: None, model: None
        };
        let next = Note { question: "А тесты?".into(), answer: "`cargo test`".into(), at: None, model: None };
        let mut entry: Entry = serde_json::from_str(r#"{"id":"a","fileName":"Код.m4a","createdAt":""}"#).unwrap();
        entry.notes = vec![cut, next];
        let nothing = Words {
            names: None,
            date: "",
            length: "",
            text: "",
            summary: "",
            questions: "",
            hint_at: "",
            what_to_say: "",
        };
        let words = Words { questions: "Вопросы", ..nothing };
        assert_eq!(
            markdown(&entry, &words),
            "# Код\n\n## Вопросы\n\n### Как запустить?\n\n```\ncargo run\n```\n\n### А тесты?\n\n`cargo test`\n"
        );
    }
}
