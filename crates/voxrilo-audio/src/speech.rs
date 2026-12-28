use crate::SAMPLE_RATE;

/// 20 ms, a common analysis frame for speech.
const FRAME: usize = SAMPLE_RATE as usize / 50;
/// Quieter than any usable microphone signal.
const MIN_SPEECH_DB: f32 = -70.0;
/// Speech rises and falls; steady hum and hiss do not.
const ABOVE_FLOOR_DB: f32 = 8.0;
/// Anything this far below the loudest speech is background, however quiet the
/// room is.
const BELOW_PEAK_DB: f32 = 28.0;
/// 120 ms: longer than a click, shorter than "yes".
const MIN_FRAMES: usize = 6;

/// Whether a recording contains anything worth recognizing. Whisper invents
/// text for silence, so silence must never reach it.
pub fn contains_speech(samples: &[f32]) -> bool {
    let levels: Vec<f32> = samples
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|f| rms_db(f))
        .collect();
    if levels.len() < MIN_FRAMES {
        return false;
    }
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let peak = sorted[sorted.len() * 97 / 100];
    let threshold = threshold(floor, peak);
    levels.iter().filter(|&&level| level > threshold).count() >= MIN_FRAMES
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// A short pause after speech: worth recognizing already. Follows another
    /// one directly if the words between them came in one block.
    Paused,
    /// Speech went on after `Paused`.
    Resumed,
    /// The pause became long enough to end the session, or nobody ever spoke.
    /// Reported once.
    Ended,
}

/// Follows, while recording, whether the speaker is still going.
pub struct EndDetector {
    /// `None` never ends the session.
    end_frames: Option<usize>,
    /// Samples left to ignore.
    skip: usize,
    paused: bool,
    ended: bool,
    /// Frames seen at each level, in whole decibels below full scale.
    levels: [u32; 128],
    frames: usize,
    speech_frames: usize,
    /// Frames since the last one that sounded like speech.
    quiet: usize,
    rest: Vec<f32>,
}

/// 400 ms: longer than the gaps inside a sentence.
const PAUSE_FRAMES: usize = 20;
/// Ends a session in which nobody speaks, so the microphone does not stay open.
const NOBODY_SPEAKS: usize = 10 * 50;

impl EndDetector {
    /// `skip` samples at the start are not judged.
    pub fn new(end_after: Option<std::time::Duration>, skip: usize) -> Self {
        Self {
            end_frames: end_after.map(|d| (d.as_millis() / 20).max(1) as usize),
            skip,
            paused: false,
            ended: false,
            levels: [0; 128],
            frames: 0,
            speech_frames: 0,
            quiet: 0,
            rest: Vec::with_capacity(FRAME),
        }
    }

    /// Takes the next samples and returns what changed, if anything.
    pub fn push(&mut self, samples: &[f32]) -> Option<Turn> {
        let skipped = self.skip.min(samples.len());
        self.skip -= skipped;
        let samples = &samples[skipped..];
        self.rest.extend_from_slice(samples);
        let whole = self.rest.len() / FRAME * FRAME;
        let spoken_before = self.speech_frames;
        for start in (0..whole).step_by(FRAME) {
            let level = rms_db(&self.rest[start..start + FRAME]);
            self.count(level);
        }
        self.rest.drain(..whole);
        let spoke = self.speech_frames >= MIN_FRAMES;
        let paused = spoke && self.quiet >= PAUSE_FRAMES;
        let new_words = self.speech_frames > spoken_before;
        if paused != self.paused || (paused && new_words) {
            self.paused = paused;
            return Some(if paused { Turn::Paused } else { Turn::Resumed });
        }
        let limit = if spoke {
            self.end_frames?
        } else {
            NOBODY_SPEAKS.max(self.end_frames?)
        };
        let waited = if spoke { self.quiet } else { self.frames };
        (waited >= limit && !std::mem::replace(&mut self.ended, true)).then_some(Turn::Ended)
    }

    fn count(&mut self, level: f32) {
        self.levels[(-level).clamp(0.0, 127.0) as usize] += 1;
        self.frames += 1;
        if level > threshold(self.level_above(10), self.level_above(97)) {
            self.speech_frames += 1;
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }
    }

    /// The level that `percent` of all frames stay below.
    fn level_above(&self, percent: usize) -> f32 {
        let mut left = (self.frames * percent / 100) as u32;
        for (below, &count) in self.levels.iter().enumerate().rev() {
            if count > left {
                return -(below as f32);
            }
            left -= count;
        }
        0.0
    }
}

fn threshold(floor: f32, peak: f32) -> f32 {
    MIN_SPEECH_DB
        .max(floor + ABOVE_FLOOR_DB)
        .max(peak - BELOW_PEAK_DB)
}

/// Level for the indicator, from 0 (quiet) to 1 (loud).
pub fn meter_level(samples: &[f32]) -> f32 {
    ((rms_db(samples) + 55.0) / 40.0).clamp(0.0, 1.0)
}

fn rms_db(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return -120.0;
    }
    let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
    10.0 * power.max(1e-12).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seconds: f32, amplitude: f32) -> Vec<f32> {
        let mut seed = 1_u32;
        (0..(seconds * SAMPLE_RATE as f32) as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
            })
            .collect()
    }

    #[test]
    fn silence_and_steady_noise_are_not_speech() {
        assert!(!contains_speech(&[]));
        assert!(!contains_speech(&vec![0.0; 32_000]));
        assert!(!contains_speech(&noise(3.0, 0.001)));
        assert!(!contains_speech(&noise(3.0, 0.1)));
    }

    #[test]
    fn a_single_click_is_not_speech() {
        let mut samples = noise(2.0, 0.0005);
        samples[16_000..16_400].fill(0.8);
        assert!(!contains_speech(&samples));
    }

    #[test]
    fn a_short_quiet_word_over_noise_is_speech() {
        let mut samples = noise(2.0, 0.001);
        for (i, s) in samples[12_000..16_000].iter_mut().enumerate() {
            *s += (i as f32 * 0.08).sin() * 0.02;
        }
        assert!(contains_speech(&samples));
    }

    /// Seconds until the detector reports the end, fed 10 ms at a time.
    fn ends_after(samples: &[f32], pause_ms: u64) -> Option<f32> {
        let mut detector = EndDetector::new(Some(std::time::Duration::from_millis(pause_ms)), 0);
        let at = samples
            .chunks(160)
            .position(|part| detector.push(part) == Some(Turn::Ended))?;
        Some((at + 1) as f32 / 100.0)
    }

    /// Syllables of 200 ms with 100 ms between them, over quiet noise.
    fn talk(seconds: f32) -> Vec<f32> {
        let mut samples = noise(seconds, 0.001);
        for (i, s) in samples.iter_mut().enumerate() {
            if i % 4800 < 3200 {
                *s += (i as f32 * 0.08).sin() * 0.05;
            }
        }
        samples
    }

    #[test]
    fn end_is_reported_one_pause_after_the_last_word() {
        let samples = [noise(0.5, 0.001), talk(3.0), noise(3.0, 0.001)].concat();
        let end = ends_after(&samples, 1200).unwrap();
        assert!((4.5..4.85).contains(&end), "{end}");
    }

    #[test]
    fn thinking_pauses_shorter_than_the_limit_do_not_end_it() {
        let samples = [talk(2.0), noise(0.9, 0.001), talk(2.0)].concat();
        assert_eq!(ends_after(&samples, 1200), None);
    }

    #[test]
    fn a_sound_in_the_skipped_start_is_not_speech() {
        let mut samples = noise(4.0, 0.001);
        for (i, s) in samples[1600..6400].iter_mut().enumerate() {
            *s += (i as f32 * 0.3).sin() * 0.2;
        }
        let limit = Some(std::time::Duration::from_millis(1200));
        let turns = |skip| {
            let mut detector = EndDetector::new(limit, skip);
            let parts = samples.chunks(160);
            parts.filter_map(|p| detector.push(p)).count()
        };
        assert!(turns(0) > 0);
        assert_eq!(turns(7200), 0);
    }

    #[test]
    fn a_pause_and_its_end_are_reported_in_order() {
        let samples = [talk(2.0), noise(0.9, 0.001), talk(2.0), noise(2.0, 0.001)].concat();
        let mut detector = EndDetector::new(Some(std::time::Duration::from_millis(1200)), 0);
        let turns: Vec<_> = samples
            .chunks(160)
            .filter_map(|part| detector.push(part))
            .collect();
        assert_eq!(
            turns,
            [Turn::Paused, Turn::Resumed, Turn::Paused, Turn::Ended]
        );
    }

    #[test]
    fn words_between_two_pauses_are_noticed_in_one_block() {
        let first = [talk(2.0), noise(0.6, 0.001)].concat();
        let late = [talk(0.5), noise(0.6, 0.001)].concat();
        let mut detector = EndDetector::new(None, 0);
        assert_eq!(detector.push(&first), Some(Turn::Paused));
        assert_eq!(detector.push(&noise(0.1, 0.001)), None);
        assert_eq!(detector.push(&late), Some(Turn::Paused));
    }

    #[test]
    fn a_slow_start_is_allowed_but_not_endless_silence() {
        assert_eq!(ends_after(&noise(8.0, 0.001), 1200), None);
        let end = ends_after(&noise(12.0, 0.001), 1200).unwrap();
        assert!((9.9..10.1).contains(&end), "{end}");
    }

    #[test]
    fn meter_stays_in_range() {
        assert_eq!(meter_level(&[0.0; 320]), 0.0);
        assert_eq!(meter_level(&[1.0; 320]), 1.0);
    }
}
