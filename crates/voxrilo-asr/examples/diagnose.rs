//! Temporary: compares the first recognitions on Metal with the processor.
use std::{path::Path, sync::atomic::AtomicBool, time::Instant};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let b = std::fs::read(&a[2]).unwrap();
    let at = b.windows(4).position(|w| w == b"data").unwrap() + 8;
    let s: Vec<f32> = b[at..]
        .chunks_exact(2)
        .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
        .collect();
    let t = Instant::now();
    let mut w = voxrilo_asr::Whisper::load(Path::new(&a[1]), a[3] == "gpu").unwrap();
    println!(
        "loaded {:?} {}",
        t.elapsed(),
        voxrilo_asr::graphics_card().unwrap_or_default()
    );
    for ms in [5000, 4200, 4400, 5000, 4200] {
        let t = Instant::now();
        let r = w.transcribe(&s[..ms * 16], "en", 3, &AtomicBool::new(false));
        println!("{} {ms} {:?} {:?}", a[3], r.map(|r| r.text), t.elapsed());
    }
}
