//! Two short sounds: one when Voxrilo starts to listen, one when it stops.
//! They are computed, so there are no audio files to ship or license.

use objc2::{AllocAnyThread, rc::Retained};
use objc2_app_kit::NSSound;
use objc2_foundation::NSData;
use std::{cell::OnceCell, f32::consts::TAU, time::Duration};

const RATE: u32 = 44_100;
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
        thread_local! {
            static START: OnceCell<Option<Retained<NSSound>>> = const { OnceCell::new() };
            static STOP: OnceCell<Option<Retained<NSSound>>> = const { OnceCell::new() };
        }
        let sound = match self {
            Self::Start => &START,
            Self::Stop => &STOP,
        };
        let load = || NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(&self.wave()));
        sound.with(|sound| {
            if let Some(sound) = sound.get_or_init(load) {
                sound.stop();
                sound.play();
            }
        });
    }

    fn wave(self) -> Vec<u8> {
        // Up a fourth to start; the same notes down, and quieter, to stop.
        match self {
            Self::Start => chime([783.99, 1046.5], 0.20),
            Self::Stop => chime([1046.5, 783.99], 0.12),
        }
    }
}

fn chime(notes: [f32; 2], volume: f32) -> Vec<u8> {
    let count = (LENGTH * RATE as f32) as u32;
    let bytes = count * 2;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    // PCM, one channel.
    wav.extend_from_slice(&[1, 0, 1, 0]);
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    // Bytes per frame, bits per sample.
    wav.extend_from_slice(&[2, 0, 16, 0]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..count {
        let time = i as f32 / RATE as f32;
        let sum = note(notes[0], time) * 0.8 + note(notes[1], time - STEP);
        // Ends in true silence, without a click.
        let fade = ((LENGTH - time) / 0.05).min(1.0);
        let sample = (sum * fade * volume).clamp(-1.0, 1.0) * f32::from(i16::MAX);
        wav.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    wav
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
            let wave = sound.wave();
            let size = u32::from_le_bytes(wave[40..44].try_into().unwrap()) as usize;
            assert_eq!(wave.len(), 44 + size);
            let samples: Vec<i16> = wave[44..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect();
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!((1500..10_000).contains(&peak), "{peak}");
            assert!(samples[0].abs() < 50 && samples[samples.len() - 1].abs() < 50);
            assert!(Duration::from_secs_f32(LENGTH) < Sound::HEARD_FOR);
        }
    }
}
