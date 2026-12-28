//! Two short sounds: one when Voxrilo starts to listen, one when it stops.
//! They are computed, so there are no audio files to ship or license.

use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{f32::consts::TAU, thread, time::Duration};

const LENGTH: f32 = 0.30;
/// Time between the two notes.
const STEP: f32 = 0.075;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Start,
    Stop,
}

impl Sound {
    /// How long the microphone may hear the sound, with the delay of the device.
    pub const HEARD_FOR: Duration = Duration::from_millis(450);

    /// Returns at once.
    pub fn play(self) {
        thread::spawn(move || {
            if let Err(e) = self.play_now() {
                eprintln!("sound: {e}");
            }
        });
    }

    fn play_now(self) -> Result<(), Box<dyn std::error::Error>> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no output device")?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        let wave = self.wave(config.sample_rate);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, config, wave),
            SampleFormat::I16 => stream::<i16>(&device, config, wave),
            SampleFormat::I32 => stream::<i32>(&device, config, wave),
            SampleFormat::U8 => stream::<u8>(&device, config, wave),
            other => return Err(format!("unsupported format {other}").into()),
        }?;
        stream.play()?;
        // Closing the stream too early would cut the sound off.
        thread::sleep(Duration::from_secs_f32(LENGTH) + Duration::from_millis(400));
        Ok(())
    }

    fn wave(self, rate: u32) -> Vec<f32> {
        // Up a fourth to start; the same notes down, and quieter, to stop.
        match self {
            Self::Start => chime([783.99, 1046.5], 0.20, rate),
            Self::Stop => chime([1046.5, 783.99], 0.12, rate),
        }
    }
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    wave: Vec<f32>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels.max(1));
    let mut wave = wave.into_iter();
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            for frame in data.chunks_mut(channels) {
                frame.fill(T::from_sample_(wave.next().unwrap_or(0.0)));
            }
        },
        |e| eprintln!("sound: {e}"),
        None,
    )
}

fn chime(notes: [f32; 2], volume: f32, rate: u32) -> Vec<f32> {
    let sample = |i: u32| {
        let time = i as f32 / rate as f32;
        let sum = note(notes[0], time) * 0.8 + note(notes[1], time - STEP);
        // Ends in true silence, without a click.
        let fade = ((LENGTH - time) / 0.05).min(1.0);
        (sum * fade * volume).clamp(-1.0, 1.0)
    };
    (0..(LENGTH * rate as f32) as u32).map(sample).collect()
}

/// A soft mallet: a round tone whose brighter overtones fade first.
fn note(pitch: f32, time: f32) -> f32 {
    if time < 0.0 {
        return 0.0;
    }
    let attack = (time / 0.005).min(1.0);
    let partial = |ratio: f32, level: f32, decay: f32| {
        (TAU * pitch * ratio * time).sin() * level * (-time / decay).exp()
    };
    attack * (partial(1.0, 0.8, 0.075) + partial(2.0, 0.16, 0.035) + partial(4.0, 0.06, 0.012))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_soft_short_and_end_in_silence() {
        for sound in [Sound::Start, Sound::Stop] {
            let wave = sound.wave(48_000);
            let peak = wave.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
            assert!((0.045..0.3).contains(&peak), "{peak}");
            assert!(wave[0].abs() < 0.002 && wave[wave.len() - 1].abs() < 0.002);
            assert!(Duration::from_secs_f32(LENGTH) < Sound::HEARD_FOR);
        }
    }
}
