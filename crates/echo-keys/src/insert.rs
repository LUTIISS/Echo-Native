//! A text put into the program in front.
//!
//! Two ways, and the caller chooses ([`Way`]): as keys that carry the letters, or through the clipboard with the
//! keys for "paste". Neither knows whether anything waits for a text. The keys go to whatever has the keyboard.
//!
//! `cargo run -p echo-keys --example keys -- --type "text"` waits three seconds and types.
//!
//! # What the caller has to know
//!
//! - **Call it on a thread of your own.** A thousand letters take about half a second as keys, and a paste takes as
//!   long as [`Pace`] says, half a second as it comes. One text is put in at a time, and the next one waits.
//! - **On a Mac the clipboard is touched on the main thread**, whichever thread has called. AppKit does not bear
//!   two threads at its clipboard, and the window uses it whenever the user copies or pastes there. So the main
//!   thread has to be running its loop, as the thread of a window does, and a paste fails when it is busy for two
//!   seconds. Called on the main thread itself, a paste holds the window up for as long as it takes.
//! - **Wait until the keys of the gesture are up.** On a Mac the typed keys say themselves that no modifier is
//!   down. Windows adds whatever the user holds: Alt would turn every letter into a command of a menu. So on
//!   Windows this waits two seconds for Shift, Control, Alt and the Windows key to come up, and then gives up.
//! - **It needs a permission on a Mac**, the one that [`crate::permission`] calls `Typing`, and fails with
//!   [`Denied`](crate::permission::Denied) without it. The system would swallow the keys and say nothing.
//!
//! # As keys
//!
//! - **Any letter of any language.** A key carries its letters with it, so the keyboard layout does not have to have
//!   them: Russian with an English layout, umlauts, accents, emoji. A Mac takes a string on one key
//!   (`CGEventKeyboardSetUnicodeString`). Windows takes one unit of UTF-16 per key (`KEYEVENTF_UNICODE`), which its
//!   documentation offers for "handwriting recognition or voice recognition".
//! - **A long text goes in pieces.** One key of a Mac gets 20 units of UTF-16: the `enigo` crate found that a key
//!   loses what goes beyond that, without a word (its issue 68). A key of macOS 27 keeps thousands, as far as the
//!   key itself can be asked, but nobody has measured what arrives in a program, and small pieces cost nothing.
//!   Windows gets 64 units in one go. A piece never ends inside a letter: not between the two units of an emoji,
//!   and not between a letter and the accent, the skin tone or the joined emoji that follows it. A rest after every
//!   piece ([`Pace::between_keys`]) lets a slow program keep up.
//! - **A line break is a key of its own**, Enter or Shift+Enter as the caller says ([`LineBreak`]). It does not
//!   travel in the string of a Mac's key: `enigo` found that a string which begins with one is not typed at all (its
//!   issue 260). A chat sends what has been typed when Enter comes, and most of them begin a new line on
//!   Shift+Enter. A terminal runs the line on either. Whoever cannot know what is in front pastes, or leaves the
//!   breaks out.
//! - **Left out:** a tab becomes a space, because the key would walk through the fields of a form. Other control
//!   characters are dropped.
//! - **What cannot be typed this way.** A program that looks at the key and not at its letters gets a key that means
//!   nothing: games, remote desktops, virtual machines. `CGEvent.h` says so: "application frameworks may ignore the
//!   Unicode string in a keyboard event". On Windows a program that runs as administrator gets nothing from one that
//!   does not, and `SendInput` is documented not to tell: "neither GetLastError nor the return value will indicate
//!   the failure was caused by UIPI blocking". When Windows takes fewer keys than it was given, this fails and says
//!   what may be the reason.
//! - **A password field** of a Mac hides the keys from whoever listens (`EnableSecureEventInput`). Nothing in its
//!   documentation keeps keys from being sent to it, so expect it to take the text like any other field.
//!
//! # Through the clipboard
//!
//! The text goes on the clipboard, the keys for "paste" are pressed, and after [`Pace::after_paste`] the clipboard
//! gets back what it had. [`Clipboard`] says how that went.
//!
//! - **The keys are Cmd+V and Ctrl+V.** On a Mac it is the key where an American keyboard has its V, which is the V
//!   of every layout that keeps its shortcuts there, the Russian one included. Dvorak does not. A terminal that
//!   wants other keys for it does not paste.
//! - **Nothing tells when the program has taken the text.** One that is slower than the wait pastes what was on the
//!   clipboard before.
//! - **What is put back on a Mac:** every item with every kind of data it had, so text keeps its formatting, and
//!   pictures and files stay what they were. What a program has only promised to deliver is fetched from it while
//!   the copy is made. A program that does not answer gets a second. Then the copy is given up, the text is pasted
//!   and stays on the clipboard, and the answer is [`Lost::Unreadable`].
//! - **What is put back on Windows:** one of three things. Text, with its formatting as HTML when there was one. Or
//!   the files. Or a picture. Whatever else a program had put next to them is gone: the formulas of a spreadsheet,
//!   the layers of a drawing.
//! - **A Mac may ask before the clipboard is read.** From macOS 15.4 on the system knows a setting "Paste from Other
//!   Apps", and when it stands on "Ask" or "Deny" for Echo, this does not read: a question in the middle of typing
//!   would be worse than a lost clipboard. Then the text is pasted, stays on the clipboard, and the answer is
//!   [`Lost::NotAllowed`]. See `Clipboard` in [`crate::permission`].
//! - **Clipboard managers are told to look away.** On a Mac the text is marked as passing (`TransientType` of
//!   nspasteboard.org), and what is put back as not copied by the user. On Windows both are kept out of the
//!   clipboard history and the cloud.
//!
//! # Only onto the clipboard
//!
//! [`copy`] leaves the text there and presses nothing, for the user to paste. It needs no permission, so it is
//! what is left when typing is not allowed. What the clipboard had before is gone, as after any copy, and a
//! clipboard manager keeps the text like anything else that the user has copied.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;

use crate::permission::{self, Denied, Permission, State};
use crate::system;

/// How the text gets into the program in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// As keys that carry the letters.
    Keys { line_break: LineBreak },
    /// Through the clipboard, with the keys for "paste".
    Paste,
}

/// The key that stands for a line break in a typed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineBreak {
    /// What a keyboard has. A chat sends the message with it.
    Enter,
    /// A new line in most chats, and in most editors as well.
    ShiftEnter,
}

/// How much time the program in front is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pace {
    /// A rest after every piece of a typed text.
    pub between_keys: Duration,
    /// From the text on the clipboard to the keys for "paste": whoever watches the clipboard has looked by then.
    pub before_paste: Duration,
    /// From those keys to the earlier clipboard coming back.
    pub after_paste: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            between_keys: Duration::from_millis(10),
            before_paste: Duration::from_millis(100),
            after_paste: Duration::from_millis(400),
        }
    }
}

/// What became of the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    /// It was not used: the text was typed as keys, or there was no text.
    Untouched,
    /// It has again what it had. The head of this file says how much of it that is on each system.
    Restored,
    /// It was empty before and is empty again.
    Empty,
    /// Somebody put something newer on it while the program in front was pasting. That was left alone.
    Newer,
    /// The pasted text is still on it, and what it had before is gone.
    Lost(Lost),
}

/// Why the clipboard did not get its earlier content back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// The system asks the user before Echo may read the clipboard, or forbids it, so it was not read.
    NotAllowed,
    /// It held something that could not be read or could not be put back.
    Unreadable,
}

/// Puts a text into the program in front, at the usual [`Pace`].
pub fn insert(text: &str, way: Way) -> Result<Clipboard> {
    insert_paced(text, way, &Pace::default())
}

/// Puts a text into the program in front. An empty text does nothing.
pub fn insert_paced(text: &str, way: Way, pace: &Pace) -> Result<Clipboard> {
    if text.is_empty() {
        return Ok(Clipboard::Untouched);
    }
    if permission::state(Permission::Typing) != State::Allowed {
        return Err(Denied(Permission::Typing).into());
    }
    let _typing = Typing::begin();
    match way {
        Way::Keys { line_break } => {
            system::type_out(&strokes(text, system::UNITS_AT_ONCE), line_break, pace.between_keys)?;
            Ok(Clipboard::Untouched)
        }
        Way::Paste => system::paste(text, pace),
    }
}

/// Leaves a text on the clipboard and presses nothing. An empty text leaves the clipboard as it is.
///
/// On a Mac this goes through the main thread, like every other touch of the clipboard: see the head of this file.
pub fn copy(text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    system::copy(text)
}

/// Set while Echo presses keys itself, so that whoever listens for gestures can tell them from the user's.
static TYPING: AtomicBool = AtomicBool::new(false);
/// One text at a time. Two that were put in at once would arrive as one, with their pieces in turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Lives for as long as one text is being put in. The next one waits for it.
struct Typing(#[expect(dead_code, reason = "keeps the next text waiting")] MutexGuard<'static, ()>);

impl Typing {
    fn begin() -> Self {
        let alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        TYPING.store(true, Ordering::Relaxed);
        Self(alone)
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        TYPING.store(false, Ordering::Relaxed);
    }
}

/// Whether Echo is pressing keys right now. A Mac names the program behind every key. Windows only says that a key
/// was made up, so this tells whose it is.
#[cfg(any(windows, test))]
pub(crate) fn is_typing() -> bool {
    TYPING.load(Ordering::Relaxed)
}

/// What is pressed for a part of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stroke {
    /// Letters, in units of UTF-16. As many as go at once, and only whole letters.
    Text(Vec<u16>),
    LineBreak,
}

/// A text as the strokes that type it. `at_once` is the number of UTF-16 units that the system takes in one go.
pub(crate) fn strokes(text: &str, at_once: usize) -> Vec<Stroke> {
    // A letter of two units has to fit.
    let at_once = at_once.max(2);
    let mut strokes = Vec::new();
    let mut piece: Vec<u16> = Vec::new();
    // The letter that is being put together: a sign with everything that hangs on to it.
    let mut letter: Vec<char> = Vec::new();
    let mut signs = text.chars().peekable();
    while let Some(sign) = signs.next() {
        let is_break = match sign {
            // Windows ends a line with two signs, and that is one break.
            '\r' => {
                signs.next_if_eq(&'\n');
                true
            }
            '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' => true,
            _ => false,
        };
        if is_break {
            close(&mut letter, &mut piece, &mut strokes, at_once);
            if !piece.is_empty() {
                strokes.push(Stroke::Text(std::mem::take(&mut piece)));
            }
            strokes.push(Stroke::LineBreak);
            continue;
        }
        let sign = if sign == '\t' { ' ' } else { sign };
        if sign.is_control() {
            continue;
        }
        if !belongs(sign, &letter) {
            close(&mut letter, &mut piece, &mut strokes, at_once);
        }
        letter.push(sign);
    }
    close(&mut letter, &mut piece, &mut strokes, at_once);
    if !piece.is_empty() {
        strokes.push(Stroke::Text(piece));
    }
    strokes
}

/// Puts a finished letter into the piece that is being filled, and begins a new piece when it does not fit.
fn close(letter: &mut Vec<char>, piece: &mut Vec<u16>, strokes: &mut Vec<Stroke>, at_once: usize) {
    let units: usize = letter.iter().map(|sign| sign.len_utf16()).sum();
    if piece.len() + units > at_once && !piece.is_empty() {
        strokes.push(Stroke::Text(std::mem::take(piece)));
    }
    for sign in letter.drain(..) {
        // Only a letter that is longer than a whole piece is ever cut, and then between two signs.
        if piece.len() + sign.len_utf16() > at_once {
            strokes.push(Stroke::Text(std::mem::take(piece)));
        }
        piece.extend(sign.encode_utf16(&mut [0; 2]).iter());
    }
}

/// Whether a sign hangs on to the letter before it, so that the two should reach a program together. These are the
/// plain cases, without the tables of Unicode: accents, the selectors and skin tones of emoji, whatever follows a
/// joiner, and the second half of a flag. A script that builds its letters in other ways may be cut between two
/// signs, which loses nothing: the signs still arrive in their order.
fn belongs(sign: char, letter: &[char]) -> bool {
    const JOINER: char = '\u{200D}';
    let Some(last) = letter.last() else { return false };
    let is_flag_half = |sign: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&sign);
    if is_flag_half(sign) {
        // Flags are pairs. A third half begins the next flag.
        return letter.len() == 1 && is_flag_half(*last);
    }
    *last == JOINER
        || matches!(sign,
            JOINER
            | '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{1F3FB}'..='\u{1F3FF}'
            | '\u{E0020}'..='\u{E007F}'
            | '\u{E0100}'..='\u{E01EF}')
}

/// What Windows gets back after a paste. Its clipboard is read through a crate that knows four kinds of content,
/// and writes one of them at a time.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Plain text.
    Text,
    /// Formatted text as HTML, together with its plain text.
    Html,
    Files,
    Picture,
    /// Something that none of the four is.
    Nothing,
}

/// Which kind is put back when a program has offered several. Text comes first, because a program that copies
/// cells or a paragraph adds a picture of them that nobody misses. A picture from a browser comes with HTML that
/// only names its address, and no text: then the picture is the content.
#[cfg(any(windows, test))]
pub(crate) fn kept(has_text: bool, has_html: bool, has_files: bool, has_picture: bool) -> Kept {
    match (has_text, has_html, has_files, has_picture) {
        (true, true, ..) => Kept::Html,
        (true, false, ..) => Kept::Text,
        (false, _, true, _) => Kept::Files,
        (false, _, false, true) => Kept::Picture,
        (false, true, false, false) => Kept::Html,
        (false, false, false, false) => Kept::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces of a text as text, and `None` for a line break.
    fn typed(text: &str, at_once: usize) -> Vec<Option<String>> {
        let read = |stroke: &Stroke| match stroke {
            Stroke::Text(units) => Some(String::from_utf16(units).expect("a piece ends inside a letter")),
            Stroke::LineBreak => None,
        };
        strokes(text, at_once).iter().map(read).collect()
    }

    fn pieces(text: &str, at_once: usize) -> Vec<String> {
        typed(text, at_once).into_iter().map(|piece| piece.expect("no line break in this text")).collect()
    }

    const GRIN: char = '\u{1F600}';
    const ACCENT: char = '\u{301}';

    #[test]
    fn a_short_text_in_any_language_is_one_piece() {
        for text in ["Привет, мир!", "Grüße aus Köln", "Ça va très bien", "日本語のテキスト"] {
            assert_eq!(pieces(text, 20), [text]);
        }
        assert_eq!(pieces(&format!("ok {GRIN}"), 20), [format!("ok {GRIN}")]);
        assert!(strokes("", 20).is_empty(), "nothing is typed for no text");
    }

    #[test]
    fn a_long_text_goes_in_pieces_that_a_system_takes_and_nothing_is_lost_on_the_way() {
        let sentence = "Договорились: созвон в четверг в 15:00, а макеты Вика пришлёт до среды. ";
        let text = sentence.repeat(7);
        for at_once in [2, 3, 7, 19, 20, 64, 1_000] {
            let pieces = pieces(&text, at_once);
            assert_eq!(pieces.concat(), text, "in pieces of {at_once}");
            assert!(pieces.iter().all(|piece| piece.encode_utf16().count() <= at_once));
            // No piece is shorter than it has to be, apart from the last one.
            let full = pieces.iter().filter(|piece| piece.encode_utf16().count() == at_once).count();
            assert_eq!(full, text.encode_utf16().count() / at_once, "in pieces of {at_once}");
        }
        assert_eq!(pieces("abcdefg", 3), ["abc", "def", "g"]);
    }

    #[test]
    fn a_letter_made_of_two_units_is_never_cut_in_half() {
        // Ninety emoji, each of them two units of UTF-16. In pieces of 20 the cut falls between two of them. In
        // pieces of 19 or 3 it would fall inside one.
        let text: String = std::iter::repeat_n(GRIN, 90).collect();
        for (at_once, in_a_piece) in [(20, 10), (19, 9), (3, 1), (2, 1)] {
            let pieces = pieces(&text, at_once);
            assert_eq!(pieces.concat(), text);
            assert!(pieces.iter().all(|piece| piece.chars().count() == in_a_piece), "in pieces of {at_once}");
        }
        // Letters of one unit before it move the place of the cut, and the emoji goes to the next piece whole.
        assert_eq!(pieces(&format!("abc{GRIN}d"), 4), ["abc".to_owned(), format!("{GRIN}d")]);
        // Even a system that took a single unit at a time would get the two together.
        assert_eq!(pieces(&format!("a{GRIN}"), 1), ["a".to_owned(), GRIN.to_string()]);
    }

    #[test]
    fn an_accent_a_skin_tone_and_a_joined_emoji_stay_with_the_letter_they_belong_to() {
        // "e" with an accent of its own, as a text that was taken apart writes "é". It would be units 20 and 21.
        let text = format!("{}e{ACCENT}", "a".repeat(19));
        assert_eq!(pieces(&text, 20), ["a".repeat(19), format!("e{ACCENT}")]);
        // A Russian word with a stress mark, cut in the worst place.
        assert_eq!(pieces("замо\u{301}к", 4), ["зам", "о\u{301}к"]);
        // A thumb with a skin tone, a family of three joined into one sign, a flag of two halves, and a digit in a
        // key cap: each is one letter to whoever reads it.
        let thumb = "\u{1F44D}\u{1F3FD}";
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let flag = "\u{1F1F7}\u{1F1FA}";
        let key_cap = "1\u{FE0F}\u{20E3}";
        for letter in [thumb, family, flag, key_cap] {
            // A piece has room for the letter and one sign more. After one "a" the letter just fits. After more,
            // the end of the piece would fall inside it, at every place there is.
            let at_once = letter.encode_utf16().count() + 1;
            assert_eq!(pieces(&format!("a{letter}!"), at_once), [format!("a{letter}"), "!".to_owned()]);
            for before in 2..=at_once {
                let text = format!("{}{letter}!", "a".repeat(before));
                assert_eq!(pieces(&text, at_once), ["a".repeat(before), format!("{letter}!")], "{letter:?}");
            }
        }
        // Flags side by side are letters of their own, and the cut may fall between them but not inside one.
        assert_eq!(pieces(&format!("{flag}{flag}{flag}"), 9), [format!("{flag}{flag}"), flag.to_owned()]);
        assert_eq!(pieces(&format!("{flag}{flag}{flag}"), 6), [flag, flag, flag]);
    }

    #[test]
    fn a_letter_that_is_longer_than_a_whole_piece_is_cut_between_its_signs_and_arrives_complete() {
        // One "a" with forty accents on it.
        let letter = format!("a{}", ACCENT.to_string().repeat(40));
        let text = format!("x{letter}y{GRIN}");
        let cut = pieces(&text, 20);
        assert_eq!(cut.concat(), text);
        assert_eq!(cut.iter().map(|piece| piece.encode_utf16().count()).collect::<Vec<_>>(), [1, 20, 20, 4]);
        // A family that is larger than a piece is cut between its members, never inside one.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        let cut = pieces(family, 5);
        assert_eq!(cut.concat(), family);
        assert!(cut.iter().all(|piece| piece.encode_utf16().count() <= 5), "{cut:?}");
    }

    #[test]
    fn a_line_break_is_a_key_of_its_own_however_the_text_writes_it() {
        let line = |text: &str| Some(text.to_owned());
        assert_eq!(typed("Первая строка\nВторая", 20), [line("Первая строка"), None, line("Вторая")]);
        // Windows writes two signs for one break, old Macs wrote the first one alone, and Unicode has three more.
        for written in ["\r\n", "\r", "\u{85}", "\u{2028}", "\u{2029}"] {
            assert_eq!(typed(&format!("a{written}b"), 20), [line("a"), None, line("b")], "{written:?}");
        }
        // Empty lines and breaks at both ends are kept as they are.
        assert_eq!(typed("\n\na\n\nb\n", 20), [None, None, line("a"), None, None, line("b"), None]);
        assert_eq!(typed("\r\n\r\n", 20), [None, None]);
        assert_eq!(typed("a\n\rb", 20), [line("a"), None, None, line("b")], "two breaks, not one of Windows");
        // A break does not travel inside a piece, however much room the piece has left.
        assert_eq!(typed("ab\ncd", 3), [line("ab"), None, line("cd")]);
    }

    #[test]
    fn a_tab_becomes_a_space_and_other_control_signs_are_left_out() {
        assert_eq!(pieces("a\tb", 20), ["a b"]);
        assert_eq!(pieces("a\u{0}b\u{7}c\u{1b}[0m\u{7f}d\u{9b}", 20), ["abc[0md"]);
        assert!(strokes("\u{0}\u{8}", 20).is_empty());
        // A sign that is left out does not part an accent from its letter.
        assert_eq!(pieces(&format!("e\u{8}{ACCENT}!"), 2), [format!("e{ACCENT}"), "!".to_owned()]);
        // A space of any other kind is a letter like any other.
        assert_eq!(pieces("a\u{a0}b\u{202f}c", 20), ["a\u{a0}b\u{202f}c"]);
    }

    #[test]
    fn of_what_windows_offers_text_is_put_back_before_a_picture_of_it_and_files_before_their_icon() {
        // A paragraph from a browser or cells from a spreadsheet: text, its formatting, and a picture of it.
        assert_eq!(kept(true, true, false, true), Kept::Html);
        assert_eq!(kept(true, false, false, false), Kept::Text);
        // Files from the Explorer, which some programs accompany with their names as text.
        assert_eq!(kept(false, false, true, false), Kept::Files);
        assert_eq!(kept(false, false, true, true), Kept::Files);
        assert_eq!(kept(true, false, true, false), Kept::Text);
        // A screenshot, and a picture from a browser with the HTML that names its address.
        assert_eq!(kept(false, false, false, true), Kept::Picture);
        assert_eq!(kept(false, true, false, true), Kept::Picture);
        assert_eq!(kept(false, true, false, false), Kept::Html);
        // Something of a program's own kind and nothing else.
        assert_eq!(kept(false, false, false, false), Kept::Nothing);
    }

    #[test]
    fn while_echo_types_whoever_listens_for_gestures_can_tell_and_the_next_text_waits() {
        assert!(!is_typing());
        let typing = Typing::begin();
        assert!(is_typing());
        // A second text cannot begin, so its keys never fall between the keys of the first.
        assert!(ONE_AT_A_TIME.try_lock().is_err());
        drop(typing);
        assert!(!is_typing());
        assert!(ONE_AT_A_TIME.try_lock().is_ok());
    }

    #[test]
    fn the_usual_pace_types_a_thousand_letters_in_about_half_a_second_and_pastes_in_half_a_second() {
        let pace = Pace::default();
        assert_eq!(pace.before_paste + pace.after_paste, Duration::from_millis(500));
        // A thousand letters of one unit each, in pieces of a Mac's key, which are the smaller ones.
        let rests = strokes(&"a".repeat(1_000), 20).len() as u32;
        assert_eq!(pace.between_keys * rests, Duration::from_millis(500));
    }
}
