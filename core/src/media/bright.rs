//! Leads the colours of a video over to those of a screen where the video has more of them: light brighter than white (HDR)
//! and colours wider than a screen has. Light goes along the curve of BT.2390 between the brightest place of the pictures and
//! white; a colour that no screen has becomes the nearest one of its hue and lightness.

use crate::hands::fill;
use crate::profile;

use super::ffmpeg::Stream;

/// What is white on a sheet of paper in such a video (BT.2408), in candelas a square metre as all light here.
const WHITE: f64 = 203.0;
/// Of a screen that such a video with relative light (HLG) is made for.
pub const RELATIVE_PEAK: f64 = 1000.0;
/// Of the pictures as FFmpeg looks them up: so many colours beside each other and below, 64 steps of each part.
pub const SIDE: usize = 512;
const STEPS: usize = 64;

type Three = [f64; 3];
type Lights = [Three; 3];

/// How the numbers of a video tell light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// As on every screen.
    Usual,
    /// Of BT.2100, as candelas.
    Told,
    /// Of BT.2100, as parts of what the screen can do.
    Relative,
}

/// Which lights the three parts of a colour are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parts {
    Usual,
    /// Of telephones and cinemas (P3).
    Wide,
    /// Of BT.2020.
    Widest,
}

/// How a video keeps colours that a screen does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bright {
    pub light: Light,
    parts: Parts,
}

impl Bright {
    /// Nothing for a video whose colours are those of a screen.
    pub fn of(stream: &Stream) -> Option<Self> {
        let light = match stream.color_transfer.as_str() {
            "smpte2084" => Light::Told,
            "arib-std-b67" => Light::Relative,
            _ => Light::Usual,
        };
        let parts = match stream.color_primaries.as_str() {
            "smpte432" | "smpte431" => Parts::Wide,
            "bt2020" => Parts::Widest,
            // A bright one that says nothing more is of BT.2100, and so is one with its way of mixing.
            "unknown" | "" if light != Light::Usual || stream.color_space.starts_with("bt2020") => Parts::Widest,
            _ => Parts::Usual,
        };
        let is_more = light != Light::Usual || parts != Parts::Usual;
        is_more.then_some(Self { light, parts })
    }

    /// The same for a still picture that tells its colours by the numbers of H.273: which lights, and how their numbers go.
    pub fn of_numbers([parts, light]: [u8; 2]) -> Option<Self> {
        let light = match light {
            16 => Light::Told,
            18 => Light::Relative,
            _ => Light::Usual,
        };
        let parts = match parts {
            11 | 12 => Parts::Wide,
            9 => Parts::Widest,
            2 if light != Light::Usual => Parts::Widest,
            _ => Parts::Usual,
        };
        let is_more = light != Light::Usual || parts != Parts::Usual;
        is_more.then_some(Self { light, parts })
    }

    /// Makes the numbers of a picture those of a screen: three for each dot, of so many bytes, the higher one first.
    pub fn settle(self, dots: &mut [u8], bytes: usize, width: usize) {
        /// So many tell how bright it is.
        const LOOKED_AT: usize = 1 << 18;
        let most = if bytes == 1 { 255.0 } else { 65535.0 };
        let number = |part: &[u8]| part.iter().fold(0.0, |sum, &byte| sum * 256.0 + f64::from(byte)) / most;
        let three = |dot: &[u8]| [0, 1, 2].map(|part| number(&dot[part * bytes..][..bytes]));
        let step = 3 * bytes;
        let peak = self.peak(dots.chunks_exact(step).step_by(dots.len() / step / LOOKED_AT + 1).map(three));
        fill(dots, width * step, |_, row| {
            for dot in row.chunks_exact_mut(step) {
                let shown = self.shown(three(dot), peak);
                for (to, part) in dot.chunks_exact_mut(bytes).zip(shown) {
                    to.copy_from_slice(&((part * most).round() as u16).to_be_bytes()[2 - bytes..]);
                }
            }
        });
    }

    /// How bright the brightest dots of a picture are, out of its numbers from 0 to 1.
    pub fn peak(self, dots: impl Iterator<Item = Three>) -> f64 {
        if self.light == Light::Usual {
            return WHITE;
        }
        brightest(dots.map(|dot| self.light_of(dot).into_iter().fold(0.0, f64::max)).collect())
    }

    /// The light of a dot, its parts still those of the video.
    fn light_of(self, dot: Three) -> Three {
        match self.light {
            Light::Usual => dot.map(|part| f64::from(profile::light(part as f32)) * WHITE),
            Light::Told => dot.map(candelas),
            Light::Relative => {
                let scene = dot.map(of_the_scene);
                let all = 0.2627 * scene[0] + 0.678 * scene[1] + 0.0593 * scene[2];
                scene.map(|part| RELATIVE_PEAK * part * all.powf(0.2))
            }
        }
    }

    /// What a screen shows of a dot, from 0 to 1.
    fn shown(self, dot: Three, peak: f64) -> Three {
        let light = self.light_of(dot);
        let light = match self.parts {
            Parts::Usual => mixed(&FROM_USUAL, light),
            Parts::Wide => mixed(&FROM_WIDE, light),
            Parts::Widest => light,
        };
        let light = if self.light == Light::Usual { light } else { dimmed(light, peak) };
        on_a_screen(mixed(&TO_USUAL, light.map(|part| part / WHITE))).map(|part| f64::from(profile::on_screen(part as f32)))
    }

    /// The colours of a screen for every step of the three parts, red the quickest, as numbers of two bytes: a picture that the
    /// filter `haldclut` looks them up in.
    pub fn cube(self, peak: f64) -> Vec<u8> {
        let peak = peak.max(WHITE);
        let mut cube = vec![0; SIDE * SIDE * 6];
        let step = |place: usize| (place % STEPS) as f64 / (STEPS - 1) as f64;
        fill(&mut cube, SIDE * 6, |line, row| {
            for (at, to) in row.chunks_exact_mut(6).enumerate() {
                let place = line * SIDE + at;
                let shown = self.shown([step(place), step(place / STEPS), step(place / STEPS / STEPS)], peak);
                for (to, part) in to.chunks_exact_mut(2).zip(shown) {
                    to.copy_from_slice(&((part * 65535.0).round() as u16).to_le_bytes());
                }
            }
        });
        cube
    }
}

/// The numbers of a screen, of two bytes each and the higher one first, for light whose white is 1, and whether some of it
/// was brighter. `light` tells the three parts of a dot, counted from the top left.
pub fn of_light(light: impl Fn(usize) -> [f32; 3] + Sync, (width, height): (usize, usize)) -> (Vec<u8>, bool) {
    const LOOKED_AT: usize = 1 << 18;
    /// The last steps of a number are no light.
    const NEARLY: f64 = 1.01;
    let count = width * height;
    let candelas = |at: usize| light(at).map(|part| f64::from(part).clamp(-MOST, MOST) * WHITE);
    let looked_at = (0..count).step_by(count / LOOKED_AT + 1).map(|at| candelas(at).into_iter().fold(0.0, f64::max));
    let peak = brightest(looked_at.collect()).min(MOST);
    let is_bright = peak > WHITE * NEARLY;
    let mut dots = vec![0; count * 6];
    fill(&mut dots, width * 6, |line, row| {
        for (at, to) in row.chunks_exact_mut(6).enumerate() {
            let own = candelas(line * width + at);
            let own =
                if is_bright { mixed(&TO_USUAL, dimmed(mixed(&FROM_USUAL, own).map(|part| part.max(0.0)), peak)) } else { own };
            let shown = on_a_screen(own.map(|part| part / WHITE));
            for (to, part) in to.chunks_exact_mut(2).zip(shown) {
                to.copy_from_slice(&((f64::from(profile::on_screen(part as f32)) * 65535.0).round() as u16).to_be_bytes());
            }
        }
    });
    (dots, is_bright)
}

/// Of the light of many dots. Of a few single ones nobody knows.
fn brightest(mut lights: Vec<f64>) -> f64 {
    const STRAY: usize = 2000;
    if lights.is_empty() {
        return WHITE;
    }
    let place = lights.len() - 1 - lights.len() / STRAY;
    let (_, &mut peak, _) = lights.select_nth_unstable_by(place, f64::total_cmp);
    peak.max(WHITE)
}

const FROM_USUAL: Lights =
    [[0.627_403_9, 0.329_283, 0.043_313_1], [0.069_097_3, 0.919_540_4, 0.011_362_3], [0.016_391_4, 0.088_013_3, 0.895_595_3]];
const FROM_WIDE: Lights =
    [[0.753_833, 0.198_597_4, 0.047_569_6], [0.045_743_9, 0.941_777_2, 0.012_478_9], [-0.001_210_3, 0.017_601_7, 0.983_608_6]];
const TO_USUAL: Lights = [
    [1.660_491, -0.587_641_1, -0.072_849_9],
    [-0.124_550_5, 1.132_899_9, -0.008_349_4],
    [-0.018_150_8, -0.100_578_9, 1.118_729_7],
];

fn mixed(lights: &Lights, dot: Three) -> Three {
    lights.map(|parts| parts.iter().zip(dot).map(|(part, light)| part * light).sum())
}

/// The numbers of BT.2100 for light that is told as candelas (PQ).
const POWERS: [f64; 2] = [2610.0 / 16384.0, 2523.0 / 32.0];
const SHARES: [f64; 3] = [3424.0 / 4096.0, 2413.0 / 128.0, 2392.0 / 128.0];
const MOST: f64 = 10_000.0;

fn told(candelas: f64) -> f64 {
    let light = (candelas / MOST).max(0.0).powf(POWERS[0]);
    ((SHARES[0] + SHARES[1] * light) / (1.0 + SHARES[2] * light)).powf(POWERS[1])
}

fn candelas(told: f64) -> f64 {
    let light = told.max(0.0).powf(1.0 / POWERS[1]);
    MOST * ((light - SHARES[0]).max(0.0) / (SHARES[1] - SHARES[2] * light)).powf(1.0 / POWERS[0])
}

/// The light of the scene for a number of relative light (HLG), white being 1.
fn of_the_scene(number: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 0.284_668_92;
    const C: f64 = 0.559_910_73;
    if number <= 0.5 { number * number / 3.0 } else { (((number - C) / A).exp() + B) / 12.0 }
}

/// What the three kinds of cells of an eye get of a light of BT.2020, and how the three parts of ICtCp come of that.
const CELLS: Lights = [
    [1688.0 / 4096.0, 2146.0 / 4096.0, 262.0 / 4096.0],
    [683.0 / 4096.0, 2951.0 / 4096.0, 462.0 / 4096.0],
    [99.0 / 4096.0, 309.0 / 4096.0, 3688.0 / 4096.0],
];
const FROM_CELLS: Lights = [
    [3.436_606_69, -2.506_452_12, 0.069_845_42],
    [-0.791_329_56, 1.983_600_45, -0.192_270_9],
    [-0.025_949_9, -0.098_913_71, 1.124_863_61],
];
const SEEN: Lights = [
    [0.5, 0.5, 0.0],
    [6610.0 / 4096.0, -13613.0 / 4096.0, 7003.0 / 4096.0],
    [17933.0 / 4096.0, -17390.0 / 4096.0, -543.0 / 4096.0],
];
const FROM_SEEN: Lights =
    [[1.0, 0.008_609_04, 0.111_029_63], [1.0, -0.008_609_04, -0.111_029_63], [1.0, 0.560_031_34, -0.320_627_17]];

/// The same colour, only as bright as a screen can show it when `peak` becomes its white.
fn dimmed(light: Three, peak: f64) -> Three {
    let [before, one, other] = mixed(&SEEN, mixed(&CELLS, light).map(told));
    let after = bent(before, told(peak), told(WHITE));
    // What gets darker keeps less colour, as the eye has it.
    let share = if before > 0.0 { after / before } else { 1.0 };
    mixed(&FROM_CELLS, mixed(&FROM_SEEN, [after, one * share, other * share]).map(candelas))
}

/// The curve of BT.2390: dark and middle light stay as they are, and from the knee on it bends towards white.
fn bent(light: f64, peak: f64, white: f64) -> f64 {
    let most = white / peak;
    let light = (light / peak).clamp(0.0, 1.0);
    let knee = 1.5 * most - 0.5;
    if light <= knee || most >= 1.0 {
        return light * peak;
    }
    let way = (light - knee) / (1.0 - knee);
    let (square, cube) = (way * way, way * way * way);
    let bent = (2.0 * cube - 3.0 * square + 1.0) * knee
        + (cube - 2.0 * square + way) * (1.0 - knee)
        + (3.0 * square - 2.0 * cube) * most;
    bent * peak
}

/// Of Oklab.
const TO_EVEN: [Lights; 2] = [
    [
        [0.412_221_470_8, 0.536_332_536_3, 0.051_445_992_9],
        [0.211_903_498_2, 0.680_699_545_1, 0.107_396_956_6],
        [0.088_302_461_9, 0.281_718_837_6, 0.629_978_700_5],
    ],
    [
        [0.210_454_255_3, 0.793_617_785, -0.004_072_046_8],
        [1.977_998_495_1, -2.428_592_205, 0.450_593_709_9],
        [0.025_904_037_1, 0.782_771_766_2, -0.808_675_766],
    ],
];
const FROM_EVEN: [Lights; 2] = [
    [[1.0, 0.396_337_777_4, 0.215_803_757_3], [1.0, -0.105_561_345_8, -0.063_854_172_8], [1.0, -0.089_484_177_5, -1.291_485_548]],
    [
        [4.076_741_662_1, -3.307_711_591_3, 0.230_969_929_2],
        [-1.268_438_004_6, 2.609_757_401_1, -0.341_319_396_5],
        [-0.004_196_086_3, -0.703_418_614_7, 1.707_614_701],
    ],
];

/// Light of a screen, from 0 to 1. A colour that it does not have gets paler until it has it.
fn on_a_screen(light: Three) -> Three {
    const HALVINGS: usize = 14;
    const NEAR: f64 = 1e-4;
    let is_there = |light: Three| light.iter().all(|part| (-NEAR..=1.0 + NEAR).contains(part));
    let kept = |light: Three| light.map(|part| part.clamp(0.0, 1.0));
    if is_there(light) {
        return kept(light);
    }
    let [lightness, one, other] = mixed(&TO_EVEN[1], mixed(&TO_EVEN[0], light).map(f64::cbrt));
    let paler = |share: f64| {
        let cells = mixed(&FROM_EVEN[0], [lightness.clamp(0.0, 1.0), one * share, other * share]);
        mixed(&FROM_EVEN[1], cells.map(|cell| cell * cell * cell))
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..HALVINGS {
        let middle = (low + high) / 2.0;
        if is_there(paler(middle)) { low = middle } else { high = middle }
    }
    kept(paler(low))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: Bright = Bright { light: Light::Told, parts: Parts::Widest };

    fn near(one: Three, other: Three, most: f64) -> bool {
        one.iter().zip(other).all(|(one, other)| (one - other).abs() < most)
    }

    /// The numbers of such a video for a colour of a screen, whose white is that of paper.
    fn kept(shown: Three) -> Three {
        let light = shown.map(|part| f64::from(profile::light(part as f32)) * WHITE);
        mixed(&FROM_USUAL, light).map(told)
    }

    #[test]
    fn an_ordinary_picture_in_a_bright_video_comes_back() {
        for colour in [[0.0; 3], [1.0; 3], [0.5; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.1, 0.2, 0.9], [0.8, 0.6, 0.5]] {
            let back = HDR.shown(kept(colour), WHITE);
            assert!(near(back, colour, 0.004), "{colour:?} {back:?}");
        }
    }

    #[test]
    fn brighter_light_stays_brighter_and_paper_stays_light() {
        let greys: Vec<f64> = [10.0, 50.0, 90.0, 203.0, 400.0, 700.0, 1000.0]
            .into_iter()
            .map(|light| HDR.shown([told(light); 3], 1000.0)[1])
            .collect();
        assert!(greys.is_sorted_by(|one, other| one < other), "{greys:?}");
        assert!((greys[2] - f64::from(profile::on_screen(90.0 / 203.0))).abs() < 0.01, "{greys:?}");
        assert!(greys[3] > 0.85 && greys[6] > 0.995, "{greys:?}");
    }

    #[test]
    fn light_becomes_the_numbers_of_a_screen() {
        let numbers = |light: &[[f32; 3]]| {
            let (dots, is_bright) = of_light(|at| light[at], (light.len(), 1));
            (dots.chunks_exact(6).map(|dot| u16::from_be_bytes([dot[2], dot[3]])).collect::<Vec<_>>(), is_bright)
        };
        let (plain, is_bright) = numbers(&[[0.0; 3], [0.214_041_14; 3], [1.0; 3]]);
        assert!(!is_bright && plain[0] == 0 && plain[1].abs_diff(32768) < 20 && plain[2] == 65535, "{plain:?}");
        let (lit, is_bright) = numbers(&[[0.2; 3], [1.0; 3], [4.0; 3], [12.0; 3]]);
        assert!(is_bright && lit.is_sorted_by(|one, other| one < other), "{lit:?}");
        assert!(lit[1] > 50_000 && lit[3] > 65_000, "{lit:?}");
    }

    #[test]
    fn a_colour_that_no_screen_has_keeps_its_hue() {
        // The green of BT.2020 at half its light.
        let [red, green, blue] = HDR.shown([0.0, told(100.0), 0.0], WHITE);
        assert!(green > 0.6 && red < 0.4 && blue < 0.4, "{red} {green} {blue}");
        let wide = Bright { light: Light::Usual, parts: Parts::Wide };
        assert!(near(wide.shown([0.7; 3], WHITE), [0.7; 3], 0.002));
        let [red, green, blue] = wide.shown([1.0, 0.0, 0.0], WHITE);
        assert!(red > 0.97 && green < 0.35 && blue < 0.35, "{red} {green} {blue}");
    }

    #[test]
    fn relative_light_is_that_of_its_own_screen() {
        let hlg = Bright { light: Light::Relative, parts: Parts::Widest };
        let [white, top] = [0.75, 1.0].map(|number| hlg.light_of([number; 3])[0]);
        assert!((white - WHITE).abs() < 1.0 && (top - 1000.0).abs() < 1.0, "{white} {top}");
    }

    #[test]
    fn single_dots_do_not_say_how_bright_a_picture_is() {
        let mut dots = vec![[told(300.0); 3]; 10_000];
        dots[17] = [told(9000.0); 3];
        assert!((HDR.peak(dots.into_iter()) - 300.0).abs() < 1.0);
        assert_eq!(HDR.peak([[told(20.0); 3]].into_iter()), WHITE);
        assert_eq!(HDR.peak([].into_iter()), WHITE);
    }

    #[test]
    fn only_a_video_with_more_colours_is_led_over() {
        let stream = |transfer: &str, primaries: &str, space: &str| {
            let mut stream = Stream::default();
            (stream.color_transfer, stream.color_primaries, stream.color_space) =
                (transfer.into(), primaries.into(), space.into());
            stream
        };
        assert_eq!(Bright::of(&stream("bt709", "bt709", "bt709")), None);
        assert_eq!(Bright::of(&stream("", "", "")), None);
        assert_eq!(Bright::of(&stream("smpte170m", "bt470bg", "bt470bg")), None);
        assert_eq!(Bright::of(&stream("smpte2084", "", "")), Some(HDR));
        assert_eq!(Bright::of(&stream("bt709", "smpte432", "bt709")).unwrap().parts, Parts::Wide);
        assert_eq!(
            Bright::of(&stream("unknown", "unknown", "bt2020nc")).unwrap(),
            Bright { light: Light::Usual, parts: Parts::Widest }
        );
    }
}
