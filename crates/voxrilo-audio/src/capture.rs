use crate::{SAMPLE_RATE, resample::Resampler, speech, speech::EndDetector, speech::Turn};
use cpal::{
    ErrorKind, FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(20);
/// Also covers Bluetooth headsets, which take seconds to open their microphone.
const START_TIMEOUT: Duration = Duration::from_secs(6);
const STALL_TIMEOUT: Duration = Duration::from_secs(2);
/// People release the key while finishing the last word.
const TAIL: Duration = Duration::from_millis(100);
/// Drivers may flag a glitch while the stream settles; no speech is lost then.
const SETTLING: Duration = Duration::from_millis(200);

pub enum Source {
    /// A device name, or empty for the system default.
    Device(String),
    /// Plays samples in real time as if they came from a microphone, followed
    /// by silence. For tests and benchmarks.
    Fixture { samples: Vec<f32>, rate: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    PermissionDenied,
    NoDevice,
    Busy,
    Disconnected,
    /// Audio was lost, so the text could be wrong.
    Interrupted,
    Other(String),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::PermissionDenied if cfg!(windows) => {
                "Windows is blocking the microphone. Allow desktop apps in Privacy settings."
            }
            Self::PermissionDenied if cfg!(target_os = "macos") => {
                "macOS is blocking the microphone. Allow Voxrilo in System Settings, Privacy."
            }
            Self::PermissionDenied => "The system is blocking the microphone.",
            Self::NoDevice => "The microphone was not found.",
            Self::Busy => "Another app is using the microphone.",
            Self::Disconnected => "The microphone was disconnected.",
            Self::Interrupted => "Some audio was lost. Please dictate again.",
            Self::Other(message) => return write!(f, "The microphone failed: {message}"),
        })
    }
}

impl std::error::Error for AudioError {}

impl From<cpal::Error> for AudioError {
    fn from(e: cpal::Error) -> Self {
        match e.kind() {
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::DeviceBusy => Self::Busy,
            ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => Self::Disconnected,
            _ => Self::Other(e.to_string()),
        }
    }
}

#[derive(Debug)]
pub struct Recording {
    /// Mono, 16 kHz, without the parts taken by `Capture::commit`. Empty if
    /// nothing was said in the rest.
    pub samples: Vec<f32>,
    /// Whether anything was said in the whole session.
    pub had_speech: bool,
}

#[derive(Debug)]
pub enum AudioEvent {
    /// The first audio arrived.
    Ready,
    /// Loudness from 0 to 1, about 25 times a second.
    Level(f32),
    LimitReached,
    /// The speaker paused. Holds everything said since the last commit, and its
    /// end counted from the start of the session.
    Paused {
        samples: Vec<f32>,
        end: usize,
    },
    /// Answers `Capture::snapshot` with everything said since the last commit.
    Snapshot(Vec<f32>),
    /// The speaker went on after `Paused`.
    Resumed,
    /// The speaker has paused long enough, or never started. Sent once.
    SpeechEnded,
    /// Sent once after `stop`; no event follows it.
    Finished(Recording),
    /// Capture ended; no event follows it.
    Failed(AudioError),
}

enum Control {
    Stop,
    Commit(usize),
    Snapshot,
}

/// Half a second of new sound makes another look worthwhile.
const SNAPSHOT_STEP: usize = SAMPLE_RATE as usize / 2;

/// A running recording. Dropping it discards the audio and frees the device.
pub struct Capture {
    control: Sender<Control>,
}

impl Capture {
    /// With `pause`, reports when the speaker has been quiet for that long.
    /// `skip` at the start is recorded, but does not count as speech.
    /// Returns at once; `on_event` runs on the capture thread.
    pub fn start(
        source: Source,
        limit: Duration,
        pause: Option<Duration>,
        skip: Duration,
        mut on_event: impl FnMut(AudioEvent) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, control) = channel();
        thread::Builder::new()
            .name("voxrilo-audio".into())
            .spawn(move || {
                let last = match run(source, limit, pause, skip, &control, &mut on_event) {
                    Ok(Some(recording)) => AudioEvent::Finished(recording),
                    Ok(None) => return,
                    Err(e) => AudioEvent::Failed(e),
                };
                on_event(last);
            })?;
        Ok(Self { control: sender })
    }

    /// Ends the recording; `Finished` follows shortly.
    pub fn stop(&self) {
        // The thread is gone only if it already reported a failure.
        let _ = self.control.send(Control::Stop);
    }

    /// Asks for one `Snapshot`, sent once there is new speech to look at.
    pub fn snapshot(&self) {
        let _ = self.control.send(Control::Snapshot);
    }

    /// Leaves out everything before `end` from the final recording, because the
    /// caller has recognized it already.
    pub fn commit(&self, end: usize) {
        let _ = self.control.send(Control::Commit(end));
    }
}

pub fn input_devices() -> Vec<String> {
    let Ok(devices) = cpal::default_host().input_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devices
        .filter_map(|d| Some(d.description().ok()?.name().to_owned()))
        .collect();
    names.dedup();
    names
}

/// Written by the audio callbacks, read by the capture thread.
#[derive(Default)]
struct Health {
    overflowed: AtomicBool,
    glitched: AtomicBool,
    /// 0 while healthy, else an `AudioError` code.
    failure: AtomicU8,
}

impl Health {
    fn fail(&self, kind: ErrorKind) {
        match kind {
            // The stream keeps running after these.
            ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {}
            ErrorKind::Xrun => self.glitched.store(true, Ordering::Relaxed),
            ErrorKind::PermissionDenied => self.failure.store(2, Ordering::Relaxed),
            _ => self.failure.store(1, Ordering::Relaxed),
        }
    }

    fn check(&self, settled: bool) -> Result<(), AudioError> {
        match self.failure.load(Ordering::Relaxed) {
            0 => {}
            2 => return Err(AudioError::PermissionDenied),
            _ => return Err(AudioError::Disconnected),
        }
        let glitched = self.glitched.swap(false, Ordering::Relaxed);
        if self.overflowed.load(Ordering::Relaxed) || (glitched && settled) {
            return Err(AudioError::Interrupted);
        }
        Ok(())
    }
}

/// Keeps the source alive for the length of a session.
enum Running {
    Device(#[allow(dead_code, reason = "dropping the stream closes the device")] cpal::Stream),
    Fixture {
        samples: Vec<f32>,
        sent: usize,
        started: Instant,
        out: Producer<f32>,
    },
}

fn run(
    source: Source,
    limit: Duration,
    pause: Option<Duration>,
    skip: Duration,
    control: &Receiver<Control>,
    on_event: &mut impl FnMut(AudioEvent),
) -> Result<Option<Recording>, AudioError> {
    let health = Arc::new(Health::default());
    let (mut running, mut ring, rate) = open(source, &health)?;
    let mut resampler = Resampler::new(rate);
    let limit_samples = limit.as_secs() as usize * SAMPLE_RATE as usize;
    let mut input = Vec::with_capacity(rate as usize / 4);
    // Grows as needed; bounded by the recording limit.
    let mut samples = Vec::with_capacity(30 * SAMPLE_RATE as usize);
    let opened = Instant::now();
    let mut first_audio: Option<Instant> = None;
    let mut last_audio = opened;
    let mut metered = 0;
    let mut stopping: Option<Instant> = None;
    let mut limit_reported = false;
    let skip = skip.as_millis() as usize * SAMPLE_RATE as usize / 1000;
    let mut turns = EndDetector::new(pause, skip);
    let spoken = |samples: &[f32], from: usize| {
        speech::contains_speech(&samples[from.max(skip).min(samples.len())..])
    };
    // Samples before this are already being recognized.
    let mut segment = 0;
    let mut snapshot_wanted = false;
    let mut looked_at = 0;
    let mut quiet = false;

    let mut diag = (Instant::now(), Duration::ZERO, Duration::ZERO);
    loop {
        let gap = diag.0.elapsed();
        if gap > diag.1 {
            diag.1 = gap;
            diag.2 = opened.elapsed();
        }
        diag.0 = Instant::now();
        match control.recv_timeout(TICK) {
            Ok(Control::Stop) => stopping = stopping.or(Some(Instant::now())),
            Ok(Control::Commit(end)) => segment = end,
            Ok(Control::Snapshot) => snapshot_wanted = true,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
        if let Running::Fixture {
            samples,
            sent,
            started,
            out,
        } = &mut running
        {
            play_fixture(samples, sent, *started, rate, out);
        }
        let mut turn = None;
        drain(&mut ring, &mut input);
        let now = Instant::now();
        if !input.is_empty() {
            last_audio = now;
            let before = samples.len();
            resampler.process(&input, &mut samples);
            turn = turns.push(&samples[before..]);
        }
        let settled = first_audio.is_some_and(|at| now - at > SETTLING);
        health.check(settled)?;

        if first_audio.is_none() {
            if input.is_empty() {
                if now - opened > START_TIMEOUT {
                    return Err(AudioError::Other("no sound arrived".into()));
                }
                continue;
            }
            first_audio = Some(now);
            on_event(AudioEvent::Ready);
        } else if now - last_audio > STALL_TIMEOUT {
            return Err(AudioError::Disconnected);
        }

        match turn {
            Some(Turn::Paused) => {
                quiet = true;
                if spoken(&samples, segment) {
                    on_event(AudioEvent::Paused {
                        samples: samples[segment..].to_vec(),
                        end: samples.len(),
                    });
                }
            }
            Some(Turn::Resumed) => {
                quiet = false;
                on_event(AudioEvent::Resumed);
            }
            Some(Turn::Ended) => on_event(AudioEvent::SpeechEnded),
            None => {}
        }

        if snapshot_wanted && !quiet && samples.len() >= looked_at + SNAPSHOT_STEP {
            looked_at = samples.len();
            if spoken(&samples, segment) {
                snapshot_wanted = false;
                on_event(AudioEvent::Snapshot(samples[segment..].to_vec()));
            }
        }

        // After a pause there is no last syllable to wait for.
        if stopping.is_some_and(|at| quiet || now - at >= TAIL) {
            break;
        }
        if samples.len() >= limit_samples {
            samples.truncate(limit_samples);
            metered = metered.min(samples.len());
            if !limit_reported {
                limit_reported = true;
                on_event(AudioEvent::LimitReached);
            }
        }
        if samples.len() - metered >= SAMPLE_RATE as usize / 25 {
            on_event(AudioEvent::Level(speech::meter_level(&samples[metered..])));
            metered = samples.len();
        }
    }
    eprintln!(
        "DIAG audio {} ms, open for {} ms, stop {:?} ago, quiet {quiet}, longest gap {:?} at {:?}, segment {segment}",
        samples.len() / 16,
        opened.elapsed().as_millis(),
        stopping.map(|s| s.elapsed()),
        diag.1,
        diag.2
    );
    // Close the device before the CPU-heavy part starts.
    drop(running);
    resampler.finish(&mut samples);
    // The last piece can be long if this thread had to wait for its turn.
    samples.truncate(limit_samples);
    let mut samples = samples.split_off(segment.min(samples.len()));
    if !speech::contains_speech(&samples[skip.saturating_sub(segment).min(samples.len())..]) {
        samples.clear();
    }
    let had_speech = segment > 0 || !samples.is_empty();
    Ok(Some(Recording {
        samples,
        had_speech,
    }))
}

fn drain(ring: &mut Consumer<f32>, into: &mut Vec<f32>) {
    into.clear();
    if let Ok(chunk) = ring.read_chunk(ring.slots()) {
        into.extend(chunk);
    }
}

fn play_fixture(
    samples: &[f32],
    sent: &mut usize,
    started: Instant,
    rate: u32,
    out: &mut Producer<f32>,
) {
    let due = (started.elapsed().as_secs_f64() * f64::from(rate)) as usize;
    while *sent < due && out.push(samples.get(*sent).copied().unwrap_or(0.0)).is_ok() {
        *sent += 1;
    }
}

fn open(source: Source, health: &Arc<Health>) -> Result<(Running, Consumer<f32>, u32), AudioError> {
    let name = match source {
        Source::Fixture { samples, rate } => {
            let (out, ring) = RingBuffer::new(rate as usize * 2);
            let running = Running::Fixture {
                samples,
                sent: 0,
                started: Instant::now(),
                out,
            };
            return Ok((running, ring, rate));
        }
        Source::Device(name) => name,
    };
    let host = cpal::default_host();
    let device = if name.is_empty() {
        host.default_input_device()
    } else {
        host.input_devices()?
            .find(|d| d.description().is_ok_and(|d| d.name() == name))
    }
    .ok_or(AudioError::NoDevice)?;
    #[cfg(target_os = "macos")]
    crate::permission::ask()?;
    let supported = device.default_input_config()?;
    let format = supported.sample_format();
    let config = supported.config();
    let rate = config.sample_rate;
    // Two seconds: the capture thread empties it every 20 ms.
    let (out, ring) = RingBuffer::new(rate as usize * 2);
    let health = Arc::clone(health);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, out, health),
        SampleFormat::I16 => build::<i16>(&device, config, out, health),
        SampleFormat::I32 => build::<i32>(&device, config, out, health),
        SampleFormat::U16 => build::<u16>(&device, config, out, health),
        SampleFormat::U8 => build::<u8>(&device, config, out, health),
        other => return Err(AudioError::Other(format!("unsupported format {other}"))),
    }?;
    stream.play()?;
    Ok((Running::Device(stream), ring, rate))
}

fn build<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut out: Producer<f32>,
    health: Arc<Health>,
) -> Result<cpal::Stream, cpal::Error>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let on_error = Arc::clone(&health);
    device.build_input_stream(
        config,
        // Real-time: no allocation, locking or I/O in here.
        move |data: &[T], _| {
            for frame in data.chunks_exact(channels) {
                let sum: f32 = frame.iter().map(|&s| f32::from_sample_(s)).sum();
                if out.push(sum / channels as f32).is_err() {
                    health.overflowed.store(true, Ordering::Relaxed);
                    return;
                }
            }
        },
        move |e| on_error.fail(e.kind()),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    fn fixture(limit: Duration) -> (Capture, Receiver<AudioEvent>) {
        let samples = (0..48_000)
            .map(|i| (i as f32 * 0.05).sin() * 0.3 * ((i / 6000) % 2) as f32)
            .collect();
        let (tx, rx) = channel();
        let source = Source::Fixture {
            samples,
            rate: 48_000,
        };
        (
            Capture::start(source, limit, None, Duration::ZERO, move |e| {
                drop(tx.send(e))
            })
            .unwrap(),
            rx,
        )
    }

    #[test]
    fn recording_is_delivered_once_after_stop() {
        let (capture, events) = fixture(Duration::from_secs(60));
        assert!(matches!(events.recv_timeout(WAIT), Ok(AudioEvent::Ready)));
        // Ten level reports mean 0.4 s of audio has been captured.
        for _ in 0..10 {
            assert!(matches!(
                events.recv_timeout(WAIT),
                Ok(AudioEvent::Level(_))
            ));
        }
        capture.stop();
        capture.stop();
        let finished: Vec<_> = events
            .iter()
            .filter(|e| matches!(e, AudioEvent::Finished(_) | AudioEvent::Failed(_)))
            .collect();
        let [AudioEvent::Finished(recording)] = finished.as_slice() else {
            panic!("{finished:?}");
        };
        assert!(recording.had_speech);
        assert!(recording.samples.len() >= 6_400);
    }

    #[test]
    fn dropping_a_capture_ends_it_without_a_result() {
        let (capture, events) = fixture(Duration::from_secs(60));
        assert!(matches!(events.recv_timeout(WAIT), Ok(AudioEvent::Ready)));
        drop(capture);
        // The iterator ends only when the capture thread has finished.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, AudioEvent::Finished(_) | AudioEvent::Failed(_)))
        );
    }

    #[test]
    fn length_limit_is_reported_once_and_bounds_memory() {
        let (capture, events) = fixture(Duration::from_secs(1));
        let limit = events
            .iter()
            .find(|e| matches!(e, AudioEvent::LimitReached));
        assert!(limit.is_some());
        capture.stop();
        let rest: Vec<_> = events.iter().collect();
        assert!(!rest.iter().any(|e| matches!(e, AudioEvent::LimitReached)));
        let Some(AudioEvent::Finished(recording)) = rest.last() else {
            panic!("{rest:?}")
        };
        assert!(recording.samples.len() <= 16_000);
    }

    #[test]
    fn unknown_device_is_an_error() {
        let (tx, rx) = channel();
        let source = Source::Device("No such microphone".into());
        let _capture = Capture::start(source, WAIT, None, Duration::ZERO, move |e| {
            drop(tx.send(e))
        })
        .unwrap();
        assert!(matches!(
            rx.recv_timeout(WAIT),
            Ok(AudioEvent::Failed(AudioError::NoDevice))
        ));
    }
}
