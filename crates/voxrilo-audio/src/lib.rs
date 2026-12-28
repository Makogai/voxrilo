//! Microphone capture: from the device to mono 16 kHz samples in memory.
//!
//! The device callback only mixes to mono and writes to a preallocated ring.
//! One thread per session owns the stream and does everything else, and ends
//! with the session, so an idle Voxrilo has no open microphone.

mod capture;
#[cfg(target_os = "macos")]
mod permission;
mod resample;
mod speech;
mod wav;

pub use capture::{AudioError, AudioEvent, Capture, Recording, Source, input_devices};
pub use resample::Resampler;
pub use speech::{EndDetector, Turn};
pub use wav::read_wav;

pub const SAMPLE_RATE: u32 = 16_000;
