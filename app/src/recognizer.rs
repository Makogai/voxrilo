use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};
use voxrilo_asr::{EngineError, Transcript, Whisper};

pub struct Request {
    pub model: ModelChoice,
    /// Mono, 16 kHz.
    pub samples: Vec<f32>,
    pub language: String,
    pub threads: usize,
    pub abort: Arc<AtomicBool>,
}

/// What has to be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub path: PathBuf,
    pub graphics_card: bool,
}

enum Job {
    Warm(ModelChoice),
    /// The session is over; the model may stay this long.
    Release(Duration),
    Transcribe(u64, Request),
}

/// Owns the speech model on a thread of its own, and frees it when unused.
pub struct Recognizer {
    jobs: Sender<Job>,
}

impl Recognizer {
    /// `on_result` runs on the worker thread with the id of the request. The
    /// model stays loaded until `release`.
    pub fn new(
        on_result: impl Fn(u64, Result<Transcript, EngineError>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (jobs, incoming) = channel();
        thread::Builder::new()
            .name("voxrilo-speech".into())
            .spawn(move || work(&incoming, on_result))?;
        Ok(Self { jobs })
    }

    /// Starts loading while the user is still speaking.
    pub fn warm(&self, model: ModelChoice) {
        self.send(Job::Warm(model));
    }

    pub fn release(&self, keep: Duration) {
        self.send(Job::Release(keep));
    }

    pub fn transcribe(&self, id: u64, request: Request) {
        self.send(Job::Transcribe(id, request));
    }

    fn send(&self, job: Job) {
        // The worker ends only when `self` is dropped.
        let _ = self.jobs.send(job);
    }
}

fn work(jobs: &Receiver<Job>, on_result: impl Fn(u64, Result<Transcript, EngineError>)) {
    let born = Instant::now();
    let mut loaded: Option<(ModelChoice, Whisper)> = None;
    let mut unload_at: Option<Instant> = None;
    loop {
        let job = match unload_at {
            // Blocks without waking up while there is nothing to do.
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => jobs.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match job {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                loaded = None;
                unload_at = None;
            }
            Ok(Job::Warm(model)) => {
                unload_at = None;
                // A failure is reported when the text is due.
                eprintln!("DIAG {:?} warm", born.elapsed());
                let _ = ensure(&mut loaded, model);
                eprintln!("DIAG {:?} warm done", born.elapsed());
            }
            Ok(Job::Release(keep)) => {
                unload_at = loaded.as_ref().map(|_| Instant::now() + keep);
            }
            Ok(Job::Transcribe(id, r)) => {
                let mut transcribe = |model| {
                    ensure(&mut loaded, model)
                        .and_then(|m| m.transcribe(&r.samples, &r.language, r.threads, &r.abort))
                };
                let mut result = transcribe(r.model.clone());
                eprintln!(
                    "DIAG {:?} job {id}: {} ms, {:?}",
                    born.elapsed(),
                    r.samples.len() / 16,
                    result.as_ref().map(|r| &r.text)
                );
                if r.samples.len() > 60_000 && matches!(&result, Ok(t) if t.text.len() < 25) {
                    let loud: Vec<i32> = r
                        .samples
                        .chunks(8000)
                        .map(|c| {
                            ((c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()
                                * 1000.0) as i32
                        })
                        .collect();
                    eprintln!("DIAG BAD loudness {loud:?}");
                    let _ = std::fs::write(
                        "/tmp/bad.f32",
                        r.samples
                            .iter()
                            .flat_map(|s| s.to_le_bytes())
                            .collect::<Vec<_>>(),
                    );
                    for _ in 0..3 {
                        eprintln!(
                            "DIAG again {:?}",
                            transcribe(r.model.clone()).map(|r| r.text)
                        );
                    }
                    let mut plain = Whisper::load(&r.model.path, false).unwrap();
                    let again = plain.transcribe(&r.samples, &r.language, 3, &r.abort);
                    eprintln!("DIAG cpu {:?}", again.map(|r| r.text));
                    let mut fresh = Whisper::load(&r.model.path, true).unwrap();
                    let again = fresh.transcribe(&r.samples, &r.language, 3, &r.abort);
                    eprintln!("DIAG fresh {:?}", again.map(|r| r.text));
                }
                if r.model.graphics_card && matches!(result, Err(EngineError::Failed(_))) {
                    // The card may be lost or full. The sentence must not be.
                    result = transcribe(ModelChoice {
                        graphics_card: false,
                        ..r.model
                    });
                }
                unload_at = None;
                on_result(id, result);
            }
        }
    }
}

fn ensure(
    loaded: &mut Option<(ModelChoice, Whisper)>,
    wanted: ModelChoice,
) -> Result<&mut Whisper, EngineError> {
    if loaded.as_ref().is_none_or(|(have, _)| *have != wanted) {
        // Free the old model first: two at once could exhaust memory.
        *loaded = None;
        let engine = Whisper::load(&wanted.path, wanted.graphics_card)?;
        return Ok(&mut loaded.insert((wanted, engine)).1);
    }
    loaded
        .as_mut()
        .map(|(_, engine)| engine)
        .ok_or(EngineError::ModelNotLoaded)
}
