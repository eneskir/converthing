//! What the numbers of a picture look like on a screen: colour profiles (ICC.1:2010 and version 2), read as far as that
//! takes. The lightest and the darkest that the profile can show become white and black.

use std::sync::LazyLock;

/// White of the space that all profiles meet in.
const WHITE: [f32; 3] = [0.9642, 1.0, 0.8249];
/// How inks look on coated paper, for files that do not say. `bench/coated.py` makes it.
pub const COATED: &[u8] = include_bytes!("coated.icc");
const SIGNATURE: &[u8] = b"acsp";

/// How numbers are led on to other numbers: evenly spaced steps, or a formula.
#[derive(Clone, Debug, PartialEq)]
enum Curve {
    Same,
    Steps(Vec<f32>),
    /// Power, factor, shift, slope of the straight part, where it ends, and what is added to the two parts.
    Formula([f32; 7]),
}

/// A grid with a colour at each crossing, and curves before and behind it.
#[derive(Clone, Debug)]
struct Table {
    before: Vec<Curve>,
    /// How many crossings there are along each number.
    sides: Vec<usize>,
    colours: Vec<f32>,
    middle: Option<(Vec<Curve>, [f32; 12])>,
    behind: Vec<Curve>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Meeting {
    Lab { is_old: bool },
    Xyz,
}

#[derive(Clone, Debug)]
enum Way {
    Table(Table, Meeting),
    Lights([Curve; 3], [[f32; 3]; 3]),
    Grey(Curve),
}

#[derive(Clone, Debug)]
pub struct Profile {
    numbers: usize,
    way: Way,
    /// How light the darkest is.
    darkest: f32,
}

impl Profile {
    pub fn coated() -> &'static Self {
        static COATED_PAPER: LazyLock<Profile> = LazyLock::new(|| Profile::read(COATED).expect("it is ours"));
        &COATED_PAPER
    }

    /// Nothing if the profile is broken or of a rare kind.
    pub fn read(data: &[u8]) -> Option<Self> {
        if data.get(36..40)? != SIGNATURE {
            return None;
        }
        let numbers = match data.get(16..20)? {
            b"GRAY" => 1,
            b"RGB " => 3,
            b"CMYK" => 4,
            _ => return None,
        };
        let is_lab = match data.get(20..24)? {
            b"Lab " => true,
            b"XYZ " => false,
            _ => return None,
        };
        let part = |name: &[u8]| part(data, name);
        let table = |name: &[u8], numbers: usize, made: usize| {
            let (table, is_old) = Table::read(part(name)?)?;
            let fits = table.before.len() == numbers && table.behind.len() == made;
            fits.then_some((table, if is_lab { Meeting::Lab { is_old } } else { Meeting::Xyz }))
        };
        // The way that keeps colours as they are comes before the one that makes them pleasing.
        let seen = table(b"A2B1", numbers, 3).or_else(|| table(b"A2B0", numbers, 3));
        let way = match seen {
            Some((table, meeting)) => Way::Table(table, meeting),
            None if numbers == 1 => Way::Grey(Curve::read(part(b"kTRC")?)?.0),
            None if numbers == 3 => {
                let curve = |name: &[u8]| Some(Curve::read(part(name)?)?.0);
                let light = |name: &[u8]| -> Option<[f32; 3]> {
                    let light = part(name)?;
                    Some([fixed(light, 8)?, fixed(light, 12)?, fixed(light, 16)?])
                };
                Way::Lights(
                    [curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?],
                    [light(b"rXYZ")?, light(b"gXYZ")?, light(b"bXYZ")?],
                )
            }
            None => return None,
        };
        let mut profile = Self { numbers, way, darkest: 0.0 };
        // Inks: what the profile itself prints for black, as all of every ink together is more than paper takes.
        let black = match (numbers, table(b"B2A0", 3, numbers)) {
            (4, Some((back, meeting))) => back.of(&meeting.numbers([0.0; 3])),
            (4, None) => [1.0; 4],
            _ => [0.0; 4],
        };
        let [_, light, _] = profile.meeting(&black);
        /// As light as a grey of half the way; no black is lighter.
        const MOST: f32 = 0.184;
        profile.darkest = light.clamp(0.0, MOST);
        Some(profile)
    }

    /// How many numbers a dot has.
    pub fn numbers(&self) -> usize {
        self.numbers
    }

    fn meeting(&self, dot: &[f32]) -> [f32; 3] {
        match &self.way {
            Way::Table(table, meeting) => meeting.lights(&table.of(dot)),
            Way::Lights(curves, lights) => {
                let parts: [f32; 3] = std::array::from_fn(|i| curves[i].of(dot[i]));
                std::array::from_fn(|at| (0..3).map(|i| parts[i] * lights[i][at]).sum())
            }
            Way::Grey(curve) => WHITE.map(|white| white * curve.of(dot[0])),
        }
    }

    /// Red, green and blue as screens take them, from 0 to 1.
    pub fn seen(&self, dot: &[f32]) -> [f32; 3] {
        self.mixed(self.meeting(dot)).map(on_screen)
    }

    /// Whether lights or greys look the same without it.
    pub fn is_ordinary(&self) -> bool {
        const SEEN: f32 = 1.5 / 255.0;
        let steps: usize = if self.numbers == 1 { 32 } else { 6 };
        let is_same = |place: usize| {
            let dot: [f32; 3] = std::array::from_fn(|i| (place / (steps + 1).pow(i as u32) % (steps + 1)) as f32 / steps as f32);
            let seen = self.seen(&dot[..self.numbers]);
            (0..3).all(|i| (seen[i] - dot[i.min(self.numbers - 1)]).abs() < SEEN)
        };
        self.numbers < 4 && (0..(steps + 1).pow(self.numbers as u32)).all(is_same)
    }

    /// Whether its numbers count light itself, as those of rendered pictures do. In bytes few of them are left for the dark.
    pub fn is_even(&self) -> bool {
        // An ordinary middle shows about 0.5, even light 0.74.
        const BRIGHT: f32 = 0.66;
        self.numbers == 3 && self.seen(&[0.5; 3])[1] > BRIGHT
    }

    /// The lights of a screen.
    fn mixed(&self, lights: [f32; 3]) -> [f32; 3] {
        let stretch = 1.0 / (1.0 - self.darkest);
        screen_lights(std::array::from_fn(|i| (lights[i] - WHITE[i] * self.darkest) * stretch))
    }
}

fn screen_lights(lights: [f32; 3]) -> [f32; 3] {
    const RED: [f32; 3] = [3.134_136, -1.617_386, -0.490_662];
    const GREEN: [f32; 3] = [-0.978_795, 1.916_254, 0.033_442];
    const BLUE: [f32; 3] = [0.071_955, -0.228_977, 1.405_386];
    [RED, GREEN, BLUE].map(|row| row.iter().zip(lights).map(|(part, light)| part * light).sum())
}

/// How light, how far from green to red and from blue to yellow, as red, green and blue of a screen.
pub fn of_lab([light, red, yellow]: [f32; 3]) -> [f32; 3] {
    let numbers = [light / 100.0, (red + 128.0) / 255.0, (yellow + 128.0) / 255.0];
    screen_lights(Meeting::Lab { is_old: false }.lights(&numbers)).map(on_screen)
}

/// The way back.
pub fn lab_of(rgb: [f32; 3]) -> [f32; 3] {
    const LIGHTS: [[f32; 3]; 3] =
        [[0.436_065, 0.385_151, 0.143_078], [0.222_493, 0.716_887, 0.060_617], [0.013_924, 0.097_081, 0.714_099]];
    let rgb = rgb.map(light);
    let part = |at: usize| {
        let light = LIGHTS[at].iter().zip(rgb).map(|(share, light)| share * light).sum::<f32>() / WHITE[at];
        if light > 216.0 / 24389.0 { light.cbrt() } else { light * (841.0 / 108.0) + 4.0 / 29.0 }
    };
    let (x, y, z) = (part(0), part(1), part(2));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// Leads colours straight on to others: the links between two devices of the same standard.
pub struct Link(Table);

impl Link {
    pub fn read(data: &[u8]) -> Option<Self> {
        if data.get(36..40)? != SIGNATURE || data.get(12..16)? != b"link" {
            return None;
        }
        let (table, _) = Table::read(part(data, b"A2B0")?)?;
        (table.before.len() == 3 && table.behind.len() == 3).then_some(Self(table))
    }

    pub fn of(&self, rgb: [f32; 3]) -> [f32; 3] {
        let [r, g, b, _] = self.0.of(&rgb);
        [r, g, b]
    }
}

/// Where white, red, green and blue lie in the picture of all colours (CIE 1931).
pub type Corners = [[f64; 2]; 4];

/// The lights that every screen can show.
pub const SCREEN: Corners = [[0.3127, 0.329], [0.64, 0.33], [0.3, 0.6], [0.15, 0.06]];
/// Those of Adobe RGB, which cameras name in their notes and nowhere else.
pub const ADOBE: Corners = [[0.3127, 0.329], [0.64, 0.33], [0.21, 0.71], [0.15, 0.06]];
pub const ADOBE_POWER: f64 = 563.0 / 256.0;

/// A profile for lights of this power and these corners, or for greys without corners.
pub fn written(power: f64, corners: Option<Corners>) -> Option<Vec<u8>> {
    let number = |number: f64| ((number * 65536.0).round() as i32).to_be_bytes();
    let place = |place: [f64; 3]| [b"XYZ \0\0\0\0".to_vec(), place.map(number).concat()].concat();
    let power = u16::try_from((power * 256.0).round() as i64).ok().filter(|power| *power > 0)?;
    let curve = [&b"curv\0\0\0\0\0\0\0\x01"[..], &power.to_be_bytes(), &[0, 0]].concat();
    let white = WHITE.map(f64::from);
    let name = [&b"desc\0\0\0\0\0\0\0\x07Lights\0"[..], &[0; 79]].concat();
    let mut parts = vec![(b"desc", name), (b"cprt", b"text\0\0\0\0Free to use\0".to_vec()), (b"wtpt", place(white))];
    match corners {
        Some(corners) => {
            let lights = meeting_lights(corners)?;
            parts.extend([b"rXYZ", b"gXYZ", b"bXYZ"].into_iter().zip(lights.map(place)));
            parts.extend([b"rTRC", b"gTRC", b"bTRC"].map(|name| (name, curve.clone())));
        }
        None => parts.push((b"kTRC", curve)),
    }
    let mut data = vec![0; 128];
    data[8..12].copy_from_slice(&[2, 0x40, 0, 0]);
    data[12..16].copy_from_slice(b"mntr");
    data[16..20].copy_from_slice(if corners.is_some() { b"RGB " } else { b"GRAY" });
    data[20..24].copy_from_slice(b"XYZ ");
    data[24..36].copy_from_slice(&[7, 0xEA, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    data[36..40].copy_from_slice(SIGNATURE);
    data[68..80].copy_from_slice(&white.map(number).concat());
    data.extend((parts.len() as u32).to_be_bytes());
    let mut at = 132 + parts.len() * 12;
    for (name, part) in &parts {
        data.extend(*name);
        data.extend((at as u32).to_be_bytes());
        data.extend((part.len() as u32).to_be_bytes());
        at += part.len().next_multiple_of(4);
    }
    for (_, part) in &parts {
        data.extend(part);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    let length = (data.len() as u32).to_be_bytes();
    data[..4].copy_from_slice(&length);
    Some(data)
}

/// Red, green and blue in the space where all profiles meet, as the eye sees them once it is used to its white.
fn meeting_lights([white, lights @ ..]: Corners) -> Option<[[f64; 3]; 3]> {
    const EYE: [[f64; 3]; 3] = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let whole = |[x, y]: [f64; 2]| (y > 0.0).then(|| [x / y, 1.0, (1.0 - x - y) / y]);
    let times = |rows: &[[f64; 3]; 3], place: [f64; 3]| rows.map(|row| row.iter().zip(place).map(|(a, b)| a * b).sum::<f64>());
    let white = whole(white)?;
    let [red, green, blue] = [whole(lights[0])?, whole(lights[1])?, whole(lights[2])?];
    let rows: [[f64; 3]; 3] = std::array::from_fn(|i| [red[i], green[i], blue[i]]);
    let shares = solved(rows, white)?;
    let (from, to) = (times(&EYE, white), times(&EYE, WHITE.map(f64::from)));
    let mut seen = [[0.0; 3]; 3];
    for (seen, (light, share)) in seen.iter_mut().zip([red, green, blue].into_iter().zip(shares)) {
        let cones = times(&EYE, light.map(|part| part * share));
        *seen = solved(EYE, std::array::from_fn(|i| cones[i] * to[i] / from[i]))?;
    }
    Some(seen)
}

/// What the rows have to be multiplied with to give `wanted`.
fn solved(rows: [[f64; 3]; 3], wanted: [f64; 3]) -> Option<[f64; 3]> {
    let size = |[a, b, c]: [[f64; 3]; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    let whole = size(rows);
    let with = |column: usize| {
        let mut rows = rows;
        rows.iter_mut().zip(wanted).for_each(|(row, wanted)| row[column] = wanted);
        size(rows) / whole
    };
    (whole.abs() > 1e-9).then(|| [with(0), with(1), with(2)])
}

/// Shows dots of a byte for each number; each lasts as long as it looks the same.
pub struct Screen<'a> {
    profile: &'a Profile,
    /// For each number and each byte: where its crossing begins, and how far it is to the next.
    places: Vec<[(usize, f32); 256]>,
    steps: Vec<usize>,
    bright: Vec<f32>,
}

impl<'a> Screen<'a> {
    const FINE: usize = 4096;

    pub fn new(profile: &'a Profile) -> Self {
        let mut steps = Vec::new();
        let mut places = Vec::new();
        if let Way::Table(table, _) = &profile.way {
            let mut step = table.behind.len();
            for (side, curve) in table.sides.iter().zip(&table.before).rev() {
                places.push(std::array::from_fn(|byte| {
                    let number = curve.of(byte as f32 / 255.0).clamp(0.0, 1.0) * (side - 1) as f32;
                    let first = (number as usize).min(side - 2);
                    (first * step, number - first as f32)
                }));
                steps.push(step);
                step *= side;
            }
            places.reverse();
            steps.reverse();
        }
        let bright = (0..=Self::FINE + 1).map(|step| on_screen(step as f32 / Self::FINE as f32) * 255.0 + 0.5).collect();
        Self { profile, places, steps, bright }
    }

    pub fn show(&self, dots: &[u8]) -> Vec<u8> {
        let numbers = self.profile.numbers;
        let mut shown = Vec::with_capacity(dots.len() / numbers * 3);
        let mut last: (&[u8], [u8; 3]) = (&[], [0; 3]);
        for dot in dots.chunks_exact(numbers) {
            if dot != last.0 {
                last = (dot, self.dot(dot));
            }
            shown.extend(last.1);
        }
        shown
    }

    fn dot(&self, dot: &[u8]) -> [u8; 3] {
        let lights = match &self.profile.way {
            Way::Table(table, meeting) => {
                let made = table.behind.len();
                let mut corners = [(0, 0.0); 16];
                corners[0].1 = 1.0;
                let mut count = 1;
                for ((byte, places), step) in dot.iter().zip(&self.places).zip(&self.steps) {
                    let (first, part) = places[usize::from(*byte)];
                    for at in 0..count {
                        let (place, share) = corners[at];
                        corners[at] = (place + first, share * (1.0 - part));
                        corners[count + at] = (place + first + step, share * part);
                    }
                    count *= 2;
                }
                let mut sum = [0.0; 4];
                for &(at, share) in &corners[..count] {
                    if share > 0.0 {
                        table.colours[at..at + made].iter().zip(&mut sum).for_each(|(colour, sum)| *sum += colour * share);
                    }
                }
                meeting.lights(&table.finished(sum))
            }
            _ => self
                .profile
                .meeting(&std::array::from_fn::<_, 4, _>(|at| dot.get(at).map_or(0.0, |byte| f32::from(*byte) / 255.0))),
        };
        self.profile.mixed(lights).map(|light| {
            let at = light.clamp(0.0, 1.0) * Self::FINE as f32;
            let first = at as usize;
            (self.bright[first] + (self.bright[first + 1] - self.bright[first]) * (at - first as f32)) as u8
        })
    }
}

/// The number that makes a screen this light.
pub fn on_screen(light: f32) -> f32 {
    let light = light.clamp(0.0, 1.0);
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

/// The way back.
pub fn light(number: f32) -> f32 {
    if number <= 0.040_45 { number / 12.92 } else { ((number + 0.055) / 1.055).powf(2.4) }
}

impl Meeting {
    fn lights(self, numbers: &[f32]) -> [f32; 3] {
        let [x, y, z] = [numbers[0], numbers[1], numbers[2]];
        match self {
            Self::Xyz => [x, y, z].map(|part| part * (1.0 + 32767.0 / 32768.0)),
            Self::Lab { is_old } => {
                let (light, shift) = if is_old { (65535.0 / 65280.0, 65535.0 / 256.0) } else { (1.0, 255.0) };
                let middle = (x * light * 100.0 + 16.0) / 116.0;
                let parts = [middle + (y * shift - 128.0) / 500.0, middle, middle - (z * shift - 128.0) / 200.0];
                std::array::from_fn(|i| {
                    let part: f32 = parts[i];
                    WHITE[i] * if part > 6.0 / 29.0 { part * part * part } else { (part - 4.0 / 29.0) * (108.0 / 841.0) }
                })
            }
        }
    }

    /// The numbers for a colour without light.
    fn numbers(self, lab: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Xyz => [0.0; 3],
            Self::Lab { is_old } => {
                let (light, shift) = if is_old { (65280.0 / 65535.0, 256.0 / 65535.0) } else { (1.0, 1.0 / 255.0) };
                [lab[0] / 100.0 * light, (lab[1] + 128.0) * shift, (lab[2] + 128.0) * shift]
            }
        }
    }
}

impl Curve {
    /// The curve, and how many bytes it takes.
    fn read(data: &[u8]) -> Option<(Self, usize)> {
        let count = word(data, 8)?;
        match data.get(..4)? {
            b"curv" => {
                let steps: Option<Vec<_>> = (0..count).map(|at| Some(f32::from(short(data, 12 + at * 2)?))).collect();
                let steps = steps?;
                let curve = match steps[..] {
                    [] => Self::Same,
                    [power] => Self::Formula([power / 256.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0]),
                    _ => Self::Steps(steps.iter().map(|step| step / 65535.0).collect()),
                };
                Some((curve, 12 + count * 2))
            }
            b"para" => {
                let kind = usize::from(short(data, 8)?);
                let used = *[1, 3, 4, 5, 7].get(kind)?;
                let told: Option<Vec<_>> = (0..used).map(|at| fixed(data, 12 + at * 4)).collect();
                let told = told?;
                let formula = match (kind, &told[..]) {
                    (0, &[g]) => [g, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0],
                    (1, &[g, a, b]) => [g, a, b, 0.0, -b / a, 0.0, 0.0],
                    (2, &[g, a, b, c]) => [g, a, b, 0.0, -b / a, c, c],
                    (3, &[g, a, b, c, d]) => [g, a, b, c, d, 0.0, 0.0],
                    (4, &[g, a, b, c, d, e, f]) => [g, a, b, c, d, e, f],
                    _ => return None,
                };
                Some((Self::Formula(formula), 12 + used * 4))
            }
            _ => None,
        }
    }

    fn of(&self, number: f32) -> f32 {
        match self {
            // Lights brighter than white go on to where they are mixed.
            Self::Same => number,
            Self::Steps(steps) => {
                let at = number.clamp(0.0, 1.0) * (steps.len() - 1) as f32;
                let first = (at as usize).min(steps.len() - 2);
                steps[first] + (steps[first + 1] - steps[first]) * (at - first as f32)
            }
            &Self::Formula([g, a, b, c, d, e, f]) => {
                if number >= d {
                    (a * number + b).max(0.0).powf(g) + e
                } else {
                    c * number + f
                }
            }
        }
    }
}

impl Table {
    /// The table, and whether its colours are written the way of the older profiles.
    fn read(data: &[u8]) -> Option<(Self, bool)> {
        match data.get(..4)? {
            name @ (b"mft1" | b"mft2") => {
                let is_fine = name == b"mft2";
                let (numbers, made, side) = (usize::from(*data.get(8)?), usize::from(*data.get(9)?), usize::from(*data.get(10)?));
                let (first, last) = if is_fine { (short(data, 48)?.into(), short(data, 50)?.into()) } else { (256, 256) };
                let mut at: usize = if is_fine { 52 } else { 48 };
                let mut take = |count: usize| -> Option<Vec<f32>> {
                    let width = if is_fine { 2 } else { 1 };
                    let bytes = data.get(at..at.checked_add(count.checked_mul(width)?)?)?;
                    at += count * width;
                    Some(if is_fine {
                        bytes.chunks(2).map(|pair| f32::from(u16::from_be_bytes([pair[0], pair[1]])) / 65535.0).collect()
                    } else {
                        bytes.iter().map(|byte| f32::from(*byte) / 255.0).collect()
                    })
                };
                if !(1..=4).contains(&numbers) || !(1..=4).contains(&made) || side < 2 || first < 2 || last < 2 {
                    return None;
                }
                let curves =
                    |steps: Vec<f32>, count: usize| steps.chunks(count).map(|steps| Curve::Steps(steps.to_vec())).collect();
                let before = curves(take(numbers * first)?, first);
                let colours = take(side.checked_pow(numbers as u32)? * made)?;
                let behind = curves(take(made * last)?, last);
                Some((Self { before, sides: vec![side; numbers], colours, middle: None, behind }, is_fine))
            }
            name @ (b"mAB " | b"mBA ") => {
                let (numbers, made) = (usize::from(*data.get(8)?), usize::from(*data.get(9)?));
                if !(1..=4).contains(&numbers) || !(1..=4).contains(&made) {
                    return None;
                }
                let place = |at: usize| word(data, at).filter(|place| *place > 0);
                let curves = |place: usize, count: usize| -> Option<Vec<Curve>> {
                    let mut at = place;
                    (0..count)
                        .map(|_| {
                            let (curve, length) = Curve::read(data.get(at..)?)?;
                            at += length.next_multiple_of(4);
                            Some(curve)
                        })
                        .collect()
                };
                let straight = |count: usize| vec![Curve::Same; count];
                let is_to_meeting = name == b"mAB ";
                let near = if is_to_meeting { made } else { numbers };
                let matrix = match place(16) {
                    Some(at) => {
                        let parts: Option<Vec<_>> = (0..12).map(|part| fixed(data, at + part * 4)).collect();
                        let curves = curves(place(20)?, 3)?;
                        Some((curves, <[f32; 12]>::try_from(parts?).ok()?))
                    }
                    None => None,
                };
                let meeting = curves(place(12)?, near)?;
                let Some(grid) = place(24) else {
                    // Without a grid it is only curves and a mix of three.
                    if numbers != 3 || made != 3 || !is_to_meeting {
                        return None;
                    }
                    let corners = (0..8).flat_map(|corner| [4, 2, 1].map(|bit| f32::from(u8::from(corner & bit != 0)))).collect();
                    let table =
                        Self { before: straight(3), sides: vec![2; 3], colours: corners, middle: matrix, behind: meeting };
                    return Some((table, false));
                };
                let far = curves(place(28)?, if is_to_meeting { numbers } else { made })?;
                let sides: Vec<_> = data.get(grid..grid + numbers)?.iter().map(|side| usize::from(*side)).collect();
                if sides.iter().any(|side| *side < 2) {
                    return None;
                }
                let count = sides.iter().try_fold(made, |all, side| all.checked_mul(*side))?;
                let first = grid + 20;
                let colours = match data.get(grid + 16)? {
                    1 => data.get(first..first.checked_add(count)?)?.iter().map(|byte| f32::from(*byte) / 255.0).collect(),
                    2 => {
                        let bytes = data.get(first..first.checked_add(count.checked_mul(2)?)?)?;
                        bytes.chunks(2).map(|pair| f32::from(u16::from_be_bytes([pair[0], pair[1]])) / 65535.0).collect()
                    }
                    _ => return None,
                };
                let table = if is_to_meeting {
                    Self { before: far, sides, colours, middle: matrix, behind: meeting }
                } else {
                    // The mix before the grid is rare, and only the black is asked for this way.
                    Self { before: meeting, sides, colours, middle: None, behind: far }
                };
                Some((table, false))
            }
            _ => None,
        }
    }

    fn of(&self, dot: &[f32]) -> [f32; 4] {
        let made = self.behind.len();
        let mut places = [(0, 0.0, 0); 4];
        let mut step = made;
        for (at, place) in places.iter_mut().enumerate().take(self.sides.len()).rev() {
            let side = self.sides[at];
            let number = self.before[at].of(dot[at]).clamp(0.0, 1.0) * (side - 1) as f32;
            let first = (number as usize).min(side - 2);
            *place = (first * step, number - first as f32, step);
            step *= side;
        }
        let places = &places[..self.sides.len()];
        let mut sum = [0.0; 4];
        for corner in 0..1_usize << places.len() {
            let mut share = 1.0;
            let mut at = 0;
            for (bit, &(first, part, step)) in places.iter().enumerate() {
                let is_next = corner >> bit & 1 == 1;
                share *= if is_next { part } else { 1.0 - part };
                at += first + if is_next { step } else { 0 };
            }
            if share > 0.0 {
                self.colours[at..at + made].iter().zip(&mut sum).for_each(|(colour, sum)| *sum += colour * share);
            }
        }
        self.finished(sum)
    }

    fn finished(&self, mut sum: [f32; 4]) -> [f32; 4] {
        if let Some((curves, mix)) = &self.middle {
            let parts: [f32; 3] = std::array::from_fn(|i| curves[i].of(sum[i]));
            for (row, sum) in sum.iter_mut().enumerate().take(3) {
                *sum = (0..3).map(|i| parts[i] * mix[row * 3 + i]).sum::<f32>() + mix[9 + row];
            }
        }
        self.behind.iter().zip(&mut sum).for_each(|(curve, number)| *number = curve.of(*number));
        sum
    }
}

fn part<'a>(data: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let count = word(data, 128)?.min(200);
    let entry = (0..count).map(|number| 132 + number * 12).find(|at| data.get(*at..*at + 4) == Some(name))?;
    let first = word(data, entry + 4)?;
    data.get(first..first.checked_add(word(data, entry + 8)?)?)
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn fixed(data: &[u8], at: usize) -> Option<f32> {
    Some(i32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as f32 / 65536.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(dot: [f32; 3]) -> [u8; 3] {
        dot.map(|light| (light * 255.0).round() as u8)
    }

    fn profile(space: &[u8; 4], parts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut data = vec![0; 128];
        data[16..20].copy_from_slice(space);
        data[20..24].copy_from_slice(b"XYZ ");
        data[36..40].copy_from_slice(SIGNATURE);
        data.extend((parts.len() as u32).to_be_bytes());
        let mut at = 132 + parts.len() * 12;
        for (name, part) in parts {
            data.extend(*name);
            data.extend((at as u32).to_be_bytes());
            data.extend((part.len() as u32).to_be_bytes());
            at += part.len();
        }
        parts.iter().for_each(|(_, part)| data.extend(part));
        data
    }

    fn light(light: [f32; 3]) -> Vec<u8> {
        let numbers = light.iter().flat_map(|part| ((part * 65536.0) as i32).to_be_bytes());
        b"XYZ ".iter().copied().chain([0; 4]).chain(numbers).collect()
    }

    /// A curve that is a power.
    fn power(power: f32) -> Vec<u8> {
        let number = ((power * 256.0) as u16).to_be_bytes();
        b"curv".iter().copied().chain([0, 0, 0, 0, 0, 0, 0, 1]).chain(number).collect()
    }

    #[test]
    fn inks_look_as_on_coated_paper() {
        let coated = Profile::coated();
        assert_eq!(coated.numbers(), 4);
        for (inks, wanted) in [
            ([0.0; 4], [255; 3]),
            ([1.0, 0.0, 0.0, 0.0], [0, 174, 239]),
            ([0.0, 1.0, 0.0, 0.0], [236, 0, 140]),
            ([0.0, 0.0, 1.0, 0.0], [255, 242, 0]),
            ([0.0, 0.0, 0.0, 1.0], [35, 31, 32]),
        ] {
            let seen = bytes(coated.seen(&inks));
            assert!(seen.iter().zip(&wanted).all(|(one, other)| one.abs_diff(*other) < 5), "{inks:?} {seen:?}");
        }
    }

    #[test]
    fn many_dots_look_as_each_of_them() {
        let dots: Vec<u8> = (0..400_u32).map(|number| (number.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let shown = Screen::new(Profile::coated()).show(&dots);
        for (dot, shown) in dots.chunks(4).zip(shown.chunks(3)) {
            let one = bytes(Profile::coated().seen(&[0, 1, 2, 3].map(|ink| f32::from(dot[ink]) / 255.0)));
            assert!(one.iter().zip(shown).all(|(one, other)| one.abs_diff(*other) < 2), "{dot:?} {one:?} {shown:?}");
        }
    }

    #[test]
    fn lights_and_greys_are_led_on_by_their_curves() {
        let parts = [
            (b"rXYZ", light([0.6097, 0.3111, 0.0195])),
            (b"gXYZ", light([0.2053, 0.6257, 0.0609])),
            (b"bXYZ", light([0.1492, 0.0632, 0.7446])),
            (b"rTRC", power(2.2)),
            (b"gTRC", power(2.2)),
            (b"bTRC", power(2.2)),
        ];
        let wide = Profile::read(&profile(b"RGB ", &parts)).unwrap();
        let seen = bytes(wide.seen(&[0.2, 0.6, 0.3]));
        assert!(seen[0] < 5 && seen[1].abs_diff(154) < 3 && seen[2].abs_diff(68) < 4, "{seen:?}");
        let grey = Profile::read(&profile(b"GRAY", &[(b"kTRC", power(1.0))])).unwrap();
        assert!(bytes(grey.seen(&[0.5])).iter().all(|part| part.abs_diff(188) < 2));
    }

    #[test]
    fn written_profiles_say_what_they_were_told() {
        let screen = Profile::read(&written(2.2, Some(SCREEN)).unwrap()).unwrap();
        let red = bytes(screen.seen(&[1.0, 0.0, 0.0]));
        assert!(red[0] > 253 && red[1] < 5 && red[2] < 5, "{red:?}");
        let adobe = Profile::read(&written(ADOBE_POWER, Some(ADOBE)).unwrap()).unwrap();
        assert!(!adobe.is_ordinary());
        let seen = bytes(adobe.seen(&[0.5, 0.6, 0.4]));
        assert!(seen[0].abs_diff(116) < 2 && seen[1].abs_diff(154) < 2 && seen[2].abs_diff(99) < 2, "{seen:?}");
        let grey = Profile::read(&written(1.0, None).unwrap()).unwrap();
        assert!(!grey.is_ordinary() && bytes(grey.seen(&[0.5]))[1].abs_diff(188) < 2);
        assert!(written(2.2, Some([[0.3, 0.0]; 4])).is_none() && written(2.2, Some([[0.3, 0.3]; 4])).is_none());
    }

    #[test]
    fn broken_profiles_break_nothing() {
        for length in (0..COATED.len() - 4).step_by(7) {
            assert!(Profile::read(&COATED[..length]).is_none());
        }
        let mut number = 1_u32;
        let mut next = || {
            number = number.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (number >> 8) as usize
        };
        for _ in 0..3000 {
            // Most of what can go wrong stands in front.
            const FRONT: usize = 400;
            let mut data = COATED.to_vec();
            (0..3).for_each(|_| data[next() % FRONT] = next() as u8);
            if let Some(profile) = Profile::read(&data) {
                profile.seen(&vec![0.7; profile.numbers()]);
                Screen::new(&profile).show(&vec![200; profile.numbers()]);
            }
        }
    }
}
