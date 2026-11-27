//! The sound an interval's end makes: a soft two-tone chime, made in code
//! as a 16-bit mono WAV in memory, which `platform::play_wav` plays.

use std::sync::OnceLock;

const RATE: u32 = 22_050;
/// 0.8 seconds.
const SAMPLES: usize = 17_640;
/// Each note's start in seconds and its pitch in hertz: E6, then A6.
const NOTES: [(f32, f32); 2] = [(0.0, 1318.5), (0.16, 1760.0)];
/// Each note's partials as a multiple of its pitch, a share of its level,
/// and how many seconds it takes to fall to 1/e. Higher partials fade
/// faster, as a struck bell's do.
const PARTIALS: [(f32, f32, f32); 3] = [(1.0, 1.0, 0.28), (2.0, 0.25, 0.12), (3.0, 0.08, 0.06)];
/// The loudest a note gets, as a share of full scale.
const LEVEL: f32 = 0.15;
/// Seconds over which a note rises, so it doesn't click.
const ATTACK: f32 = 0.004;
/// Seconds over which the end fades to silence.
const FADE: f32 = 0.05;

/// The chime's WAV file, made once.
pub fn wav() -> &'static [u8] {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| encode(&samples()))
}

fn samples() -> Vec<i16> {
    (0..SAMPLES)
        .map(|n| {
            let t = n as f32 / RATE as f32;
            let left = (SAMPLES - n) as f32 / RATE as f32;
            let fade = (left / FADE).min(1.0);
            let level: f32 = NOTES
                .iter()
                .filter(|(start, _)| t >= *start)
                .map(|(start, pitch)| {
                    let t = t - start;
                    let attack = (t / ATTACK).min(1.0);
                    let partials: f32 = PARTIALS
                        .iter()
                        .map(|(ratio, share, decay)| {
                            share
                                * (-t / decay).exp()
                                * (std::f32::consts::TAU * pitch * ratio * t).sin()
                        })
                        .sum();
                    attack * partials
                })
                .sum();
            (level * LEVEL * fade * f32::from(i16::MAX)).round() as i16
        })
        .collect()
}

fn encode(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    // Two bytes a frame, sixteen bits a sample.
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chime_is_a_wav_of_0_8_seconds_of_16_bit_mono() {
        let wav = wav();
        assert_eq!(wav.len(), 44 + 35_280);
        assert_eq!(
            &wav[..44],
            &[
                b'R', b'I', b'F', b'F', 0xf4, 0x89, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't',
                b' ', 16, 0, 0, 0, 1, 0, 1, 0, 0x22, 0x56, 0, 0, 0x44, 0xac, 0, 0, 2, 0, 16, 0,
                b'd', b'a', b't', b'a', 0xd0, 0x89, 0, 0,
            ]
        );
    }

    #[test]
    fn the_chime_starts_and_ends_silent_and_stays_soft() {
        let samples = samples();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        let loudest = |from: f32, to: f32| {
            let ix = |seconds: f32| ((seconds * RATE as f32) as usize).min(SAMPLES);
            samples[ix(from)..ix(to)]
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap()
        };
        let levels: Vec<u16> = [
            (0.0, 0.1),
            (0.1, 0.16),
            (0.16, 0.26),
            (0.4, 0.5),
            (0.7, 0.8),
        ]
        .into_iter()
        .map(|(from, to)| loudest(from, to) / 1000)
        .collect();
        assert_eq!((samples[0], samples[SAMPLES - 1]), (0, 0));
        assert_eq!(peak, 7911);
        assert_eq!(
            levels,
            vec![5, 3, 7, 3, 1],
            "thousands of 32767: two notes, then a fade"
        );
    }
}
