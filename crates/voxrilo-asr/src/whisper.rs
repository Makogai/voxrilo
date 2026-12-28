use crate::SAMPLE_RATE;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::Path,
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};

#[repr(C)]
struct Context {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn vx_card() -> *const c_char;
    fn vx_load(path: *const c_char, gpu: bool) -> *mut Context;
    fn vx_free(ctx: *mut Context);
    fn vx_encoder_layers(ctx: *mut Context) -> c_int;
    fn vx_transcribe(
        ctx: *mut Context,
        samples: *const f32,
        n_samples: c_int,
        language: *const c_char,
        threads: c_int,
        audio_ctx: c_int,
        abort: extern "C" fn(*mut c_void) -> bool,
        abort_data: *mut c_void,
    ) -> c_int;
    fn vx_segments(ctx: *mut Context) -> c_int;
    fn vx_segment(ctx: *mut Context, i: c_int) -> *const c_char;
    fn vx_no_speech(ctx: *mut Context, i: c_int) -> f32;
    fn vx_language(ctx: *mut Context) -> *const c_char;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    UnsupportedProcessor,
    /// The file is missing, damaged or not a Whisper model.
    ModelNotLoaded,
    InvalidLanguage,
    Aborted,
    Failed(i32),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedProcessor => {
                f.write_str("This processor lacks AVX2, which speech recognition needs.")
            }
            Self::ModelNotLoaded => f.write_str("The speech model could not be loaded."),
            Self::InvalidLanguage => f.write_str("The language setting is not valid."),
            Self::Aborted => f.write_str("Recognition was cancelled."),
            Self::Failed(code) => write!(f, "Speech recognition failed (code {code})."),
        }
    }
}

impl std::error::Error for EngineError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// Raw model output, before any cleanup.
    pub text: String,
    /// Language code the model used, such as `en`.
    pub language: String,
}

/// A loaded model. Dropping it frees the memory.
pub struct Whisper {
    ctx: NonNull<Context>,
    on_card: bool,
}

// SAFETY: whisper.cpp ties a context to no particular thread; `&mut self` on
// `transcribe` rules out concurrent use.
unsafe impl Send for Whisper {}

impl Whisper {
    /// With `gpu`, uses a dedicated graphics card if there is one, and the
    /// processor if there is none or it fails.
    pub fn load(path: &Path, gpu: bool) -> Result<Self, EngineError> {
        if !processor_supported() {
            return Err(EngineError::UnsupportedProcessor);
        }
        let path = path.to_str().and_then(|p| CString::new(p).ok());
        let path = path.ok_or(EngineError::ModelNotLoaded)?;
        let load = |gpu| {
            // SAFETY: `path` is a valid C string for the duration of the call.
            let ctx = unsafe { vx_load(path.as_ptr(), gpu) };
            NonNull::new(ctx).map(|ctx| Self { ctx, on_card: gpu })
        };
        let card = gpu && graphics_card().is_some();
        let mut on_card = if card { load(true) } else { None };
        if let Some(engine) = &mut on_card {
            // Drivers prepare their programs on first use, which can take ten
            // seconds once and little afterwards. Better now than at the end of a
            // sentence. A failure shows up again with real speech.
            let silence = [0.0; SAMPLE_RATE as usize * 2];
            let threads = default_threads();
            let _ = engine.transcribe(&silence, "en", threads, &AtomicBool::new(false));
        }
        on_card
            .or_else(|| load(false))
            .ok_or(EngineError::ModelNotLoaded)
    }

    /// Transcribes mono 16 kHz audio. Setting `abort` ends it early.
    pub fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        threads: usize,
        abort: &AtomicBool,
    ) -> Result<Transcript, EngineError> {
        // SAFETY: the context is valid while `self` exists.
        let layers = unsafe { vx_encoder_layers(self.ctx.as_ptr()) };
        // A card is fast enough for the full window, which is the most accurate.
        let window = if self.on_card {
            0
        } else {
            encoder_window(samples.len(), layers)
        };
        self.transcribe_with_window(samples, language, threads, window, abort)
    }

    /// As `transcribe`, with an explicit encoder window (0 for the full 30 s).
    /// Benchmarks use it to compare window sizes.
    pub fn transcribe_with_window(
        &mut self,
        samples: &[f32],
        language: &str,
        threads: usize,
        window: i32,
        abort: &AtomicBool,
    ) -> Result<Transcript, EngineError> {
        extern "C" fn should_abort(flag: *mut c_void) -> bool {
            // SAFETY: `flag` is the `abort` reference below, alive for the whole call.
            unsafe { &*flag.cast::<AtomicBool>() }.load(Ordering::Relaxed)
        }
        // Whisper rejects clips under a second, so short ones get trailing silence.
        let min_len = SAMPLE_RATE as usize * 11 / 10;
        let padded: Vec<f32>;
        let samples = if samples.len() < min_len {
            padded = samples
                .iter()
                .copied()
                .chain(std::iter::repeat(0.0))
                .take(min_len)
                .collect();
            &padded
        } else {
            samples
        };
        let language = CString::new(language).map_err(|_| EngineError::InvalidLanguage)?;
        let n_samples = c_int::try_from(samples.len()).map_err(|_| EngineError::Failed(-1))?;
        // SAFETY: all pointers outlive the call, and `&mut self` gives exclusive access.
        let code = unsafe {
            vx_transcribe(
                self.ctx.as_ptr(),
                samples.as_ptr(),
                n_samples,
                language.as_ptr(),
                threads.clamp(1, 64) as c_int,
                window,
                should_abort,
                std::ptr::from_ref(abort).cast_mut().cast(),
            )
        };
        if abort.load(Ordering::Relaxed) {
            return Err(EngineError::Aborted);
        }
        if code != 0 {
            return Err(EngineError::Failed(code));
        }
        Ok(self.result())
    }

    fn result(&self) -> Transcript {
        const NO_SPEECH_LIMIT: f32 = 0.8;
        let ctx = self.ctx.as_ptr();
        let mut text = Vec::new();
        // SAFETY: segment pointers stay valid until the next transcription, which
        // needs `&mut self`. A multi-byte character may span two segments, so
        // bytes are joined before decoding.
        let language = unsafe {
            for i in 0..vx_segments(ctx) {
                if vx_no_speech(ctx, i) < NO_SPEECH_LIMIT {
                    text.extend_from_slice(CStr::from_ptr(vx_segment(ctx, i)).to_bytes());
                }
            }
            let language = vx_language(ctx);
            if language.is_null() {
                c""
            } else {
                CStr::from_ptr(language)
            }
        };
        Transcript {
            text: String::from_utf8_lossy(&text).into_owned(),
            language: language.to_string_lossy().into_owned(),
        }
    }
}

impl Drop for Whisper {
    fn drop(&mut self) {
        // SAFETY: `ctx` came from `vx_load` and is freed once.
        unsafe { vx_free(self.ctx.as_ptr()) }
    }
}

/// Physical cores are what helps; hyper-threads add contention.
pub fn default_threads() -> usize {
    let logical = std::thread::available_parallelism().map_or(4, usize::from);
    (logical / 2).clamp(2, 8)
}

/// The dedicated graphics card that recognition can use. The first call loads
/// the graphics driver, which takes a moment and some memory.
pub fn graphics_card() -> Option<String> {
    // SAFETY: returns NULL or a string that lives as long as the process.
    unsafe {
        let name = vx_card();
        (!name.is_null()).then(|| CStr::from_ptr(name).to_string_lossy().into_owned())
    }
}

/// Encoder window in 20 ms steps. The encoder normally processes 30 s however
/// short the clip is. Fitting the window more than halves the time at the same
/// word error rate, except for the large encoder, which gets clearly worse; see
/// docs/PERFORMANCE.md.
fn encoder_window(samples: usize, encoder_layers: i32) -> i32 {
    const LARGE: i32 = 32;
    const FULL: usize = 1500;
    const MARGIN: usize = 128;
    /// Very small windows make the model repeat itself.
    const SMALLEST: usize = 384;
    let steps = samples.div_ceil(SAMPLE_RATE as usize / 50) + MARGIN;
    if steps >= FULL || encoder_layers >= LARGE {
        0
    } else {
        steps.max(SMALLEST) as i32
    }
}

fn processor_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("fma")
            && is_x86_feature_detected!("f16c")
            && is_x86_feature_detected!("bmi2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    true
}
