//! What a video can afford when its size is given: how large its pictures are, how many a second, and how many bits.
//! The arithmetic comes from videotosize by Bezierhouse; its licence is in `LICENSES/videotosize.txt`.

/// What is known of a video before it is made smaller.
#[derive(Clone, Copy, Debug)]
pub struct Clip {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    pub rate: f64,
    /// How many sound tracks it has.
    pub sounds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub video_kbps: u32,
    /// Of each sound track.
    pub sound_kbps: u32,
    /// How many sound tracks stay.
    pub sounds: u32,
    pub channels: u32,
    pub width: u32,
    pub height: u32,
    pub rate: f64,
    /// No second may take much more than its share. It costs quality where a clip is uneven.
    pub steady: bool,
}

/// The clip cannot be made this small; `least` bytes would do.
#[derive(Debug, PartialEq)]
pub struct TooLong {
    pub least: u64,
}

const SHORT_SIDES: [u32; 8] = [2160, 1440, 1080, 720, 540, 480, 360, 240];
const LEAST_VIDEO_KBPS: f64 = 60.0;
/// What the file needs beside its pictures and its sound.
const WRAPPING_SHARE: f64 = 0.005;
const WRAPPING_BYTES: f64 = 32.0 * 1024.0;

/// `hardness` is what a good copy of the pictures takes, in bits for each dot of each picture.
/// `thirst` is how many bits the writer needs for each that H.264 needs.
pub fn plan(clip: &Clip, bytes: u64, hardness: Option<f64>, thirst: f64) -> Result<Plan, TooLong> {
    let usable = bytes as f64 * (1.0 - WRAPPING_SHARE) - WRAPPING_BYTES;
    let all_kbps = usable * 8.0 / clip.seconds / 1000.0;
    let (sounds, (sound_kbps, channels)) = sounds(clip.sounds, all_kbps);
    let video_kbps = (all_kbps - f64::from(sound_kbps * sounds)).floor();
    if video_kbps < LEAST_VIDEO_KBPS {
        let needed = (LEAST_VIDEO_KBPS + f64::from(sound_kbps * sounds)) * 1000.0 * clip.seconds / 8.0;
        return Err(TooLong { least: ((needed + WRAPPING_BYTES) / (1.0 - WRAPPING_SHARE)).ceil() as u64 });
    }
    let made = |side: u32, rate: f64| {
        let (width, height) = clip.frame(side);
        Plan { video_kbps: video_kbps as u32, sound_kbps, sounds, channels, width, height, rate, steady: false }
    };
    let whole = clip.width.min(clip.height);
    let sides = || [whole].into_iter().chain(SHORT_SIDES.into_iter().filter(|&side| side < whole));
    let rates = [Some(clip.rate), (clip.rate > 30.0).then_some(30.0)];
    let mut plans = sides().flat_map(|side| rates.into_iter().flatten().map(move |rate| made(side, rate)));
    let enough = enough_bits(hardness) * thirst;
    Ok(plans
        .find(|plan| plan.bits_per_dot() >= enough)
        .unwrap_or_else(|| made(sides().last().unwrap_or(whole), clip.rate.min(24.0))))
}

/// How many of so many sound tracks can stay, and what each of them gets. More than one stay only while the pictures keep
/// most of the bits, and while each still sounds well.
fn sounds(count: u32, all_kbps: f64) -> (u32, (u32, u32)) {
    const MOST: f64 = 0.3;
    const TIERS: [(u32, u32); 3] = [(128, 2), (96, 2), (64, 2)];
    let best = sound(all_kbps);
    for sounds in (2..=count).rev() {
        let fits = |&(kbps, _): &(u32, u32)| kbps <= best.0 && f64::from(kbps * sounds) <= all_kbps * MOST;
        if let Some(each) = TIERS.into_iter().find(fits) {
            return (sounds, each);
        }
    }
    if count == 0 { (0, (0, 2)) } else { (1, best) }
}

fn sound(all_kbps: f64) -> (u32, u32) {
    match all_kbps {
        all if all >= 1500.0 => (128, 2),
        all if all >= 600.0 => (96, 2),
        all if all >= 250.0 => (64, 2),
        _ => (32, 1),
    }
}

/// Below this many bits for each dot, a smaller picture looks better than a larger one.
fn enough_bits(hardness: Option<f64>) -> f64 {
    const USUAL: f64 = 0.045;
    const SHARE: f64 = 0.47;
    match hardness {
        Some(hardness) if hardness.is_finite() && hardness > 0.0 => (hardness * SHARE).clamp(0.01, 0.1),
        _ => USUAL,
    }
}

impl Clip {
    fn frame(&self, short_side: u32) -> (u32, u32) {
        let scale = (f64::from(short_side) / f64::from(self.width.min(self.height))).min(1.0);
        let even = |side: u32| ((f64::from(side) * scale / 2.0).round() as u32 * 2).max(2);
        (even(self.width), even(self.height))
    }
}

impl Plan {
    fn bits_per_dot(&self) -> f64 {
        f64::from(self.video_kbps) * 1000.0 / (f64::from(self.width) * f64::from(self.height) * self.rate)
    }

    /// The plan for the next try, after one that came out at `made` bytes instead of `wanted`.
    pub fn corrected(self, seconds: f64, made: u64, wanted: u64) -> Self {
        // In noisy pictures the encoder can take nearly twice what it was given. Fewer bits then lead to far too few.
        const ASTRAY: f64 = 1.1;
        if !self.steady && made as f64 > wanted as f64 * ASTRAY {
            return Self { steady: true, ..self };
        }
        let sound = f64::from(self.sound_kbps * self.sounds) * 1000.0 * seconds / 8.0;
        let share = (wanted as f64 - sound) / (made as f64 - sound).max(1.0);
        Self { video_kbps: ((f64::from(self.video_kbps) * share).floor() as u32).max(1), ..self }
    }

    /// The plan for the next try of a writer that follows what it is told only roughly: between the nearest of those that came
    /// out too small and too large, each with its kilobits and its bytes. Such a writer can make more of fewer bits, so the
    /// kilobits say which are the nearest, and each try goes a clear step away from both.
    pub fn between(self, seconds: f64, tried: &[(u32, u64)], wanted: u64) -> Self {
        const STEP: (f64, f64) = (0.1, 0.8);
        const LEAST_STEP: f64 = 0.04;
        let large = tried.iter().filter(|(_, made)| *made > wanted).min_by_key(|(kbps, _)| *kbps);
        let is_lower = |kbps: u32| large.is_none_or(|(high, _)| kbps < *high);
        let small = tried.iter().filter(|(kbps, made)| *made <= wanted && is_lower(*kbps)).max_by_key(|(kbps, _)| *kbps);
        match (small, large, tried.last()) {
            (Some(&(low, less)), Some(&(high, more)), _) => {
                let share = ((wanted - less) as f64 / (more - less) as f64).clamp(STEP.0, STEP.1);
                let video_kbps = f64::from(low) + (f64::from(high) - f64::from(low)) * share;
                Self { video_kbps: (video_kbps.round() as u32).max(1), ..self }
            }
            (_, _, Some(&(video_kbps, made))) => {
                let next = Self { video_kbps, steady: true, ..self }.corrected(seconds, made, wanted).loose();
                let fewest = tried.iter().map(|(kbps, _)| *kbps).min().unwrap_or(video_kbps);
                let below = (f64::from(fewest) * (1.0 - LEAST_STEP)) as u32;
                if made > wanted { Self { video_kbps: next.video_kbps.min(below).max(1), ..next } } else { next }
            }
            _ => self,
        }
    }

    fn loose(self) -> Self {
        Self { steady: false, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;
    const DISCORD: u64 = 20 * MB;
    const CLIP: Clip = Clip { seconds: 10.0, width: 1920, height: 1080, rate: 30.0, sounds: 1 };

    fn planned(clip: Clip, bytes: u64) -> Plan {
        plan(&clip, bytes, None, 1.0).unwrap()
    }

    #[test]
    fn the_next_try_lies_between_those_that_are_known() {
        let clip = Clip { seconds: 8.0, width: 1280, height: 720, rate: 30.0, sounds: 0 };
        let first = Plan { video_kbps: 1000, ..plan(&clip, 1_000_000, None, 1.0).unwrap() };
        assert_eq!(first.between(8.0, &[(1000, 500_000)], 1_000_000).video_kbps, 2000);
        assert_eq!(first.between(8.0, &[(1000, 2_000_000)], 1_000_000).video_kbps, 500);
        assert_eq!(first.between(8.0, &[(900, 800_000), (2000, 1_600_000), (1000, 900_000)], 970_000).video_kbps, 1100);
        assert!(!first.between(8.0, &[(1000, 2_000_000)], 1_000_000).steady);
        // Nothing changed with a little less, so it goes a clear step.
        assert_eq!(first.between(8.0, &[(3239, 1_020_000), (3100, 1_004_000)], 1_000_000).video_kbps, 2976);
        // More bytes of fewer bits: the same is not tried again.
        let next = first.between(8.0, &[(220, 143_000), (301, 200_700), (298, 201_700)], 198_000).video_kbps;
        assert!((221..298).contains(&next), "{next}");
    }

    #[test]
    fn a_short_clip_stays_as_it_is() {
        let made = planned(CLIP, DISCORD);
        assert_eq!((made.width, made.height, made.rate, made.sound_kbps), (1920, 1080, 30.0, 128));
        assert_eq!(planned(CLIP, 4 * MB).height, 1080);
    }

    #[test]
    fn a_long_clip_gives_up_size_and_sound() {
        let made = planned(Clip { seconds: 300.0, ..CLIP }, 10 * MB);
        assert!(made.height <= 480 && made.sound_kbps <= 64, "{made:?}");
    }

    #[test]
    fn an_upright_clip_stays_upright_and_nothing_grows() {
        let made = planned(Clip { width: 720, height: 1280, ..CLIP }, DISCORD);
        assert_eq!((made.width, made.height), (720, 1280));
    }

    #[test]
    fn half_of_sixty_pictures_go_before_the_size_does() {
        let made = planned(Clip { width: 3840, height: 2160, rate: 60.0, seconds: 40.0, ..CLIP }, DISCORD);
        assert_eq!((made.height, made.rate), (1080, 30.0));
    }

    #[test]
    fn the_next_try_holds_the_encoder_back_before_it_takes_bits_away() {
        let first = planned(CLIP, DISCORD);
        let near = first.corrected(10.0, DISCORD + DISCORD / 50, DISCORD);
        assert!(near.video_kbps < first.video_kbps && !near.steady);
        let far = first.corrected(10.0, DISCORD * 17 / 10, DISCORD);
        assert_eq!(far, Plan { steady: true, ..first });
        assert!(far.corrected(10.0, DISCORD * 12 / 10, DISCORD).video_kbps < first.video_kbps);
    }

    #[test]
    fn a_silent_clip_spends_nothing_on_sound() {
        assert_eq!(planned(Clip { sounds: 0, ..CLIP }, DISCORD).sound_kbps, 0);
    }

    #[test]
    fn further_sounds_stay_while_the_pictures_keep_most() {
        let of = |sounds, bytes| {
            let made = planned(Clip { sounds, seconds: 100.0, ..CLIP }, bytes);
            (made.sounds, made.sound_kbps)
        };
        assert_eq!(of(3, 20 * MB), (3, 128));
        assert_eq!(of(2, 8 * MB), (2, 96));
        assert_eq!(of(3, 6 * MB), (2, 64));
        assert_eq!(of(3, 4 * MB), (1, 64));
        assert_eq!(of(1, 4 * MB), (1, 64));
    }

    #[test]
    fn what_cannot_fit_names_the_least_that_would() {
        let film = Clip { seconds: 3.0 * 3600.0, ..CLIP };
        let TooLong { least } = plan(&film, DISCORD, None, 1.0).unwrap_err();
        assert!(least > DISCORD);
        assert!(plan(&film, least + 1024, None, 1.0).is_ok());
    }

    #[test]
    fn the_bits_never_add_up_to_more_than_the_limit() {
        for bytes in [18 * MB, DISCORD, 64 * MB] {
            let made = planned(Clip { seconds: 120.0, ..CLIP }, bytes);
            assert!(u64::from(made.video_kbps + made.sound_kbps) * 1000 * 120 / 8 < bytes);
        }
    }
}
