//! Talks to `whisper-live`. What it understands is written down at the top of `helpers/whisper-live/main.cpp`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use anyhow::{Context as _, Result, bail};

use super::ear::{RATE, WINDOW};
use super::{Recognizer, Speech};
use crate::model::Speaker;
use crate::tools::command;
use crate::transcribe::clean_text;

struct Helper {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Helper {
    fn open(program: &Path, mode: &[&str], model: &Path) -> Result<Self> {
        let started = std::time::Instant::now();
        let mut run = command(program);
        run.args(mode).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = run.spawn().with_context(|| format!("cannot start {}", program.display()))?;
        let input = child.stdin.take().context("no input")?;
        let output = BufReader::new(child.stdout.take().context("no output")?);
        if let Some(errors) = child.stderr.take() {
            std::thread::spawn(move || {
                BufReader::new(errors)
                    .lines()
                    .map_while(Result::ok)
                    .for_each(|line| log::warn!("whisper-live: {line}"));
            });
        }
        let mut helper = Self { child, input, output };
        let ready = helper.ask(&model.to_string_lossy(), &[])?;
        if ready != "ready" {
            bail!("whisper-live said {ready:?}");
        }
        log::info!("whisper-live {mode:?} is ready after {:?}", started.elapsed());
        Ok(helper)
    }

    fn send(&mut self, line: &str, data: &[u8]) -> Result<()> {
        let input = &mut self.input;
        // A program that has ended refuses the first of these already. The pipe has no memory of its own to flush.
        let sent = input.write_all(line.as_bytes()).and_then(|()| input.write_all(b"\n"));
        sent.and_then(|()| input.write_all(data)).and_then(|()| input.flush()).context("whisper-live does not listen")
    }

    fn ask(&mut self, line: &str, samples: &[f32]) -> Result<String> {
        let data: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        self.send(line, &data)?;
        let mut answer = Vec::new();
        self.output.read_until(b'\n', &mut answer)?;
        if answer.pop() != Some(b'\n') {
            bail!("whisper-live has ended");
        }
        // Whisper may cut a letter in half at the end of a phrase.
        Ok(String::from_utf8_lossy(&answer).into_owned())
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) struct SpeechModel(Helper);

impl SpeechModel {
    pub fn open(program: &Path, model: &Path) -> Result<Self> {
        Helper::open(program, &["speech"], model).map(Self)
    }
}

impl Speech for SpeechModel {
    fn judge(&mut self, speaker: Speaker, samples: &[f32]) -> Result<Vec<f32>> {
        let answer = self.0.ask(&format!("{} {}", speaker as u8, samples.len()), samples)?;
        let odds: Vec<f32> = answer.split(' ').filter_map(|odds| odds.parse().ok()).collect();
        if odds.len() != samples.len() / WINDOW {
            bail!("whisper-live gave {} answers for {} samples", odds.len(), samples.len());
        }
        Ok(odds)
    }
}

pub(crate) struct WhisperModel(Helper);

impl WhisperModel {
    pub fn open(program: &Path, model: &Path, use_gpu: bool) -> Result<Self> {
        let mode: &[&str] = if use_gpu { &["text"] } else { &["text", "cpu"] };
        let mut helper = Helper::open(program, mode, model)?;
        // The first answer is slow, because the graphics card has to prepare. Better now than after the first words.
        helper.ask(&format!("en 0 {RATE}"), &[0.0; RATE as usize])?;
        Ok(Self(helper))
    }
}

impl Recognizer for WhisperModel {
    fn recognize(&mut self, samples: &[f32], language: Option<&str>, quick: bool) -> Result<(String, String)> {
        /// Half of what the model can look at: 15 seconds, for half the time.
        const QUICK: u32 = 768;
        let window = if quick { QUICK } else { 0 };
        let command = format!("{} {window} {}", language.unwrap_or("auto"), samples.len());
        let answer = self.0.ask(&command, samples)?;
        let (language, text) = answer.split_once('\t').context("whisper-live gave no language")?;
        Ok((language.to_owned(), clean_text(text)))
    }

    fn expect(&mut self, names: &str) -> Result<()> {
        self.0.send(&format!("prompt {}", names.len()), names.as_bytes())
    }
}

/// With `echo-stand-in` in the place of whisper-live: a real program at the other end of real pipes, on any system.
#[cfg(test)]
pub(super) mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A stand-in for whisper-live and a "model", in a folder whose name no code page of Windows can spell.
    pub(in crate::live) struct Stage {
        _dir: tempfile::TempDir,
        pub folder: PathBuf,
        pub program: PathBuf,
        pub model: PathBuf,
    }

    impl Stage {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("Модели 日本語");
            std::fs::create_dir(&folder).unwrap();
            let program = echo_stand_in::place(&folder, "whisper-live");
            let model = folder.join("ggml-модель.bin");
            std::fs::write(&model, "a model").unwrap();
            Self { _dir: dir, folder, program, model }
        }

        /// Puts a file next to the program, which is how the stand-in is told what to do.
        pub fn tell(&self, file: &str, text: &str) {
            std::fs::write(self.folder.join(file), text).unwrap();
        }

        /// What the stand-in has been started with and asked, line by line.
        pub fn heard(&self) -> Vec<String> {
            let heard = std::fs::read_to_string(self.folder.join("whisper-live-heard")).unwrap_or_default();
            heard.lines().map(str::to_owned).collect()
        }
    }

    const SECOND: usize = RATE as usize;

    fn tone(samples: usize, level: f32) -> Vec<f32> {
        (0..samples).map(|index| level * (index as f32 * 0.12).sin()).collect()
    }

    #[test]
    fn speech_is_told_from_silence_over_a_real_pipe() {
        let stage = Stage::new();
        let mut speech = SpeechModel::open(&stage.program, &stage.model).unwrap();
        assert_eq!(stage.heard(), [format!("speech ready {}", stage.model.display())], "the path arrives whole");

        let mut samples = vec![0.0; WINDOW];
        samples.extend(tone(WINDOW, 0.9));
        samples.extend(std::iter::repeat_n(0.1, WINDOW));
        assert_eq!(speech.judge(Speaker::Me, &samples).unwrap(), [0.0, 1.0, 0.2]);

        // Samples are raw bytes. Some of them look like the end of a line, or like the end of a file on Windows.
        let odd: Vec<f32> = [[0x0a, 0x0a, 0x0a, 0x0a], [0x0d, 0x0a, 0x1a, 0x00], [0x1a, 0x1a, 0x1a, 0x3e]]
            .map(f32::from_le_bytes)
            .into();
        let odd: Vec<f32> = odd.iter().copied().cycle().take(3 * WINDOW).collect();
        assert_eq!(speech.judge(Speaker::Others, &odd).unwrap().len(), 3);
        // The conversation has not lost its place: the next answer belongs to the next question.
        for _ in 0..50 {
            assert_eq!(speech.judge(Speaker::Others, &tone(2 * WINDOW, 0.9)).unwrap(), [1.0, 1.0]);
            assert_eq!(speech.judge(Speaker::Me, &[0.0; WINDOW]).unwrap(), [0.0]);
        }
    }

    #[test]
    fn text_comes_back_with_its_language_and_names_go_out() {
        let stage = Stage::new();
        stage.tell("whisper-live-says", "<|ru|> Первая   фраза\nen\tSecond phrase\n");
        let mut whisper = WhisperModel::open(&stage.program, &stage.model, true).unwrap();
        let phrase = tone(SECOND * 3 / 2, 0.5);
        assert_eq!(whisper.recognize(&phrase, None, false).unwrap(), ("ru".into(), "Первая фраза".into()));
        whisper.expect("Марина, Acme").unwrap();
        assert_eq!(whisper.recognize(&phrase, Some("ru"), false).unwrap(), ("en".into(), "Second phrase".into()));
        // A draft may only look at a part of the sound, and the script is not for drafts.
        assert_eq!(whisper.recognize(&phrase, Some("de"), true).unwrap(), ("de".into(), "1.5 seconds".into()));
        // When the script has ended.
        assert_eq!(whisper.recognize(&tone(11_200, 0.5), None, false).unwrap(), ("ru".into(), "0.7 seconds".into()));
        assert_eq!(
            stage.heard(),
            [
                format!("text gpu ready {}", stage.model.display()).as_str(),
                // Asked once before anybody speaks, so that the first words do not wait for the graphics card.
                "text en 0 16000",
                "text auto 0 24000",
                "prompt Марина, Acme",
                "text ru 0 24000",
                "text de 768 24000",
                "text auto 0 11200",
            ]
        );

        // Without a graphics card, on a computer that takes its time for every phrase.
        let other = Stage::new();
        other.tell("whisper-live-takes", "150");
        let mut slow = WhisperModel::open(&other.program, &other.model, false).unwrap();
        assert_eq!(other.heard()[0], format!("text cpu ready {}", other.model.display()));
        let started = std::time::Instant::now();
        slow.recognize(&phrase, None, false).unwrap();
        assert!(started.elapsed() >= std::time::Duration::from_millis(150));
    }

    #[test]
    fn a_program_that_is_not_there_or_has_no_model_says_so_at_once() {
        let stage = Stage::new();
        let missing = stage.folder.join("no-such-program");
        let error = SpeechModel::open(&missing, &stage.model).err().unwrap();
        assert!(format!("{error:#}").contains("cannot start") && format!("{error:#}").contains("no-such-program"));

        // Deleted, or still being downloaded.
        let error = WhisperModel::open(&stage.program, &stage.folder.join("no-model.bin"), true).err().unwrap();
        assert_eq!(error.to_string(), "whisper-live has ended");
        assert_eq!(stage.heard(), [] as [&str; 0]);
    }

    #[test]
    fn a_helper_that_says_nothing_or_nonsense_is_an_error_and_not_a_wait() {
        let stage = Stage::new();
        stage.tell("whisper-live-speech-fails", "leaves");
        let error = SpeechModel::open(&stage.program, &stage.model).err().unwrap();
        assert!(format!("{error:#}").contains("whisper-live"), "{error:#}");

        stage.tell("whisper-live-speech-fails", "rubbish");
        let mut speech = SpeechModel::open(&stage.program, &stage.model).unwrap();
        let error = speech.judge(Speaker::Me, &tone(2 * WINDOW, 0.9)).unwrap_err();
        assert_eq!(error.to_string(), "whisper-live gave 0 answers for 1024 samples");

        stage.tell("whisper-live-text-fails", "rubbish");
        let mut whisper = WhisperModel::open(&stage.program, &stage.model, true).unwrap();
        let error = whisper.recognize(&tone(SECOND, 0.5), None, false).unwrap_err();
        assert_eq!(error.to_string(), "whisper-live gave no language");
    }

    #[test]
    fn a_helper_that_ends_in_the_middle_of_a_call_is_noticed_at_the_next_phrase() {
        let stage = Stage::new();
        stage.tell("whisper-live-speech-fails", "stops after 2");
        let mut speech = SpeechModel::open(&stage.program, &stage.model).unwrap();
        for _ in 0..2 {
            speech.judge(Speaker::Me, &tone(2 * WINDOW, 0.9)).unwrap();
        }
        let error = speech.judge(Speaker::Me, &tone(2 * WINDOW, 0.9)).unwrap_err();
        assert_eq!(error.to_string(), "whisper-live has ended");
        // And it stays that way: nothing is said into a closed pipe without anybody noticing.
        let error = speech.judge(Speaker::Me, &tone(2 * WINDOW, 0.9)).unwrap_err();
        assert!(format!("{error:#}").contains("whisper-live"), "{error:#}");

        stage.tell("whisper-live-text-fails", "stops after 1");
        let mut whisper = WhisperModel::open(&stage.program, &stage.model, true).unwrap();
        whisper.recognize(&tone(SECOND, 0.5), None, false).unwrap();
        // More than any pipe holds, so the program is gone before it has taken everything.
        let error = whisper.recognize(&tone(25 * SECOND, 0.5), None, false).unwrap_err();
        assert!(format!("{error:#}").contains("whisper-live"), "the user is told what has ended: {error:#}");
        assert!(whisper.expect("names").is_err());

        // A model that loads and then cannot work: Echo finds out before anybody speaks.
        stage.tell("whisper-live-text-fails", "stops after 0");
        let error = WhisperModel::open(&stage.program, &stage.model, true).err().unwrap();
        assert!(format!("{error:#}").contains("whisper-live"), "{error:#}");
    }
}
