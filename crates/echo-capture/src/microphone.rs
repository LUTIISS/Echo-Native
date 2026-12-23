//! The microphone, the same way on every system.

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::track::{Failure, Sink};
use crate::{Opened, Stream};

fn name(device: &cpal::Device) -> Option<String> {
    Some(device.description().ok()?.name().to_owned())
}

/// Names of the connected microphones.
pub fn microphones() -> Vec<String> {
    let Ok(devices) = cpal::default_host().input_devices() else { return Vec::new() };
    let mut names: Vec<String> = devices.filter_map(|device| name(&device)).collect();
    names.dedup();
    names
}

/// The user has not allowed Echo to use the microphone, or has forbidden it.
#[derive(Debug)]
pub struct Denied;

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the system does not allow Echo to use the microphone")
    }
}

impl std::error::Error for Denied {}

/// Windows says no only here, and the library does not know what its number means.
fn explain(error: cpal::Error) -> anyhow::Error {
    const E_ACCESSDENIED: &str = "-2147024891";
    let denied = error.kind() == cpal::ErrorKind::PermissionDenied || error.to_string().contains(E_ACCESSDENIED);
    if denied { Denied.into() } else { error.into() }
}

struct Microphone(#[expect(dead_code, reason = "keeps the stream running")] cpal::Stream);

impl Stream for Microphone {}

/// Opens a microphone by name. If it is gone, the system's default takes its place: a call must not go unrecorded
/// because a headset ran out of battery.
pub(crate) fn open(wanted: Option<&str>, sink: Sink) -> Result<Opened> {
    let host = cpal::default_host();
    let device = wanted
        .and_then(|wanted| host.input_devices().ok()?.find(|device| name(device).as_deref() == Some(wanted)))
        .or_else(|| host.default_input_device())
        .context("no microphone is connected")?;
    let config = device.default_input_config().map_err(explain)?;
    let rate = config.sample_rate();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config.into(), sink),
        SampleFormat::I16 => build::<i16>(&device, config.into(), sink),
        SampleFormat::I32 => build::<i32>(&device, config.into(), sink),
        SampleFormat::U16 => build::<u16>(&device, config.into(), sink),
        other => bail!("the microphone uses an unknown format: {other}"),
    }?;
    stream.play().map_err(explain)?;
    Ok(Opened { stream: Box::new(Microphone(stream)), rate })
}

fn build<T: SizedSample>(device: &cpal::Device, config: cpal::StreamConfig, sink: Sink) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    // The callback owns the sink, so an error reaches it through a flag of its own.
    let failed = sink.failure();
    let mut sink = sink;
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _| sink.push(data.iter().map(|sample| f32::from_sample_(*sample)), channels),
        move |error| on_error(&error, &failed),
        None,
    );
    stream.map_err(explain)
}

/// What a running stream has to say about itself.
fn on_error(error: &cpal::Error, failed: &Failure) {
    // The computer was too busy for a few milliseconds. The stream goes on, and opening it again would cost
    // much more. This may be the real-time thread, so there is no time for a word about it either.
    if error.kind() == cpal::ErrorKind::Xrun {
        return;
    }
    log::warn!("microphone: {error}");
    failed.report();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use cpal::ErrorKind;

    use super::*;
    use crate::track::{Shared, channel};

    #[test]
    fn a_microphone_that_is_not_allowed_is_told_apart_from_one_that_is_broken() {
        // What macOS says, and what Windows says with a number that the library does not know.
        let forbidden = [
            cpal::Error::new(ErrorKind::PermissionDenied),
            cpal::Error::with_message(ErrorKind::BackendError, "IAudioClient::Initialize failed: -2147024891"),
        ];
        for error in forbidden {
            let explained = explain(error);
            assert!(explained.is::<Denied>(), "{explained:#}");
            assert_eq!(explained.to_string(), "the system does not allow Echo to use the microphone");
        }
        let unplugged = explain(cpal::Error::with_message(ErrorKind::DeviceNotAvailable, "the headset is gone"));
        assert!(!unplugged.is::<Denied>());
        assert_eq!(unplugged.to_string(), "the headset is gone", "the words of the system are kept");
    }

    #[test]
    fn a_busy_moment_does_not_cost_the_stream_but_a_lost_device_does() {
        let shared = Arc::new(Shared::default());
        let (sink, _samples) = channel(shared.clone());
        let failed = sink.failure();
        // Opening the stream again takes a second, and that second would be missing in the recording.
        on_error(&ErrorKind::Xrun.into(), &failed);
        assert!(!shared.failed.load(Ordering::Relaxed));
        for kind in [ErrorKind::DeviceNotAvailable, ErrorKind::StreamInvalidated, ErrorKind::BackendError] {
            shared.failed.store(false, Ordering::Relaxed);
            on_error(&kind.into(), &failed);
            assert!(shared.failed.load(Ordering::Relaxed), "{kind:?} asks for a new stream");
        }
    }
}
