//! Speech to text with whisper.cpp, run as a separate program so that a crash in the model cannot take Echo down.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::model::{Segment, Speaker, new_id};
use crate::tools::{Tools, add_input, command};

/// Lets the interface stop a running job.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// A Whisper language code. `None` detects the language.
    pub language: Option<String>,
    pub use_gpu: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// From 0 to 1.
    Fraction(f32),
    Language(String),
    /// Text that has just been recognized, before the final clean-up.
    Segments(Vec<Segment>),
    /// Everything so far was in vain, and the work begins again.
    Restarted,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    pub segments: Vec<Segment>,
    /// The English name of the language, as the Electron app stores it.
    pub language: Option<String>,
    /// Seconds of audio.
    pub audio_duration: f64,
}

/// The format Whisper works with: 16 kHz, one channel, 16 bits.
const WHISPER_RATE: u32 = 16_000;

/// Extracts the sound of any media file into the format Whisper needs.
pub fn to_wav(tools: &Tools, input: &Path, output: &Path, cancel: &Cancel) -> Result<()> {
    let ffmpeg = tools.ffmpeg.as_deref().context("ffmpeg is not installed")?;
    let mut run = command(ffmpeg);
    run.args(["-v", "error", "-nostdin", "-y"]);
    add_input(&mut run, input);
    run.args(["-vn", "-ac", "1", "-ar", &WHISPER_RATE.to_string(), "-c:a", "pcm_s16le"]).arg(output);
    run_to_end(run, cancel, |_| {}).with_context(|| format!("cannot read the sound of {}", input.display()))
}

/// Recognizes a WAV file made by [`to_wav`].
pub fn transcribe(
    tools: &Tools,
    wav: &Path,
    options: &Options,
    cancel: &Cancel,
    mut on_progress: impl FnMut(Progress),
) -> Result<Transcript> {
    let whisper = tools.whisper.as_deref().context("whisper-cli is not installed")?;
    let model = tools.model.as_deref().context("the Whisper model is not downloaded")?;
    let audio_duration = wav_seconds(wav)?;
    if is_silent(wav)? {
        // Whisper invents phrases when there is nothing to hear.
        return Ok(Transcript { audio_duration, ..Transcript::default() });
    }

    let output = wav.with_extension("whisper");
    let recognize = |use_gpu: bool, on_progress: &mut dyn FnMut(Progress)| {
        let mut run = command(whisper);
        run.arg("-m").arg(model).arg("-f").arg(wav).arg("-of").arg(&output);
        run.args(["-oj", "-pp", "-ml", "80", "-sow", "-mc", "64", "-et", "2.2"]);
        run.args(["-t", &threads().to_string(), "-l", options.language.as_deref().unwrap_or("auto")]);
        if !use_gpu {
            run.arg("-ng");
        }
        if let Some(vad) = &tools.vad {
            // Only long pauses are cut out, with half a second to spare on both sides. Cutting closer to the words made
            // "Мне важно" (it matters to me) come out as "Не важно" (it does not matter).
            run.args(["--vad", "-vp", "500", "-vsd", "1500", "-vm"]).arg(vad);
        }
        if let Some(dir) = whisper.parent() {
            // The shaders and libraries of a downloaded build sit next to the program.
            run.current_dir(dir);
        }
        let mut language = None;
        run_to_end(run, cancel, |line| {
            if let Some(code) = parse_language(line) {
                language = Some(language_name(code));
                on_progress(Progress::Language(language_name(code)));
            }
            if let Some(fraction) = parse_progress(line) {
                on_progress(Progress::Fraction(fraction));
            }
            if let Some(segment) = parse_live_segment(line) {
                on_progress(Progress::Segments(vec![segment]));
            }
        })
        .map(|()| language)
    };
    let mut result = recognize(options.use_gpu, &mut on_progress);
    if let Err(error) = &result
        && options.use_gpu
        && !error.is::<Cancelled>()
    {
        // Graphics drivers fail in many ways. The processor is slower, but it can always do the work.
        log::warn!("Whisper failed with the graphics card and starts over without it: {error:#}");
        on_progress(Progress::Restarted);
        result = recognize(false, &mut on_progress);
    }
    let language = result.context("Whisper could not process this recording")?;

    let json = PathBuf::from(format!("{}.json", output.display()));
    let bytes = std::fs::read(&json).context("Whisper produced no result")?;
    let _ = std::fs::remove_file(&json);
    // Whisper may cut a character in half at a segment border, which is not valid UTF-8.
    let result: WhisperOutput = serde_json::from_str(&String::from_utf8_lossy(&bytes))?;
    let language = result.result.language.as_deref().map(language_name).or(language);
    let segments = result
        .transcription
        .into_iter()
        .map(|line| Segment {
            id: new_id(),
            start_time: line.offsets.from as f64 / 1000.0,
            end_time: line.offsets.to as f64 / 1000.0,
            text: clean_text(&line.text),
            speaker: None,
        })
        .filter(|s| !s.text.is_empty() && !is_hallucination(&s.text))
        .collect();
    Ok(Transcript { segments, language, audio_duration })
}

/// Runs a program, passing on every line it prints. Fails with the last lines of its error output, and leaves more of
/// them in the log.
pub(crate) fn run_to_end(mut run: Command, cancel: &Cancel, mut on_line: impl FnMut(&str)) -> Result<()> {
    const LINES_IN_LOG: usize = 60;
    const LINES_IN_ERROR: usize = 5;
    let program = run.get_program().to_owned();
    let mut child = run.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (sender, lines) = mpsc::channel();
    // Both pipes are drained at once, or the program would stop when one of them fills up.
    let read = |pipe: Option<Box<dyn Read + Send>>, is_error: bool| {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let Some(pipe) = pipe else { return };
            let mut reader = BufReader::new(pipe);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                if sender.send((is_error, text)).is_err() {
                    return;
                }
                line.clear();
            }
        });
    };
    read(child.stdout.take().map(|p| Box::new(p) as _), false);
    read(child.stderr.take().map(|p| Box::new(p) as _), true);
    drop(sender);

    let mut errors: VecDeque<String> = VecDeque::new();
    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Cancelled.into());
        }
        match lines.recv_timeout(Duration::from_millis(100)) {
            Ok((is_error, line)) => {
                on_line(&line);
                if is_error && !line.is_empty() {
                    errors.push_back(line);
                    if errors.len() > LINES_IN_LOG {
                        errors.pop_front();
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait()?;
    if !status.success() {
        let errors = errors.make_contiguous();
        log::error!("{}: {status}\n{}", program.display(), errors.join("\n"));
        let last = &errors[errors.len().saturating_sub(LINES_IN_ERROR)..];
        bail!("{status}\n{}", last.join("\n"));
    }
    Ok(())
}

/// Leaves a couple of cores free, so the Mac stays usable during a long transcription.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().saturating_sub(2)).clamp(2, 8)
}

#[derive(Deserialize)]
struct WhisperOutput {
    #[serde(default)]
    transcription: Vec<WhisperLine>,
    #[serde(default)]
    result: WhisperResult,
}

#[derive(Default, Deserialize)]
struct WhisperResult {
    language: Option<String>,
}

#[derive(Deserialize)]
struct WhisperLine {
    offsets: Offsets,
    text: String,
}

/// Milliseconds.
#[derive(Deserialize)]
struct Offsets {
    from: i64,
    to: i64,
}

/// `whisper_print_progress_callback: progress =  35%`
fn parse_progress(line: &str) -> Option<f32> {
    let (_, value) = line.split_once("progress =")?;
    let percent: f32 = value.trim().strip_suffix('%')?.trim().parse().ok()?;
    Some((percent / 100.0).clamp(0.0, 1.0))
}

/// `whisper_full_with_state: auto-detected language: ru (p = 0.99)`
fn parse_language(line: &str) -> Option<&str> {
    let (_, value) = line.split_once("auto-detected language:")?;
    value.split_whitespace().next()
}

/// `[00:00:01.200 --> 00:00:04.000]  text`
fn parse_live_segment(line: &str) -> Option<Segment> {
    let (times, text) = line.strip_prefix('[')?.split_once(']')?;
    let (start, end) = times.split_once("-->")?;
    let text = clean_text(text);
    (text.chars().count() > 3 && !is_hallucination(&text)).then_some(Segment {
        id: new_id(),
        start_time: parse_clock(start)?,
        end_time: parse_clock(end)?,
        text,
        speaker: None,
    })
}

fn parse_clock(clock: &str) -> Option<f64> {
    clock.trim().split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok()?))
}

/// Drops Whisper's service tokens such as `<|ru|>` and folds spaces.
pub(crate) fn clean_text(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<|") {
        clean.push_str(&rest[..start]);
        rest = match rest[start..].find("|>") {
            Some(end) => &rest[start + end + 2..],
            None => &rest[start + 2..],
        };
    }
    clean.push_str(rest);
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whisper fills silence with one phrase over and over ("Okay. Okay. Okay.") or with credits from the subtitles it
/// was trained on.
pub(crate) fn is_hallucination(text: &str) -> bool {
    const CREDITS: [&str; 6] = [
        "редактор субтитров",
        "спасибо за субтитры",
        "субтитры сделал",
        "субтитры создавал",
        "субтитры подогнал",
        "субтитры добавил",
    ];
    let words: Vec<String> = words(text);
    let start = words.iter().take(3).cloned().collect::<Vec<_>>().join(" ");
    if CREDITS.iter().any(|credit| start.starts_with(credit)) {
        return true;
    }
    if words.is_empty() {
        return !text.chars().any(char::is_alphanumeric);
    }
    let mut unique = words.clone();
    unique.sort();
    unique.dedup();
    if unique.len() <= 2 && words.len() >= 6 {
        return true;
    }
    const PHRASES: [&[&str]; 6] =
        [&["okay"], &["thank", "you"], &["thanks", "for", "watching"], &["bye"], &["you"], &["the", "end"]];
    words.len() >= 4
        && PHRASES.iter().any(|phrase| {
            words.len().is_multiple_of(phrase.len()) && words.chunks(phrase.len()).all(|c| c.iter().eq(phrase.iter()))
        })
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Joins the two tracks of a call into one conversation.
pub fn merge_tracks(me: Vec<Segment>, others: Vec<Segment>) -> Vec<Segment> {
    let mut me = me;
    me.retain(|segment| !is_bleed(segment, &others));
    let label =
        |segments: Vec<Segment>, speaker| segments.into_iter().map(move |s| Segment { speaker: Some(speaker), ..s });
    let mut merged: Vec<Segment> = label(me, Speaker::Me).chain(label(others, Speaker::Others)).collect();
    merged.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));
    merged
}

/// Without headphones the microphone also hears the call, and the same words arrive on both tracks.
pub(crate) fn is_bleed(mine: &Segment, others: &[Segment]) -> bool {
    /// How far the two copies of one phrase may be apart, in seconds.
    const SLACK: f64 = 1.5;
    let words_mine = words(&mine.text);
    // "Yes" and "okay" said at the same moment by both sides are a normal conversation.
    if words_mine.len() < 4 {
        return false;
    }
    let mut nearby: Vec<String> = others
        .iter()
        .filter(|o| o.start_time < mine.end_time + SLACK && o.end_time > mine.start_time - SLACK)
        .flat_map(|o| words(&o.text))
        .collect();
    let heard = words_mine
        .iter()
        .filter(|word| match nearby.iter().position(|other| other == *word) {
            Some(found) => {
                nearby.swap_remove(found);
                true
            }
            None => false,
        })
        .count();
    heard as f64 >= words_mine.len() as f64 * 0.75
}

/// The length of a 16-bit mono WAV made by [`to_wav`].
fn wav_seconds(wav: &Path) -> Result<f64> {
    let mut file = std::fs::File::open(wav)?;
    let bytes = file.metadata()?.len().saturating_sub(sound_start(&mut file));
    Ok(bytes as f64 / f64::from(WHISPER_RATE * 2))
}

/// The shortest beginning a WAV file can have.
const WAV_HEADER: u64 = 44;

/// Where the sound begins. ffmpeg writes its own name between the format and the sound, so that is not always right
/// behind the shortest beginning. Whatever is not laid out like a WAV file is taken to have just that.
fn sound_start(file: &mut (impl Read + Seek)) -> u64 {
    let mut find = || -> std::io::Result<u64> {
        let mut start = [0u8; 12];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut start)?;
        if &start[..4] != b"RIFF" || &start[8..] != b"WAVE" {
            return Ok(WAV_HEADER);
        }
        // Every part says what it is and how long it is. ffmpeg writes three of them.
        for _ in 0..16 {
            let mut part = [0u8; 8];
            file.read_exact(&mut part)?;
            if &part[..4] == b"data" {
                return file.stream_position();
            }
            let length = u32::from_le_bytes([part[4], part[5], part[6], part[7]]);
            file.seek(SeekFrom::Current(i64::from(length) + i64::from(length % 2)))?;
        }
        Ok(WAV_HEADER)
    };
    find().unwrap_or(WAV_HEADER)
}

/// `true` when nothing in the file is louder than a quiet room.
fn is_silent(wav: &Path) -> Result<bool> {
    /// About -50 dB of full scale.
    const QUIET: f64 = 100.0;
    let mut file = std::fs::File::open(wav)?;
    let start = sound_start(&mut file);
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::with_capacity(1 << 16, file);
    // A tenth of a second at a time: a single click must not count as sound.
    let mut window = vec![0u8; (WHISPER_RATE / 10 * 2) as usize];
    let mut loud_windows = 0;
    while reader.read_exact(&mut window).is_ok() {
        let energy: f64 =
            window.as_chunks::<2>().0.iter().map(|s| f64::from(i16::from_le_bytes(*s)).powi(2)).sum::<f64>();
        if (energy / (window.len() / 2) as f64).sqrt() > QUIET {
            loud_windows += 1;
            if loud_windows >= 3 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whisper's language codes and the English names Echo shows. Codes missing here are shown as they are.
#[rustfmt::skip]
const LANGUAGES: [(&str, &str); 42] = [
    ("ar", "Arabic"), ("be", "Belarusian"), ("bg", "Bulgarian"), ("bn", "Bengali"), ("ca", "Catalan"),
    ("cs", "Czech"), ("da", "Danish"), ("de", "German"), ("el", "Greek"), ("en", "English"), ("es", "Spanish"),
    ("et", "Estonian"), ("fa", "Persian"), ("fi", "Finnish"), ("fr", "French"), ("he", "Hebrew"), ("hi", "Hindi"),
    ("hr", "Croatian"), ("hu", "Hungarian"), ("hy", "Armenian"), ("id", "Indonesian"), ("it", "Italian"),
    ("ja", "Japanese"), ("ka", "Georgian"), ("kk", "Kazakh"), ("ko", "Korean"), ("lt", "Lithuanian"),
    ("lv", "Latvian"), ("nl", "Dutch"), ("no", "Norwegian"), ("pl", "Polish"), ("pt", "Portuguese"),
    ("ro", "Romanian"), ("ru", "Russian"), ("sk", "Slovak"), ("sl", "Slovenian"), ("sr", "Serbian"),
    ("sv", "Swedish"), ("tr", "Turkish"), ("uk", "Ukrainian"), ("vi", "Vietnamese"), ("zh", "Chinese"),
];

pub fn language_name(code: &str) -> String {
    let code = code.to_lowercase();
    LANGUAGES.iter().find(|(c, _)| *c == code).map_or(code, |(_, name)| (*name).to_owned())
}

/// Seconds left, judged by the speed so far. `None` until there is enough to judge by.
pub fn eta(started: Instant, fraction: f32) -> Option<u64> {
    let fraction = f64::from(fraction);
    (fraction > 0.01).then(|| (started.elapsed().as_secs_f64() * (1.0 - fraction) / fraction).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: f64, end: f64, text: &str) -> Segment {
        Segment { id: new_id(), start_time: start, end_time: end, text: text.into(), speaker: None }
    }

    #[test]
    fn reads_what_whisper_prints() {
        assert_eq!(parse_progress("whisper_print_progress_callback: progress =  35%"), Some(0.35));
        assert_eq!(parse_progress("loading model"), None);
        assert_eq!(parse_language("whisper_full: auto-detected language: ru (p = 0.998)"), Some("ru"));
        let segment = parse_live_segment("[00:01:02.500 --> 01:00:00.000]   Привет, это проверка.").unwrap();
        assert_eq!((segment.start_time, segment.end_time), (62.5, 3600.0));
        assert_eq!(segment.text, "Привет, это проверка.");
        assert!(parse_live_segment("[BLANK]").is_none());
    }

    #[test]
    fn cleans_text_and_drops_invented_phrases() {
        assert_eq!(clean_text(" <|ru|>  Привет   мир<|endoftext|>"), "Привет мир");
        assert!(is_hallucination("Okay. Okay. Okay. Okay."));
        assert!(is_hallucination("Thank you. Thank you."));
        assert!(is_hallucination("да да да да да да"));
        assert!(is_hallucination("..."));
        assert!(is_hallucination("Спасибо за субтитры Алексею Дубровскому!"));
        assert!(is_hallucination("Редактор субтитров А.Семкин Корректор А.Егорова"));
        assert!(!is_hallucination("Субтитры нужны к четвергу."));
        assert!(!is_hallucination("Okay, let us start."));
        assert!(!is_hallucination("Да, да, согласен."));
    }

    #[test]
    fn merging_labels_speakers_and_keeps_the_order_of_the_talk() {
        let merged = merge_tracks(
            vec![at(4.0, 6.0, "Я подготовил два варианта макета")],
            vec![at(0.0, 3.0, "Всем привет, давайте начнём"), at(7.0, 9.0, "Отлично, показывай")],
        );
        let order: Vec<_> = merged.iter().map(|s| s.speaker.unwrap()).collect();
        assert_eq!(order, [Speaker::Others, Speaker::Me, Speaker::Others]);
    }

    #[test]
    fn a_phrase_heard_through_the_speakers_is_not_repeated() {
        let others = vec![at(10.0, 14.0, "Мне важно, чтобы это не замедлило загрузку страницы.")];
        let bleed = at(10.4, 14.2, "мне важно чтобы это не замедлило загрузку");
        let reply = at(10.5, 12.0, "Это не проблема, картинки грузятся по одной");
        let short = at(11.0, 11.5, "Это важно");
        let merged = merge_tracks(vec![bleed, reply.clone(), short.clone()], others);
        let mine: Vec<_> = merged.iter().filter(|s| s.speaker == Some(Speaker::Me)).map(|s| &s.text).collect();
        assert_eq!(mine, [&reply.text, &short.text]);
    }

    /// Runs a stand-in for whisper-cli on a loud second of sound. Files next to the program steer it: see
    /// `crates/echo-stand-in/src/whisper_cli.rs`.
    fn transcribe_with(steering: &[(&str, &[u8])]) -> (Result<Transcript>, Vec<Progress>) {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, content: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            path
        };
        for (name, content) in steering {
            file(name, content);
        }
        let whisper = echo_stand_in::place(dir.path(), "whisper-cli");
        let tools = Tools { whisper: Some(whisper), model: Some(file("model", b"")), ..Tools::default() };
        let wav = file("track.wav", &[0x20; WAV_HEADER as usize + 2 * WHISPER_RATE as usize]);
        let mut progress = Vec::new();
        let options = Options { use_gpu: true, ..Options::default() };
        let result = transcribe(&tools, &wav, &options, &Cancel::default(), |step| progress.push(step));
        (result, progress)
    }

    #[test]
    fn without_a_working_graphics_card_the_processor_does_it() {
        let (transcript, progress) = transcribe_with(&[("no-graphics", b"")]);
        let transcript = transcript.unwrap();
        assert_eq!(
            (transcript.segments[0].text.as_str(), transcript.language.as_deref()),
            ("Точный текст", Some("Russian"))
        );
        // The half that the graphics card managed is taken back before anything new arrives.
        let [Progress::Segments(half), Progress::Restarted, again @ ..] = &progress[..] else { panic!("{progress:?}") };
        assert_eq!(half[0].text, "Половина");
        assert!(again.iter().any(|step| matches!(step, Progress::Segments(whole) if whole[0].text == "Точный текст")));
    }

    #[test]
    fn an_error_tells_how_the_program_ended() {
        let (transcript, _) = transcribe_with(&[("whisper-fails", b"")]);
        let error = format!("{:#}", transcript.unwrap_err());
        // A Mac calls the number a status, Windows a code.
        let (start, end) = ("Whisper could not process this recording: exit ", ": 7\n96\n97\n98\n99\n100");
        assert!(error.starts_with(start) && error.ends_with(end), "{error:?}");
    }

    #[test]
    fn what_whisper_leaves_behind_is_read_with_care() {
        // The real program cuts a letter in half now and then, and adds its own signs to the words.
        let whole = r##"{"result": {"language": "uk"}, "transcription": [
            {"offsets": {"from": 1500, "to": 2250}, "text": " <|uk|> Добрий  день@"},
            {"offsets": {"from": 2250, "to": 3000}, "text": " Thank you. Thank you."},
            {"offsets": {"from": 3000, "to": 3500}, "text": "  "}]}"##;
        // The first half of a Cyrillic letter in the place of the `@`, and all of it on one line.
        let cut: Vec<u8> =
            whole.replace('\n', " ").bytes().map(|byte| if byte == b'@' { 0xd0 } else { byte }).collect();
        let (transcript, _) = transcribe_with(&[("whisper-says", &cut)]);
        let transcript = transcript.unwrap();
        let [phrase] = &transcript.segments[..] else { panic!("{:?}", transcript.segments) };
        assert_eq!((phrase.start_time, phrase.end_time), (1.5, 2.25));
        assert_eq!(phrase.text, "Добрий день\u{fffd}");
        assert_eq!(transcript.language.as_deref(), Some("Ukrainian"), "the file knows better than the first guess");
        assert_eq!(transcript.audio_duration, 1.0);

        // No file at all, and one that is not what Whisper writes.
        let (nothing, _) = transcribe_with(&[("no-result", b"")]);
        assert!(format!("{:#}", nothing.unwrap_err()).contains("Whisper produced no result"));
        let (rubbish, _) = transcribe_with(&[("whisper-says", b"Segmentation fault")]);
        assert!(rubbish.is_err());
        // An empty result is a recording without words.
        let (empty, _) = transcribe_with(&[("whisper-says", b"{}")]);
        assert_eq!(empty.unwrap().segments, []);
    }

    #[test]
    fn nothing_is_started_without_the_program_or_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("track.wav");
        std::fs::write(&wav, [0x20; 100]).unwrap();
        let run = |tools: &Tools| {
            let error = transcribe(tools, &wav, &Options::default(), &Cancel::default(), |_| {}).unwrap_err();
            format!("{error:#}")
        };
        let whisper = Some(echo_stand_in::place(dir.path(), "whisper-cli"));
        assert_eq!(run(&Tools::default()), "whisper-cli is not installed");
        assert_eq!(run(&Tools { whisper: whisper.clone(), ..Tools::default() }), "the Whisper model is not downloaded");
        let error = to_wav(&Tools::default(), &wav, &dir.path().join("out.wav"), &Cancel::default()).unwrap_err();
        assert_eq!(format!("{error:#}"), "ffmpeg is not installed");
        // A program that has been removed since it was found.
        let gone = Tools { whisper: Some(dir.path().join("gone")), model: Some(wav.clone()), ..Tools::default() };
        std::fs::write(&wav, [0x20; WAV_HEADER as usize + WHISPER_RATE as usize]).unwrap();
        assert!(run(&gone).contains("Whisper could not process this recording"));
        assert!(!dir.path().join("whisper-runs").exists());
    }

    #[test]
    fn a_program_is_ended_as_soon_as_its_work_is_not_wanted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("whisper-waits"), "").unwrap();
        let program = echo_stand_in::place(dir.path(), "whisper-cli");
        let run = || {
            let mut run = command(&program);
            run.args(["-of", "result"]).current_dir(dir.path());
            run
        };
        let cancel = Cancel::default();
        let started = Instant::now();
        let ended = std::thread::scope(|scope| {
            let work = scope.spawn(|| run_to_end(run(), &cancel, |_| {}));
            while !dir.path().join("whisper-runs").exists() {
                assert!(started.elapsed() < Duration::from_secs(60), "the program never began");
                std::thread::sleep(Duration::from_millis(5));
            }
            cancel.cancel();
            work.join().unwrap()
        });
        assert!(ended.unwrap_err().is::<Cancelled>());
        assert!(started.elapsed() < Duration::from_secs(30), "{:?}", started.elapsed());
        // Had it only been left alone, it would now come to its end and say so.
        std::fs::remove_file(dir.path().join("whisper-waits")).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!dir.path().join("whisper-ends").exists() && !dir.path().join("result.json").exists());

        // What nobody wants any more when it begins is ended at once, too.
        assert!(run_to_end(run(), &cancel, |_| {}).unwrap_err().is::<Cancelled>());
        // And a program that talks a lot on both of its outputs is heard to the end.
        std::fs::write(dir.path().join("whisper-fails"), "").unwrap();
        let mut lines = Vec::new();
        let error = run_to_end(run(), &Cancel::default(), |line| lines.push(line.to_owned())).unwrap_err();
        assert_eq!(lines.iter().filter(|line| !line.is_empty()).count(), 100, "{lines:?}");
        assert!(error.to_string().ends_with("\n96\n97\n98\n99\n100"), "{error}");
    }

    /// A WAV file as ffmpeg writes it: with its own name in it, so that the sound begins at byte 78.
    fn wav_of_ffmpeg(samples: &[i16]) -> Vec<u8> {
        let sound = samples.len() as u32 * 2;
        let mut file = Vec::new();
        file.extend(b"RIFF");
        file.extend((70 + sound).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16u32.to_le_bytes());
        file.extend([1, 0, 1, 0]);
        file.extend(WHISPER_RATE.to_le_bytes());
        file.extend((WHISPER_RATE * 2).to_le_bytes());
        file.extend([2, 0, 16, 0]);
        file.extend(b"LIST\x1a\0\0\0INFOISFT\x0d\0\0\0Lavf60.3.100\0\0data");
        file.extend(sound.to_le_bytes());
        file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        file
    }

    #[test]
    fn silence_is_told_from_sound() {
        let dir = tempfile::tempdir().unwrap();
        let rate = WHISPER_RATE as usize;
        let check = |samples: &[i16]| {
            let wav = dir.path().join("track.wav");
            std::fs::write(&wav, wav_of_ffmpeg(samples)).unwrap();
            (is_silent(&wav).unwrap(), wav_seconds(&wav).unwrap())
        };
        assert_eq!(check(&vec![0; 3 * rate]), (true, 3.0));
        // The hiss of a quiet room.
        let hiss: Vec<i16> = (0..3 * rate).map(|at| if at % 2 == 0 { 40 } else { -40 }).collect();
        assert_eq!(check(&hiss), (true, 3.0));
        // Two clicks are no sound. ffmpeg's own name at the beginning of the file is not a third one.
        let mut clicks = vec![0i16; 3 * rate];
        clicks[rate..rate + 100].fill(20_000);
        clicks[2 * rate..2 * rate + 100].fill(-20_000);
        assert!(check(&clicks).0);
        // A third of a second of quiet speech is.
        let mut speech = vec![0i16; 3 * rate];
        for (at, sample) in speech[rate..rate + rate / 3].iter_mut().enumerate() {
            *sample = if at % 40 < 20 { 400 } else { -400 };
        }
        assert!(!check(&speech).0);
        // Nothing at all, and less than that.
        assert_eq!(check(&[]), (true, 0.0));
        let short = dir.path().join("short.wav");
        for content in [&b""[..], b"RIFF", b"RIFF\x04\0\0\0WAVE", b"not a recording at all, only some letters in a row"]
        {
            std::fs::write(&short, content).unwrap();
            assert!(is_silent(&short).unwrap(), "{content:?}");
            assert!(wav_seconds(&short).unwrap() < 0.001, "{content:?}");
        }
        assert!(is_silent(&dir.path().join("no such file")).is_err());
    }

    #[test]
    fn lines_that_only_look_like_whisper_are_not_taken_for_it() {
        assert_eq!(parse_progress("progress = 100%"), Some(1.0));
        assert_eq!(parse_progress("progress = 250%"), Some(1.0));
        assert_eq!(parse_progress("progress = -5%"), Some(0.0));
        for line in ["progress = ", "progress = half", "progress = 35", "progress"] {
            assert_eq!(parse_progress(line), None, "{line:?}");
        }
        assert_eq!(parse_language("auto-detected language:"), None);
        assert_eq!(parse_language("auto-detected language: uk"), Some("uk"));
        for line in [
            "[00:00:01.000 --> 00:00:02.000]  Да.",
            "[00:00:01.000 --> 00:00:02.000]  Thank you. Thank you.",
            "[00:00:01.000 -> 00:00:02.000]  Привет, это проверка.",
            "[вчера --> сегодня]  Привет, это проверка.",
            "[00:00:01.000 --> 00:00:02.000",
            "00:00:01.000 --> 00:00:02.000]  Привет, это проверка.",
            "",
        ] {
            assert!(parse_live_segment(line).is_none(), "{line:?}");
        }
        let odd = parse_live_segment("[00:00:01.000 --> 00:00:02.000]  [музыка] и <|ru|> слова").unwrap();
        assert_eq!(odd.text, "[музыка] и слова");
        assert_eq!(clean_text("<|ru|"), "ru|", "a sign without its end costs only itself");
        assert_eq!(clean_text("<|0.00|><|ru|>"), "");
        assert_eq!(clean_text("слово<|a|>слово"), "словослово");
    }

    #[test]
    fn the_same_words_at_another_time_are_my_own() {
        let others = vec![at(10.0, 14.0, "Мне важно, чтобы это не замедлило загрузку страницы.")];
        let same = "Мне важно, чтобы это не замедлило загрузку страницы.";
        assert!(is_bleed(&at(10.2, 14.3, same), &others));
        assert!(is_bleed(&at(11.4, 15.4, same), &others), "the speakers are a little late");
        assert!(!is_bleed(&at(16.0, 20.0, same), &others), "I repeat it after them");
        assert!(!is_bleed(&at(2.0, 6.0, same), &others));
        assert!(!is_bleed(&at(10.0, 14.0, same), &[]));
        // A word that the others said once does not cover two of mine.
        let twice = at(10.0, 14.0, "важно важно важно важно");
        assert!(!is_bleed(&twice, &others));
        // Phrases that start together keep the order in which they are given: mine first.
        let merged = merge_tracks(vec![at(1.0, 2.0, "Да")], vec![at(1.0, 2.0, "Нет")]);
        assert_eq!(merged.iter().map(|s| s.speaker).collect::<Vec<_>>(), [Some(Speaker::Me), Some(Speaker::Others)]);
        assert!(merge_tracks(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn languages_and_the_time_that_is_left() {
        assert_eq!(language_name("ru"), "Russian");
        assert_eq!(language_name("RU"), "Russian");
        assert_eq!(language_name("haw"), "haw", "a language without a name here keeps its code");
        assert_eq!(eta(Instant::now(), 0.0), None);
        assert_eq!(eta(Instant::now(), 0.005), None, "too early to tell");
        let started = Instant::now() - Duration::from_secs(30);
        assert!(matches!(eta(started, 0.25), Some(90..=91)));
        assert_eq!(eta(started, 1.0), Some(0));
        assert!((2..=8).contains(&threads()));
    }
}
