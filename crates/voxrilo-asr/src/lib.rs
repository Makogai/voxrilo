//! Local speech recognition with whisper.cpp, and the models it needs.

pub mod model;
mod whisper;

pub use whisper::{EngineError, Transcript, Whisper, default_threads, graphics_card};

/// The only sample rate the models accept.
pub const SAMPLE_RATE: u32 = 16_000;
