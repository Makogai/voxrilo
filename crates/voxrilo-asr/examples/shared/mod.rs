//! Clip lists and word error counting for the examples.

use std::path::Path;
use voxrilo_audio::{Resampler, read_wav};

pub struct Clip {
    pub samples: Vec<f32>,
    pub language: String,
    pub reference: Vec<String>,
}

/// Each line holds: WAV path, language code, reference text (tab separated).
pub fn read_clips(list: &str) -> Vec<Clip> {
    let list = std::fs::read_to_string(list).expect("clip list");
    list.lines()
        .map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            let (input, rate) = read_wav(Path::new(fields[0])).expect(fields[0]);
            let mut samples = Vec::new();
            let mut resampler = Resampler::new(rate);
            resampler.process(&input, &mut samples);
            resampler.finish(&mut samples);
            Clip {
                samples,
                language: fields[1].into(),
                reference: normalize(fields[2]),
            }
        })
        .collect()
}

/// Lowercase words without punctuation, in Latin script.
pub fn normalize(text: &str) -> Vec<String> {
    const CYRILLIC: &str = "абвгдђежзијклљмнњопрстћуфхцчџш";
    const LATIN: [&str; 30] = [
        "a", "b", "v", "g", "d", "đ", "e", "ž", "z", "i", "j", "k", "l", "lj", "m", "n", "nj", "o",
        "p", "r", "s", "t", "ć", "u", "f", "h", "c", "č", "dž", "š",
    ];
    let latin: String = text
        .to_lowercase()
        .chars()
        .map(|c| match CYRILLIC.chars().position(|x| x == c) {
            Some(i) => LATIN[i].to_owned(),
            None => c.to_string(),
        })
        .collect();
    latin
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn distance(a: &[String], b: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}
