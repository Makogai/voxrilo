//! Measures speed and word error rate over a list of clips.
//!
//! benchmark <model.bin> <list.tsv> <window>... [--threads N] [--auto] [--gpu] [--show]
//!
//! Each list line holds: WAV path, language code, reference text (tab separated).
//! A window is the encoder length in 20 ms steps: 0 for the full 30 s, or
//! `+N` for the length of the clip plus N.

mod shared;

use shared::{distance, normalize, read_clips};
use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
use voxrilo_asr::{SAMPLE_RATE, Whisper, default_threads};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let at = args.iter().position(|a| a == name);
        at.map(|at| args.remove(at)).is_some()
    };
    let (auto, show, gpu) = (flag("--auto"), flag("--show"), flag("--gpu"));
    let mut threads = default_threads();
    if let Some(at) = args.iter().position(|a| a == "--threads") {
        threads = args[at + 1].parse().expect("thread count");
        args.drain(at..at + 2);
    }
    let started = Instant::now();
    let mut engine = Whisper::load(Path::new(&args[0]), gpu).expect("model");
    println!(
        "model loaded in {} ms, {threads} threads",
        started.elapsed().as_millis()
    );

    let clips = read_clips(&args[1]);

    for window in &args[2..] {
        let mut languages: Vec<_> = clips.iter().map(|c| c.language.as_str()).collect();
        languages.dedup();
        for lang in languages {
            let (mut errors, mut words, mut audio, mut times) = (0, 0, 0.0, Vec::new());
            for clip in clips.iter().filter(|c| c.language == lang) {
                let samples = &clip.samples;
                let steps = (samples.len() / 320) as i32;
                let size = match window.strip_prefix('+') {
                    Some(extra) => (steps + extra.parse::<i32>().unwrap()).min(1500),
                    None => window.parse().unwrap(),
                };
                let started = Instant::now();
                let spoken = if auto { "auto" } else { lang };
                let result = engine
                    .transcribe_with_window(samples, spoken, threads, size, &AtomicBool::new(false))
                    .expect("transcription");
                times.push(started.elapsed().as_secs_f64());
                audio += samples.len() as f64 / f64::from(SAMPLE_RATE);
                let (said, expected) = (normalize(&result.text), &clip.reference);
                let wrong = distance(&said, expected);
                errors += wrong;
                words += expected.len();
                if show {
                    println!(
                        "  [{} {wrong}/{}] {}",
                        result.language,
                        expected.len(),
                        result.text
                    );
                }
            }
            let total: f64 = times.iter().sum();
            times.sort_by(f64::total_cmp);
            println!(
                "window {window:>5} {lang}: WER {:4.1}%  median {:.2} s  worst {:.2} s  {:.1}x real time",
                100.0 * errors as f64 / words as f64,
                times[times.len() / 2],
                times[times.len() - 1],
                audio / total,
            );
        }
    }
}
