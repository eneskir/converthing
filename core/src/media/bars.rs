//! What is seen while a sound plays that has no picture of its own: how loud it is from beginning to end, as a row of bars.

use std::array;
use std::ops::ControlFlow;

use crate::error::{Error, Result};

use super::ffmpeg::Input;
use super::score::{self, RATE};

const WIDE: usize = 1920;
const HIGH: usize = 1080;
const COUNT: usize = 96;
/// From the middle of one bar to that of the next, in dots.
const PITCH: f32 = 17.1;
/// Half of the width of a bar, and how round its ends are.
const ROUND: f32 = 4.3;
/// From end to end.
const LOWEST: f32 = 17.0;
const HIGHEST: f32 = 406.0;
const GROUND: f32 = 32.0;
const LIGHT: f32 = 220.0;

/// The bars of a sound as a PAM.
pub fn draw(input: &Input) -> Result<Vec<u8>> {
    heard(input).map(|levels| painted(&levels))
}

/// How loud a sound is from its beginning to its end beside its loudest part, from 0 to 1.
pub fn heard(input: &Input) -> Result<[f32; COUNT]> {
    const PART: usize = RATE as usize / 100;
    // How loud every hundredth of a second is, as nobody knows how long it is before the end.
    let (mut parts, mut sum, mut count) = (Vec::new(), 0.0_f32, 0);
    score::read(input, &mut |samples| {
        for sample in samples {
            sum += sample * sample;
            count += 1;
            if count == PART {
                parts.push(sum / PART as f32);
                (sum, count) = (0.0, 0);
            }
        }
        ControlFlow::Continue(())
    })?;
    if count > 0 {
        parts.push(sum / count as f32);
    }
    if parts.is_empty() { Err(Error::Lacks("sound")) } else { Ok(levels(&parts)) }
}

/// How loud each bar is beside the loudest, from 0 to 1.
fn levels(parts: &[f32]) -> [f32; COUNT] {
    /// Makes quiet parts higher, as an ear hears them.
    const BEND: f32 = 0.7;
    let loud: [f32; COUNT] = array::from_fn(|number| {
        let begin = number * parts.len() / COUNT;
        let own = &parts[begin..((number + 1) * parts.len() / COUNT).max(begin + 1)];
        (own.iter().sum::<f32>() / own.len() as f32).sqrt()
    });
    let loudest = loud.iter().copied().fold(f32::MIN_POSITIVE, f32::max);
    loud.map(|loud| (loud / loudest).powf(BEND))
}

fn painted(levels: &[f32; COUNT]) -> Vec<u8> {
    let mut pam = format!("P7\nWIDTH {WIDE}\nHEIGHT {HIGH}\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n").into_bytes();
    let head = pam.len();
    pam.resize(head + WIDE * HIGH * 3, GROUND as u8);
    let dots = pam[head..].as_chunks_mut::<3>().0;
    let middle = HIGH as f32 / 2.0;
    for (number, level) in levels.iter().enumerate() {
        let across = WIDE as f32 / 2.0 + (number as f32 - (COUNT - 1) as f32 / 2.0) * PITCH;
        let reach = (LOWEST + level * (HIGHEST - LOWEST)) / 2.0;
        for row in (middle - reach) as usize - 1..(middle + reach) as usize + 2 {
            // How far the middle of a dot is from the line that goes through the bar, from one round end to the other.
            let down = ((row as f32 + 0.5 - middle).abs() - (reach - ROUND)).max(0.0);
            for column in (across - ROUND) as usize - 1..(across + ROUND) as usize + 2 {
                let covered = (ROUND + 0.5 - down.hypot(column as f32 + 0.5 - across)).clamp(0.0, 1.0);
                if covered > 0.0 {
                    dots[row * WIDE + column] = [(GROUND + covered * (LIGHT - GROUND)).round() as u8; 3];
                }
            }
        }
    }
    pam
}

#[cfg(test)]
mod tests {
    use super::super::dots::Dots;
    use super::*;

    #[test]
    fn the_loudest_part_has_the_highest_bar() {
        let parts: Vec<f32> = (0..960).map(|at| if (480..490).contains(&at) { 1.0 } else { 0.01 }).collect();
        let bars = levels(&parts);
        assert_eq!(bars[48], 1.0);
        assert!((bars[0] - 0.1_f32.powf(0.7)).abs() < 1e-4);
        // Shorter than its bars, and silent.
        assert_eq!(levels(&[0.5])[95], 1.0);
        assert_eq!(levels(&[0.0; 5]), [0.0; COUNT]);
    }

    #[test]
    fn the_bars_stand_in_the_middle() {
        let mut bars = [0.0; COUNT];
        (bars[0], bars[95]) = (1.0, 1.0);
        let pam = painted(&bars);
        let dots = Dots::read(&pam).unwrap();
        let is_light = |x: usize, y: usize| dots.values(x, y)[0] > 126;
        let across: Vec<bool> = (0..WIDE).map(|x| is_light(x, HIGH / 2)).collect();
        assert_eq!(across.windows(2).filter(|pair| !pair[0] && pair[1]).count(), COUNT);
        assert!(across.iter().eq(across.iter().rev()));
        let first = across.iter().position(|&light| light).unwrap() + 4;
        let high = (0..HIGH).filter(|&y| is_light(first, y)).count() as f32;
        assert!((high - HIGHEST).abs() < 2.0, "{high}");
        assert_eq!(dots.values(0, 0), [GROUND as u8; 3]);
    }
}
