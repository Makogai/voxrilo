use std::{fs, io, path::Path};

/// Reads a 16-bit PCM WAV file as mono samples and their rate. This is for
/// fixtures and benchmarks, not a general decoder.
pub fn read_wav(path: &Path) -> io::Result<(Vec<f32>, u32)> {
    parse(&fs::read(path)?)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected a 16-bit PCM WAV file"))
}

fn parse(bytes: &[u8]) -> Option<(Vec<f32>, u32)> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut format = None;
    let mut at = 12;
    loop {
        let size = u32_at(at + 4)? as usize;
        let body = at + 8;
        match bytes.get(at..at + 4)? {
            b"fmt " => {
                if u16_at(body)? != 1 || u16_at(body + 14)? != 16 {
                    return None;
                }
                format = Some((usize::from(u16_at(body + 2)?).max(1), u32_at(body + 4)?));
            }
            b"data" => {
                let (channels, rate) = format?;
                let data = &bytes[body..bytes.len().min(body.checked_add(size)?)];
                let samples = data
                    .chunks_exact(2 * channels)
                    .map(|frame| {
                        let sum: f32 = frame
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|s| f32::from(i16::from_le_bytes(*s)) / 32_768.0)
                            .sum();
                        sum / channels as f32
                    })
                    .collect();
                return (rate > 0).then_some((samples, rate));
            }
            _ => {}
        }
        at = body.checked_add(size)?.checked_add(size % 2)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(channels: u16, samples: &[i16]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0\x01\0".to_vec();
        out.extend(channels.to_le_bytes());
        out.extend(44_100_u32.to_le_bytes());
        out.extend([0; 6]);
        out.extend(16_u16.to_le_bytes());
        out.extend(b"data");
        out.extend((samples.len() as u32 * 2).to_le_bytes());
        out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        out
    }

    #[test]
    fn stereo_is_mixed_to_mono_and_extra_chunks_are_skipped() {
        let (samples, rate) = parse(&wav(2, &[16_384, 0, -16_384, -16_384])).unwrap();
        assert_eq!((samples, rate), (vec![0.25, -0.5], 44_100));
    }

    #[test]
    fn damaged_files_are_rejected_without_panicking() {
        let good = wav(1, &[1, 2, 3]);
        for len in 0..good.len() - 6 {
            let _ = parse(&good[..len]);
        }
        assert!(parse(b"not a wav file at all").is_none());
    }
}
