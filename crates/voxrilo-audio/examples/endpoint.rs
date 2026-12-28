//! Checks automatic stopping on real clips: endpoint <pause ms> <file.wav>...
//! Each clip gets three seconds of its own quietest sound appended.

use std::{path::Path, time::Duration};
use voxrilo_audio::{EndDetector, Resampler, SAMPLE_RATE, Turn, read_wav};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pause = Duration::from_millis(args[0].parse().expect("milliseconds"));
    let (mut early, mut missed) = (0, 0);
    for path in &args[1..] {
        let (input, rate) = read_wav(Path::new(path)).expect(path);
        let mut samples = Vec::new();
        Resampler::new(rate).process(&input, &mut samples);
        let spoken = samples.len();
        let energy = |part: &&[f32; 1600]| part.iter().map(|s| s * s).sum::<f32>();
        let quietest = samples
            .as_chunks::<1600>()
            .0
            .iter()
            .min_by(|a, b| energy(a).total_cmp(&energy(b)))
            .expect("clip too short")
            .to_vec();
        samples.extend(quietest.iter().cycle().take(3 * SAMPLE_RATE as usize));
        let mut detector = EndDetector::new(Some(pause), 0);
        let end = samples
            .chunks(320)
            .position(|p| detector.push(p) == Some(Turn::Ended));
        match end.map(|i| (i + 1) * 320) {
            None => missed += 1,
            // Clips end in silence, so an end inside the clip may still be right.
            Some(at) if at < spoken => {
                early += 1;
                println!(
                    "{path}: ended at {:.1} s of {:.1} s",
                    at as f32 / SAMPLE_RATE as f32,
                    spoken as f32 / SAMPLE_RATE as f32
                );
            }
            Some(_) => {}
        }
    }
    println!(
        "pause {pause:?}: {} clips, {early} ended inside, {missed} never ended",
        args.len() - 1
    );
}
