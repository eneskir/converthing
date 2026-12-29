//! Makes the sound that a picture shows.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::thread;

use crate::error::{Error, Result};

use super::Dot;
use super::ffmpeg::Progress;
use super::fourier::{Fourier, SPAN, TONES, Tone};
use super::score::{DEPTH, Edges, Lines, RATE, between, edges, row_of, strongest};

/// Moments follow each other in quarters of their length.
const HOP: usize = SPAN / 4;
/// A long sound is made in pieces of so many moments, each of which flows into the next.
const PIECE: usize = 512;
const FLOW: usize = 16;

/// A picture that is to be heard.
pub struct Score<'a> {
    pub lines: Lines,
    pub dots: &'a [Dot],
    /// How loud a colour is.
    pub loud: &'a (dyn Fn(Dot) -> f32 + Sync),
}

/// Writes the sound that has these tones as plain numbers, and tells the loudest.
pub fn hear(score: &Score, seconds: f64, output: &Path, progress: Progress) -> Result<f32> {
    let samples = (seconds * f64::from(RATE)).round().max(1.0) as usize;
    let fourier = Fourier::new();
    let aim = Aim {
        score,
        step: samples as f64 / score.lines.columns() as f64,
        edges: edges(score.lines.rows),
        rows: (0..TONES).map(|tone| row_of(tone as f32 * RATE as f32 / SPAN as f32, score.lines.rows)).collect(),
    };
    let moments = samples.div_ceil(HOP) + 1;
    let pieces = moments.saturating_sub(FLOW).div_ceil(PIECE - FLOW).max(1);
    let hands = thread::available_parallelism().map_or(1, usize::from);
    let mut file = BufWriter::new(File::create(output)?);
    let (mut written, mut loudest) = (0, 0.0_f32);
    let mut last: Vec<f32> = Vec::new();
    for batch in (0..pieces).collect::<Vec<_>>().chunks(hands) {
        let made: Vec<Vec<f32>> = thread::scope(|scope| {
            let (fourier, aim) = (&fourier, &aim);
            let work = |piece: usize| move || tune(fourier, aim, piece * (PIECE - FLOW));
            let running: Vec<_> = batch.iter().map(|&piece| scope.spawn(work(piece))).collect();
            running.into_iter().map(|hand| hand.join().map_err(|_| Error::Broken)).collect::<Result<_>>()
        })?;
        for mut piece in made {
            let rest = piece.split_off((PIECE - FLOW) * HOP);
            for (at, (sample, before)) in piece.iter_mut().zip(&last).enumerate() {
                let (in_, out) = (std::f32::consts::FRAC_PI_2 * at as f32 / last.len() as f32).sin_cos();
                *sample = *sample * in_ + before * out;
            }
            last = rest;
            write_numbers(&piece, samples, &mut written, &mut loudest, &mut file)?;
        }
        let done = batch.last().map_or(0, |last| last + 1);
        if progress(done as f32 / pieces as f32 * 0.95).is_break() {
            return Err(Error::Stopped);
        }
    }
    write_numbers(&last, samples, &mut written, &mut loudest, &mut file)?;
    file.flush()?;
    Ok(loudest)
}

fn write_numbers(piece: &[f32], samples: usize, written: &mut usize, loudest: &mut f32, file: &mut impl Write) -> Result<()> {
    let piece = &piece[..piece.len().min(samples - *written)];
    for sample in piece {
        *loudest = loudest.max(sample.abs());
        file.write_all(&sample.to_le_bytes())?;
    }
    *written += piece.len();
    Ok(())
}

/// What the sound is to look like.
struct Aim<'a> {
    score: &'a Score<'a>,
    /// How many samples a column stands for.
    step: f64,
    edges: Vec<Edges>,
    /// The row of each tone.
    rows: Vec<f32>,
}

impl Aim<'_> {
    /// Quieter than this, a dot is only the grain of the picture.
    const SILENT: f32 = 0.004;

    fn level(&self, column: usize, row: usize) -> f32 {
        (self.score.loud)(self.score.dots[self.score.lines.place(column, row)])
    }

    /// Where a moment lies among the columns.
    fn column(&self, moment: usize) -> f64 {
        ((moment * HOP) as f64 / self.step - 0.5).clamp(0.0, (self.score.lines.columns() - 1) as f64)
    }

    /// What `of` says of a column and a row, for all tones of a moment.
    fn tones(&self, moment: usize, of: impl Fn(usize, usize) -> f32) -> impl Iterator<Item = f32> {
        let Lines { rows, .. } = self.score.lines;
        let at = self.column(moment);
        let (column, part) = (at as usize, at.fract() as f32);
        let next = (column + 1).min(self.score.lines.columns() - 1);
        let line: Vec<f32> = (0..rows).map(|row| of(column, row) * (1.0 - part) + of(next, row) * part).collect();
        self.rows.iter().map(move |&row| if row > (rows - 1) as f32 { 0.0 } else { between(&line, row) })
    }

    /// How loud the tones of a moment are.
    fn strengths(&self, moment: usize) -> impl Iterator<Item = f32> {
        self.tones(moment, |column, row| self.level(column, row))
            .map(|level| if level < Self::SILENT { 0.0 } else { 10_f32.powf((level - 1.0) * DEPTH / 20.0) })
    }

    /// Makes the tones of moments, from `first` on, as much louder or quieter as their own picture is darker or brighter
    /// than the one that was asked for.
    fn correct(&self, first: usize, tones: &mut [Tone]) {
        /// More would be a leap at once.
        const MOST: f32 = 20.0 / DEPTH;
        let count = tones.len() / TONES;
        let rows = self.edges.len();
        let begin = self.column(first) as usize;
        let end = (self.column(first + count - 1) as usize + 1).min(self.score.lines.columns() - 1);
        let mut gaps: Vec<f32> = Vec::with_capacity((end + 1 - begin) * rows);
        let level = |power: f32| 1.0 + 10.0 * power.max(1e-20).log10() / DEPTH;
        let mut levels = vec![0.0; TONES];
        for column in begin..=end {
            let moment = |samples: f64| (samples / HOP as f64 - first as f64).clamp(0.0, count as f64);
            let inside =
                moment(column as f64 * self.step).ceil() as usize..moment((column + 1) as f64 * self.step).ceil() as usize;
            let share = 1.0 / inside.len().max(1) as f32;
            if inside.is_empty() {
                let at = moment((column as f64 + 0.5) * self.step).min((count - 1) as f64);
                let (one, part) = (at as usize, at.fract() as f32);
                let other = (one + 1).min(count - 1);
                let [one, other] = [one, other].map(|moment| &tones[moment * TONES..][..TONES]);
                levels.iter_mut().zip(one).zip(other).for_each(|((sum, one), other)| {
                    *sum = level(one.power()) * (1.0 - part) + level(other.power()) * part;
                });
            } else {
                levels.fill(0.0);
                for moment in inside {
                    levels.iter_mut().zip(&tones[moment * TONES..]).for_each(|(sum, tone)| *sum += tone.power() * share);
                }
                levels.iter_mut().for_each(|sum| *sum = level(*sum));
            }
            gaps.extend(self.edges.iter().enumerate().map(|(row, edges)| {
                let wanted = self.level(column, row);
                if wanted < Self::SILENT { 0.0 } else { (wanted - strongest(&levels, edges)).clamp(-MOST, MOST) }
            }));
        }
        for (at, tones) in tones.chunks_exact_mut(TONES).enumerate() {
            let gap = |column: usize, row: usize| gaps[(column - begin) * rows + row];
            for (tone, gap) in tones.iter_mut().zip(self.tones(first + at, gap)) {
                *tone = *tone * 10_f32.powf(gap * DEPTH / 20.0);
            }
        }
    }
}

/// A picture tells how loud a tone is, but not where its wave stands. That is first guessed from how the loudness changes,
/// and then the sound is made, looked at as the picture was, corrected, and made again, until it looks like the picture.
/// In between, what its moments have in common is kept (Griffin and Lim, with the haste of Perraudin and others).
fn tune(fourier: &Fourier, aim: &Aim, first: usize) -> Vec<f32> {
    const ROUNDS: usize = 4;
    const TURNS: usize = 8;
    const HASTE: f32 = 0.99;
    let mut strengths: Vec<f32> = (first..first + PIECE).flat_map(|moment| aim.strengths(moment)).collect();
    let mut tones = guess(&strengths);
    let mut heard = vec![Tone::default(); tones.len()];
    let mut before = heard.clone();
    let mut sound = Waves::new(fourier);
    sound.make(fourier, &tones);
    for _ in 0..ROUNDS {
        sound.hear(fourier, &mut tones);
        aim.correct(first, &mut tones);
        for (strength, tone) in strengths.iter_mut().zip(&mut tones) {
            // What was silent stays it.
            *strength = if *strength > 0.0 { tone.strength().max(f32::MIN_POSITIVE) } else { 0.0 };
            *tone = tone.at(*strength);
        }
        before.fill(Tone::default());
        for _ in 0..TURNS {
            sound.make(fourier, &tones);
            sound.hear(fourier, &mut heard);
            for (((tone, before), &heard), &strength) in tones.iter_mut().zip(&mut before).zip(&heard).zip(&strengths) {
                *tone = (heard + (heard - *before) * HASTE).at(strength);
                *before = heard;
            }
        }
        sound.make(fourier, &tones);
    }
    let mut samples = sound.samples;
    samples.drain(..SPAN / 2);
    samples.truncate(PIECE * HOP);
    samples
}

/// A piece of the sound that is made. Half a moment before and after it belongs to nobody.
struct Waves {
    samples: Vec<f32>,
    weight: Vec<f32>,
}

impl Waves {
    fn new(fourier: &Fourier) -> Self {
        let samples = vec![0.0; (PIECE - 1) * HOP + SPAN];
        let mut weight = samples.clone();
        for moment in 0..PIECE {
            weight[moment * HOP..][..SPAN].iter_mut().zip(&fourier.fade).for_each(|(sum, fade)| *sum += fade * fade);
        }
        Self { samples, weight }
    }

    fn make(&mut self, fourier: &Fourier, tones: &[Tone]) {
        self.samples.fill(0.0);
        for (pair, tones) in tones.chunks_exact(2 * TONES).enumerate() {
            let (one, other) = tones.split_at(TONES);
            for (moment, made) in fourier.together([one, other]).iter().enumerate() {
                let place = self.samples[(pair * 2 + moment) * HOP..][..SPAN].iter_mut();
                place.zip(made).zip(&fourier.fade).for_each(|((sum, made), fade)| *sum += made * fade);
            }
        }
        self.samples.iter_mut().zip(&self.weight).for_each(|(sample, weight)| *sample /= weight.max(1e-2));
    }

    fn hear(&self, fourier: &Fourier, tones: &mut [Tone]) {
        for (pair, tones) in tones.chunks_exact_mut(2 * TONES).enumerate() {
            let (one, other) = tones.split_at_mut(TONES);
            fourier.apart([pair * 2, pair * 2 + 1].map(|moment| &self.samples[moment * HOP..][..SPAN]), [one, other]);
        }
    }
}

/// Where the waves stand, told by how the loudness changes from tone to tone and from moment to moment. It is followed from
/// the loudest place outwards, since there it is known best (Prusa, Balazs and Sondergaard).
fn guess(strengths: &[f32]) -> Vec<Tone> {
    use std::collections::BinaryHeap;
    use std::f32::consts::{FRAC_PI_4, PI, TAU};
    /// How wide the fade of a moment is, as a bell.
    const BELL: f32 = 0.256_45 * (SPAN * SPAN) as f32;
    const QUIETEST: f32 = 1e-4;
    let loudest = strengths.iter().copied().fold(0.0, f32::max);
    let count = strengths.len() / TONES;
    let levels: Vec<f32> = strengths.iter().map(|strength| strength.max(loudest * 1e-6).max(f32::MIN_POSITIVE).ln()).collect();
    // Half of how far the wave turns to the next moment, and to the next tone.
    let on = |at: usize| {
        let tone = at % TONES;
        let slope = if tone == 0 || tone == TONES - 1 { 0.0 } else { (levels[at + 1] - levels[at - 1]) / 2.0 };
        slope * (HOP * SPAN) as f32 / BELL / 2.0 + (tone * HOP % SPAN) as f32 / SPAN as f32 * PI
    };
    let up = |at: usize| {
        let moment = at / TONES;
        let slope = if moment == 0 || moment == count - 1 { 0.0 } else { (levels[at + TONES] - levels[at - TONES]) / 2.0 };
        -slope * BELL / (HOP * SPAN) as f32 / 2.0 - PI / 2.0
    };
    let mut seed = 0x9e37_79b9_u32;
    let mut angles: Vec<f32> = strengths
        .iter()
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * TAU
        })
        .collect();
    let mut open: Vec<bool> = strengths.iter().map(|&strength| strength > loudest * QUIETEST).collect();
    let mut order: Vec<usize> = (0..strengths.len()).filter(|&at| open[at]).collect();
    order.sort_unstable_by(|&one, &other| strengths[other].total_cmp(&strengths[one]));
    let mut edge = BinaryHeap::new();
    for start in order {
        if !open[start] {
            continue;
        }
        open[start] = false;
        angles[start] = FRAC_PI_4;
        // No strength is negative, so their bits are in the same order as they are.
        edge.push((strengths[start].to_bits(), start));
        while let Some((_, at)) = edge.pop() {
            let mut go = |to: usize, turn: f32| {
                if open[to] {
                    open[to] = false;
                    angles[to] = (angles[at] + turn) % TAU;
                    edge.push((strengths[to].to_bits(), to));
                }
            };
            let (moment, tone) = (at / TONES, at % TONES);
            if moment + 1 < count {
                go(at + TONES, on(at) + on(at + TONES));
            }
            if moment > 0 {
                go(at - TONES, -on(at) - on(at - TONES));
            }
            if tone + 1 < TONES {
                go(at + 1, up(at) + up(at + 1));
            }
            if tone > 0 {
                go(at - 1, -up(at) - up(at - 1));
            }
        }
    }
    strengths.iter().zip(angles).map(|(&strength, angle)| Tone { re: angle.cos(), im: angle.sin() } * strength).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::ops::ControlFlow;

    use super::super::score::{ROWS, WIDE};
    use super::*;

    #[test]
    fn a_tone_in_a_picture_is_the_tone_in_the_sound() {
        let row = row_of(1000.0, ROWS).round() as usize;
        let mut dots = vec![[0; 3]; WIDE * ROWS];
        dots[(ROWS - 1 - row) * WIDE..][..WIDE].fill([250; 3]);
        // More rows, since a single one lies between two tones.
        for near in 1..4 {
            dots[(ROWS - 1 - row - near) * WIDE..][..WIDE].fill([225; 3]);
            dots[(ROWS - 1 - row + near) * WIDE..][..WIDE].fill([225; 3]);
        }
        let file = std::env::temp_dir().join(format!("converthing-tone-{}", std::process::id()));
        let score = Score { lines: Lines::of(700), dots: &dots, loud: &|[red, _, _]| f32::from(red) / 250.0 };
        let loudest = hear(&score, 7.0, &file, &|_| ControlFlow::Continue(())).unwrap();
        let bytes = fs::read(&file).unwrap();
        fs::remove_file(&file).unwrap();
        let sound: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|&sample| f32::from_le_bytes(sample)).collect();
        assert_eq!(sound.len(), 7 * RATE as usize);
        assert!(loudest > 0.0);
        let fourier = Fourier::new();
        let (mut one, mut other) = (vec![Tone::default(); TONES], vec![Tone::default(); TONES]);
        // Within a piece, and where two of them meet.
        fourier.apart([&sound[50_000..][..SPAN], &sound[(PIECE - FLOW / 2) * HOP..][..SPAN]], [&mut one, &mut other]);
        for tones in [one, other] {
            let highest = (0..TONES).max_by(|&a, &b| tones[a].strength().total_cmp(&tones[b].strength())).unwrap();
            let tone = highest as f32 * RATE as f32 / SPAN as f32;
            assert!((tone - 1000.0).abs() < 45.0, "{tone}");
        }
    }
}
