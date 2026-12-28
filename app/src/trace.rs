use std::{fs::File, io::Write, path::Path, time::Instant};

/// Optional log of step timings for measurements. Callers pass fixed step
/// names only, so dictated text cannot end up in it.
pub struct Trace {
    file: Option<File>,
    started: Instant,
}

impl Trace {
    pub fn new(path: Option<&Path>, started: Instant) -> std::io::Result<Self> {
        Ok(Self {
            file: path.map(File::create).transpose()?,
            started,
        })
    }

    pub fn step(&mut self, name: &'static str) {
        if let Some(file) = &mut self.file {
            // Losing a measurement must not disturb dictation.
            let _ = writeln!(file, "{}\t{name}", self.started.elapsed().as_micros());
        }
    }
}
