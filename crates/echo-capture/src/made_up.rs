//! Made-up sound in the place of a device, for tests of everything around a recorder.
//!
//! A voice "speaks": a tone for a second and a half, a second of silence, and again. The two sides of a call do not
//! speak in step, so there are phrases from both. The samples come from a thread of their own, in real time and
//! through the same `Sink` as the sound of a device. No device, permission or service of the system is touched.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::track::Sink;
use crate::{Opened, Stream};

/// How long a phrase is, and the silence after it. Together 2.5 seconds, so each side says 24 phrases in a minute.
pub(crate) const PHRASE: f64 = 1.5;
pub(crate) const PAUSE: f64 = 1.0;
/// As loud as a voice close to a microphone.
pub(crate) const LEVEL: f32 = 0.5;
// The live text ends a phrase after 0.65 seconds of silence, and takes less than 0.2 seconds for a click.
const _: () = assert!(PAUSE > 0.65 && PHRASE > 0.2);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Voice {
    pub rate: u32,
    /// Of the tone, in Hz.
    pub pitch: f64,
    /// Seconds of silence before the first phrase.
    pub waits: f64,
    /// `false` gives a tone that never ends.
    pub pauses: bool,
    /// The device disappears after this long, as when a headset is switched off.
    pub dies_after: Option<Duration>,
}

/// The others begin at once.
pub(crate) const CALL: Voice = Voice { rate: 48_000, pitch: 440.0, waits: 0.0, pauses: true, dies_after: None };
/// "Me": another device with another rate, and half a turn later.
pub(crate) const MICROPHONE: Voice =
    Voice { rate: 44_100, pitch: 220.0, waits: (PHRASE + PAUSE) / 2.0, pauses: true, dies_after: None };

/// What a made-up recording goes on with when it is told to use another microphone or another source: a device with
/// a rate and a tone of its own, which speaks without a pause.
pub(crate) const OTHER_MICROPHONE: Voice =
    Voice { rate: 16_000, pitch: 330.0, waits: 0.0, pauses: false, dies_after: None };
pub(crate) const OTHER_CALL: Voice = Voice { rate: 32_000, pitch: 660.0, waits: 0.0, pauses: false, dies_after: None };

impl Voice {
    /// Whether it is in the middle of a phrase so many seconds after it was opened.
    pub fn speaks_at(&self, time: f64) -> bool {
        if !self.pauses {
            return true;
        }
        time >= self.waits && (time - self.waits) % (PHRASE + PAUSE) < PHRASE
    }

    fn sample(&self, index: u64) -> f32 {
        let time = index as f64 / f64::from(self.rate);
        if !self.speaks_at(time) {
            return 0.0;
        }
        LEVEL * (time * self.pitch * std::f64::consts::TAU).sin() as f32
    }
}

struct Speaking {
    going: Arc<AtomicBool>,
}

impl Stream for Speaking {}

impl Drop for Speaking {
    fn drop(&mut self) {
        self.going.store(false, Ordering::Relaxed);
    }
}

pub(crate) fn open(mut sink: Sink, voice: Voice) -> Opened {
    /// A sound card hands over its samples about this often.
    const BATCH: Duration = Duration::from_millis(10);
    let going = Arc::new(AtomicBool::new(true));
    std::thread::spawn({
        let going = going.clone();
        move || {
            let start = Instant::now();
            let mut sent = 0;
            while going.load(Ordering::Relaxed) {
                std::thread::sleep(BATCH);
                if voice.dies_after.is_some_and(|limit| start.elapsed() > limit) {
                    return sink.failure().report();
                }
                // Whatever the clock says is due, so the sound keeps up after a busy moment of the computer.
                let due = (start.elapsed().as_secs_f64() * f64::from(voice.rate)) as u64;
                let batch: Vec<f32> = (sent..due).map(|index| voice.sample(index)).collect();
                sent = due;
                sink.push(batch.into_iter(), 1);
            }
        }
    });
    Opened { stream: Box::new(Speaking { going }), rate: voice.rate }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_sides_take_turns_and_both_get_a_word_in() {
        // Every tenth of a second of the first minute.
        let moments = || (0..600).map(|tenth| f64::from(tenth) / 10.0);
        let phrases = |voice: Voice| {
            let speaks: Vec<bool> = moments().map(|time| voice.speaks_at(time)).collect();
            usize::from(speaks[0]) + speaks.windows(2).filter(|pair| !pair[0] && pair[1]).count()
        };
        assert_eq!((phrases(CALL), phrases(MICROPHONE)), (24, 24), "phrases that begin in a minute");
        assert!(CALL.speaks_at(0.0) && !MICROPHONE.speaks_at(0.0), "the others begin, I answer");
        let alone = |voice: Voice, other: Voice| {
            moments().filter(|time| voice.speaks_at(*time) && !other.speaks_at(*time)).count()
        };
        assert!(alone(CALL, MICROPHONE) > 200 && alone(MICROPHONE, CALL) > 200, "each side is heard alone as well");
    }

    #[test]
    fn a_made_up_voice_is_a_clean_tone() {
        let voice = Voice { pauses: false, ..CALL };
        let second: Vec<f32> = (0..u64::from(voice.rate)).map(|index| voice.sample(index)).collect();
        let peak = second.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!((peak - LEVEL).abs() < 0.001);
        let crossings = second.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
        assert!(crossings.abs_diff(440) <= 1, "{crossings} Hz");
        // After an hour the tone is still in tune: nothing is counted in numbers that run out of digits.
        let late = 3600 * u64::from(voice.rate);
        let step = (voice.sample(late + 1) - voice.sample(late)).abs();
        assert!(step > 0.0 && step < 0.03, "a jump of {step}");
    }
}
