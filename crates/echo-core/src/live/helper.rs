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
        self.input.write_all(line.as_bytes())?;
        self.input.write_all(b"\n")?;
        self.input.write_all(data)?;
        self.input.flush().context("whisper-live does not listen")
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
