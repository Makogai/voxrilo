//! Measures how long the default microphone takes to deliver sound.
//! Nothing is stored: every recording is discarded.

use std::{
    sync::mpsc::channel,
    time::{Duration, Instant},
};
use voxrilo_audio::{AudioEvent, Capture, Source, input_devices};

fn main() {
    println!("devices: {:?}", input_devices());
    for _ in 0..10 {
        let (tx, rx) = channel();
        let started = Instant::now();
        let source = Source::Device(String::new());
        let capture = Capture::start(
            source,
            Duration::from_secs(5),
            None,
            Duration::ZERO,
            move |e| {
                let _ = tx.send(e);
            },
        )
        .expect("capture thread");
        match rx.recv() {
            Ok(AudioEvent::Ready) => println!("ready after {} ms", started.elapsed().as_millis()),
            other => println!("{other:?}"),
        }
        drop(capture);
        std::thread::sleep(Duration::from_millis(300));
    }
}
