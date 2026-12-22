//! The microphone, the same way on every system.

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::track::Sink;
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
    let config = device.default_input_config()?;
    let rate = config.sample_rate();
    let stream = match config.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config.into(), sink),
        SampleFormat::I16 => build::<i16>(&device, config.into(), sink),
        SampleFormat::I32 => build::<i32>(&device, config.into(), sink),
        SampleFormat::U16 => build::<u16>(&device, config.into(), sink),
        other => bail!("the microphone uses an unknown format: {other}"),
    }?;
    stream.play()?;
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
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| sink.push(data.iter().map(|sample| f32::from_sample_(*sample)), channels),
        move |error| {
            log::warn!("microphone: {error}");
            failed.report();
        },
        None,
    )?)
}
