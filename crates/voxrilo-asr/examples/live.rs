//! Simulates typing along: word errors and delay for several margins.
//!
//! live <model.bin> <list.tsv> [--show]

mod shared;

use shared::{distance, normalize, read_clips};
use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
use voxrilo_asr::{SAMPLE_RATE, Whisper, default_threads};
use voxrilo_core::live::{LiveText, Stage};

const MARGINS: [usize; 4] = [1, 2, 3, 4];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut engine = Whisper::load(Path::new(&args[0]), false).expect("model");
    let clips = read_clips(&args[1]);
    let show = args.iter().any(|a| a == "--show");
    let mut languages: Vec<_> = clips.iter().map(|c| c.language.as_str()).collect();
    languages.dedup();
    for language in languages {
        let (mut whole, mut words, mut looks) = (0, 0, 0);
        let mut errors = [0; MARGINS.len()];
        let mut first = [0.0; MARGINS.len()];
        let mut count = 0;
        for clip in clips.iter().filter(|c| c.language == language) {
            let mut live = MARGINS.map(LiveText::new);
            let mut typed = MARGINS.map(|_| String::new());
            let mut seen = [None; MARGINS.len()];
            // Seconds since the start of the clip, as in a real session.
            let mut now = 1.0;
            loop {
                let end = (now * SAMPLE_RATE as f64) as usize;
                let last = end >= clip.samples.len();
                let part = &clip.samples[..end.min(clip.samples.len())];
                let started = Instant::now();
                let text = engine
                    .transcribe(part, language, default_threads(), &AtomicBool::new(false))
                    .expect("transcription")
                    .text;
                looks += 1;
                now += started.elapsed().as_secs_f64().max(0.5);
                let stage = if last { Stage::Paused } else { Stage::Speaking };
                for i in 0..MARGINS.len() {
                    typed[i] += &live[i].update(text.trim(), true, stage);
                    if !typed[i].is_empty() {
                        seen[i].get_or_insert(now);
                    }
                }
                if last {
                    whole += distance(&normalize(&text), &clip.reference);
                    break;
                }
            }
            for i in 0..MARGINS.len() {
                errors[i] += distance(&normalize(&typed[i]), &clip.reference);
                first[i] += seen[i].unwrap_or(now);
            }
            if show {
                println!("  {}", typed[1]);
            }
            words += clip.reference.len();
            count += 1;
        }
        let percent = |e: usize| 100.0 * e as f64 / words as f64;
        println!(
            "{language}: at the end {:.1}%, {looks} looks at {count} clips",
            percent(whole)
        );
        for (i, margin) in MARGINS.iter().enumerate() {
            println!(
                "  margin {margin}: WER {:.1}%, first words after {:.1} s",
                percent(errors[i]),
                first[i] / count as f64
            );
        }
    }
}
