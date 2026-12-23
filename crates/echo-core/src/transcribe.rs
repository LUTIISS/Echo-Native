//! Speech to text with whisper.cpp, run as a separate program so that a crash in the model cannot take Echo down.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read};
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
    let bytes = std::fs::metadata(wav)?.len().saturating_sub(WAV_HEADER);
    Ok(bytes as f64 / f64::from(WHISPER_RATE * 2))
}

const WAV_HEADER: u64 = 44;

/// `true` when nothing in the file is louder than a quiet room.
fn is_silent(wav: &Path) -> Result<bool> {
    /// About -50 dB of full scale.
    const QUIET: f64 = 100.0;
    let mut reader = BufReader::with_capacity(1 << 16, std::fs::File::open(wav)?);
    reader.seek_relative(WAV_HEADER as i64)?;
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

    /// Runs a stand-in for whisper-cli on a loud second of sound. `arguments` tells what it was started with.
    #[cfg(unix)]
    fn transcribe_with(script: &str) -> (Result<Transcript>, Vec<Progress>) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, content: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            path
        };
        let whisper = file("whisper-cli", format!("#!/bin/sh\narguments=\" $* \"\n{script}").as_bytes());
        std::fs::set_permissions(&whisper, PermissionsExt::from_mode(0o755)).unwrap();
        let tools = Tools { whisper: Some(whisper), model: Some(file("model", b"")), ..Tools::default() };
        let wav = file("track.wav", &[0x20; WAV_HEADER as usize + 2 * WHISPER_RATE as usize]);
        let mut progress = Vec::new();
        let options = Options { use_gpu: true, ..Options::default() };
        let result = transcribe(&tools, &wav, &options, &Cancel::default(), |step| progress.push(step));
        (result, progress)
    }

    #[cfg(unix)]
    #[test]
    fn without_a_working_graphics_card_the_processor_does_it() {
        let (transcript, progress) = transcribe_with(
            r#"
            case "$arguments" in *" -ng "*) ;; *)
                echo '[00:00:00.000 --> 00:00:01.000]  Половина'
                echo 'ggml_vulkan: device lost' >&2
                exit 3 ;;
            esac
            while [ "$1" != -of ]; do shift; done
            echo '{"transcription": [{"offsets": {"from": 0, "to": 1000}, "text": " Всё целиком"}]}' > "$2.json"
            "#,
        );
        assert_eq!(transcript.unwrap().segments[0].text, "Всё целиком");
        assert!(matches!(progress[..], [Progress::Segments(_), Progress::Restarted]), "{progress:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_error_tells_how_the_program_ended() {
        let (transcript, _) = transcribe_with("seq 100 >&2; echo >&2; exit 7");
        let error = format!("{:#}", transcript.unwrap_err());
        assert_eq!(error, "Whisper could not process this recording: exit status: 7\n96\n97\n98\n99\n100");
    }
}
