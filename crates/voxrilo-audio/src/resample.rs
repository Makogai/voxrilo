use crate::SAMPLE_RATE;
use std::f64::consts::PI;

/// Streaming windowed-sinc resampler to 16 kHz.
///
/// The filter for each output phase is computed once, so processing is a plain
/// dot product per output sample.
pub struct Resampler {
    /// Reduced ratio: `step` input samples per `phases` output samples.
    step: usize,
    phases: usize,
    taps: usize,
    filters: Vec<f32>,
    history: Vec<f32>,
    /// Position of the next output, in units of 1/phases input samples.
    position: usize,
}

const ZERO_CROSSINGS: f64 = 16.0;

impl Resampler {
    pub fn new(input_rate: u32) -> Self {
        let divisor = gcd(input_rate, SAMPLE_RATE);
        let step = (input_rate / divisor) as usize;
        let phases = (SAMPLE_RATE / divisor) as usize;
        // Cut off just below the lower of the two Nyquist limits.
        let cutoff = 0.94 * (f64::from(SAMPLE_RATE) / f64::from(input_rate)).min(1.0);
        let half = (ZERO_CROSSINGS / cutoff).ceil();
        let taps = 2 * half as usize;
        let mut filters = Vec::with_capacity(phases * taps);
        for phase in 0..phases {
            let offset = phase as f64 / phases as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - offset;
                    let window =
                        0.42 + 0.5 * (PI * x / half).cos() + 0.08 * (2.0 * PI * x / half).cos();
                    if x.abs() >= half {
                        0.0
                    } else {
                        sinc(cutoff * x) * window
                    }
                })
                .collect();
            let gain: f64 = row.iter().sum();
            filters.extend(row.iter().map(|v| (v / gain) as f32));
        }
        // Leading zeros centre the first output on the first input sample.
        let history = vec![0.0; half as usize - 1];
        Self {
            step,
            phases,
            taps,
            filters,
            history,
            position: 0,
        }
    }

    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.step == self.phases {
            output.extend_from_slice(input);
            return;
        }
        self.history.extend_from_slice(input);
        loop {
            let start = self.position / self.phases;
            let Some(window) = self.history.get(start..start + self.taps) else {
                break;
            };
            let row = (self.position % self.phases) * self.taps;
            let filter = &self.filters[row..row + self.taps];
            output.push(window.iter().zip(filter).map(|(a, b)| a * b).sum());
            self.position += self.step;
        }
        let used = (self.position / self.phases).min(self.history.len());
        self.history.drain(..used);
        self.position -= used * self.phases;
    }

    /// Emits the samples still held back by the filter.
    pub fn finish(&mut self, output: &mut Vec<f32>) {
        if self.step != self.phases {
            self.process(&vec![0.0; self.taps / 2], output);
        }
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .map(|i| (2.0 * PI * hz * i as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    fn convert(rate: u32, input: &[f32], chunk: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut out = Vec::new();
        for part in input.chunks(chunk) {
            resampler.process(part, &mut out);
        }
        resampler.finish(&mut out);
        out
    }

    #[test]
    fn speech_band_tone_is_preserved_at_every_common_rate() {
        for rate in [8_000, 16_000, 22_050, 44_100, 48_000, 96_000] {
            let out = convert(rate, &tone(rate, 1000.0, 0.5), 441);
            let expected = tone(SAMPLE_RATE, 1000.0, 0.5);
            assert!(
                out.len().abs_diff(expected.len()) <= 2,
                "{rate}: {}",
                out.len()
            );
            let worst = (200..out.len().min(expected.len()) - 200)
                .map(|i| (out[i] - expected[i]).abs())
                .fold(0.0, f32::max);
            assert!(worst < 0.01, "{rate}: error {worst}");
        }
    }

    #[test]
    fn tone_above_nyquist_does_not_alias() {
        let out = convert(48_000, &tone(48_000, 11_000.0, 0.5), 480);
        let peak = out[200..out.len() - 200]
            .iter()
            .fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.002, "{peak}");
    }

    #[test]
    fn chunk_size_does_not_change_the_result() {
        let input = tone(44_100, 440.0, 0.2);
        assert_eq!(convert(44_100, &input, 7), convert(44_100, &input, 5000));
    }
}
