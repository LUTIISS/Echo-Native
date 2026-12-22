//! The picture of a video file. The player keeps the time, and the picture follows it.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::Duration;

use anyhow::{Context as _, Result};
use echo_core::tools::command;
use egui::{ColorImage, TextureHandle, TextureId, TextureOptions, Ui};

/// Enough for people who talk, and light enough to decode next to a call.
const FPS: f64 = 25.0;

pub struct Video {
    ffmpeg: PathBuf,
    path: PathBuf,
    /// Pixels of a decoded picture. The file's own shape is kept inside this box.
    size: [usize; 2],
    feed: Option<Feed>,
    texture: Option<TextureHandle>,
}

/// One decoder. A seek starts another one.
struct Feed {
    decoder: Child,
    frames: Receiver<Vec<u8>>,
    /// Seconds of media at the first frame.
    origin: f64,
    received: u64,
    /// A frame that is not due yet.
    next: Option<Vec<u8>>,
}

impl Feed {
    fn start(ffmpeg: &Path, path: &Path, from: f64, [width, height]: [usize; 2]) -> Result<Self> {
        let filter = format!(
            "fps={FPS},scale={width}:{height}:force_original_aspect_ratio=decrease,\
             pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,format=rgba"
        );
        let mut run = command(ffmpeg);
        run.args(["-v", "error", "-nostdin", "-ss", &format!("{from:.3}"), "-i"]).arg(path);
        run.args(["-an", "-vf", &filter, "-f", "rawvideo", "pipe:1"]);
        let mut decoder = run.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut pipe = decoder.stdout.take().context("ffmpeg has no output")?;
        // A few frames ahead are enough. Then the decoder waits, so a paused video costs nothing.
        let (sender, frames) = sync_channel(4);
        std::thread::Builder::new().name("video".into()).spawn(move || {
            loop {
                let mut frame = vec![0; width * height * 4];
                if pipe.read_exact(&mut frame).is_err() || sender.send(frame).is_err() {
                    return;
                }
            }
        })?;
        Ok(Self { decoder, frames, origin: from, received: 0, next: None })
    }

    /// When the next frame should be on the screen.
    fn due(&self) -> f64 {
        self.origin + self.received as f64 / FPS
    }

    /// The newest frame that is due at `position`, if there is a new one.
    fn take(&mut self, position: f64) -> Option<Vec<u8>> {
        let mut newest = None;
        while self.received == 0 || self.due() <= position {
            match self.next.take().map_or_else(|| self.frames.try_recv(), Ok) {
                Ok(frame) => {
                    self.received += 1;
                    newest = Some(frame);
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        newest
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.decoder.kill();
        let _ = self.decoder.wait();
    }
}

impl Video {
    pub fn new(ffmpeg: &Path, path: &Path) -> Self {
        Self { ffmpeg: ffmpeg.to_owned(), path: path.to_owned(), size: [0, 0], feed: None, texture: None }
    }

    /// The picture for this moment, decoded to fit a square of `side` points.
    pub fn picture(&mut self, ui: &Ui, position: f64, side: f32) -> Option<TextureId> {
        // Steps of 160 pixels: dragging the edge of the window must not start a new decoder for every pixel.
        let pixels = ((side * ui.ctx().pixels_per_point() / 160.0).ceil() as usize * 160).clamp(320, 1280);
        let behind = self.feed.as_ref().map_or(f64::INFINITY, |feed| position - feed.due());
        // Far from the decoder's place in either direction means that someone has moved the position.
        if self.size != [pixels, pixels] || !(-0.5..2.0).contains(&behind) {
            self.size = [pixels, pixels];
            self.feed = Feed::start(&self.ffmpeg, &self.path, position, self.size)
                .inspect_err(|error| log::warn!("no picture: {error:#}"))
                .ok();
        }
        if let Some(frame) = self.feed.as_mut()?.take(position) {
            let image = ColorImage::from_rgba_unmultiplied(self.size, &frame);
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ui.ctx().load_texture("video", image, TextureOptions::LINEAR)),
            }
        }
        if self.texture.is_none() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        self.texture.as_ref().map(TextureHandle::id)
    }
}
