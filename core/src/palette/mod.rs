//! Colour palettes: those of Adobe's programs and of GIMP, those in style sheets, and the one of a picture.

mod adobe;
mod chart;
mod gimp;
mod names;
mod sheets;
mod taken;

use std::fs;
use std::path::Path;

pub use adobe::is_aco;
pub use sheets::colour;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media;
use crate::profile::{self, Profile};

/// More is no palette.
const LARGEST: u64 = 1 << 25;

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Ase | Kind::Aco | Kind::Act | Kind::Gpl | Kind::Css)
}

pub fn can(from: Kind, to: Kind) -> bool {
    from != to && (is(from) && (is(to) || matches!(to, Kind::Png | Kind::Pdf)) || media::is_picture(from) && is(to))
}

/// A colour in the numbers that its file has. All go from 0 to 1, but not those of Lab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Colour {
    Rgb([f32; 3]),
    /// How much of each ink.
    Cmyk([f32; 4]),
    Lab([f32; 3]),
    /// How light it is.
    Grey(f32),
}

impl Colour {
    pub fn of_bytes(bytes: [u8; 3]) -> Self {
        Self::Rgb(bytes.map(|byte| f32::from(byte) / 255.0))
    }

    /// Red, green and blue of a screen.
    pub fn seen(self) -> [f32; 3] {
        let seen = match self {
            Self::Rgb(lights) => lights,
            Self::Cmyk(inks) => Profile::coated().seen(&inks),
            Self::Lab(lab) => profile::of_lab(lab),
            Self::Grey(light) => [light; 3],
        };
        seen.map(|light| light.clamp(0.0, 1.0))
    }

    pub fn bytes(self) -> [u8; 3] {
        self.seen().map(|light| (light * 255.0).round() as u8)
    }

    pub fn hex(self) -> String {
        let [red, green, blue] = self.bytes();
        format!("#{red:02x}{green:02x}{blue:02x}")
    }

    /// As a person writes it: `CMYK 0 50 100 0`.
    fn told(self) -> String {
        let whole = |part: f32| (part * 100.0).round();
        match self {
            Self::Rgb(_) => {
                let [red, green, blue] = self.bytes();
                format!("RGB {red} {green} {blue}")
            }
            Self::Cmyk(inks) => format!("CMYK {}", inks.map(|ink| whole(ink).to_string()).join(" ")),
            Self::Lab(lab) => format!("Lab {}", lab.map(|part| (part.round() + 0.0).to_string()).join(" ")),
            Self::Grey(light) => format!("K {}", whole(1.0 - light)),
        }
    }
}

/// What a colour is for a printer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Plain,
    /// All that is painted with it follows when it changes.
    Global,
    /// An ink of its own.
    Spot,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub name: String,
    pub colour: Colour,
    pub sort: Sort,
    /// Its place in the list of groups.
    pub group: Option<usize>,
}

impl Swatch {
    fn plain(name: impl Into<String>, colour: Colour) -> Self {
        Self { name: name.into(), colour, sort: Sort::Plain, group: None }
    }

    /// Its name, or its numbers as Illustrator names a colour without one.
    fn name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let list = |letters: &str, numbers: &[f32]| {
            let parts = letters.chars().zip(numbers).map(|(letter, number)| format!("{letter}={}", number.round() + 0.0));
            parts.collect::<Vec<_>>().join(" ")
        };
        match self.colour {
            Colour::Rgb(lights) => list("RGB", &lights.map(|light| light * 255.0)),
            Colour::Cmyk(inks) => list("CMYK", &inks.map(|ink| ink * 100.0)),
            Colour::Lab(lab) => list("Lab", &lab),
            Colour::Grey(light) => list("K", &[(1.0 - light) * 100.0]),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub name: String,
    pub groups: Vec<String>,
    pub swatches: Vec<Swatch>,
}

impl Palette {
    /// Each run of colours that belong together, with the name of its group.
    fn runs(&self) -> impl Iterator<Item = (Option<&str>, &[Swatch])> {
        let runs = self.swatches.chunk_by(|one, next| one.group == next.group);
        runs.map(|run| (run[0].group.and_then(|group| self.groups.get(group)).map(String::as_str), run))
    }
}

/// What a file lacks, each thing told once.
#[derive(Default)]
struct Lost(Vec<String>);

impl Lost {
    fn add_if(&mut self, is_so: bool, what: &str) {
        if is_so && !self.0.iter().any(|told| told == what) {
            self.0.push(what.to_owned());
        }
    }
}

const GROUPS: &str = "the groups are not there, all colours stand in one row";
const SPOT: &str = "spot colours became ordinary ones";
const ONLY_RGB: &str = "colours of other kinds became RGB, as a screen shows them";
const NAMES: &str = "the names of the colours are not there";
const FEW: &str = "only the first 256 colours are there";
const MOST_SHOWN: usize = 600;
const ONLY_SHOWN: &str = "only the first 600 colours are there";
const CLEAR: &str = "how far one sees through the colours is not there";
const BOOKS: &str = "colours that the file only names by their number in a colour book are not there";

impl Lost {
    /// For kinds that hold red, green and blue and nothing else.
    fn only_rgb(&mut self, palette: &Palette) {
        let is_other = |swatch: &Swatch| !matches!(swatch.colour, Colour::Rgb(_));
        self.add_if(palette.swatches.iter().any(is_other), ONLY_RGB);
        self.no_spot(palette);
    }

    fn no_spot(&mut self, palette: &Palette) {
        self.add_if(palette.swatches.iter().any(|swatch| swatch.sort == Sort::Spot), SPOT);
    }
}

fn read(input: &Path, from: Kind, lost: &mut Lost) -> Result<Palette> {
    if media::is_picture(from) {
        return taken::of(input, from);
    }
    if fs::metadata(input)?.len() > LARGEST {
        return Err(Error::Unsupported("palettes of that size".into()));
    }
    let data = fs::read(input)?;
    match from {
        Kind::Ase => adobe::read_ase(&data),
        Kind::Aco => adobe::read_aco(&data, lost),
        Kind::Act => adobe::read_act(&data),
        Kind::Gpl => gimp::read(&crate::charset::read(&data, None).text),
        _ => sheets::read(&crate::charset::read(&data, None).text, lost),
    }
}

/// Writes `input`, a palette or a picture of the kind `from`, as a `to` file.
pub fn convert(input: &Path, (from, to): (Kind, Kind), output: &Path) -> Result<Vec<Loss>> {
    let mut lost = Lost::default();
    let mut palette = read(input, from, &mut lost)?;
    if palette.swatches.is_empty() {
        return Err(Error::Lacks("colour"));
    }
    if palette.name.is_empty() {
        palette.name = input.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    }
    let made = match to {
        Kind::Ase => adobe::write_ase(&palette),
        Kind::Aco => adobe::write_aco(&palette, &mut lost),
        Kind::Act => adobe::write_act(&palette, &mut lost),
        Kind::Gpl => gimp::write(&palette, &mut lost).into_bytes(),
        Kind::Css => sheets::write(&palette).into_bytes(),
        Kind::Png => {
            lost.add_if(palette.swatches.len() > MOST_SHOWN, ONLY_SHOWN);
            palette.swatches.truncate(MOST_SHOWN);
            let dots = if palette.swatches.len() > chart::MANY { 2.0 } else { 3.0 };
            chart::of(&palette, true)?.png(dots)?
        }
        _ => chart::of(&palette, false)?.pdf()?,
    };
    fs::write(output, made)?;
    Ok(lost.0.into_iter().map(|what| Loss { layer: String::new(), what }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Palette {
        let swatch = |name: &str, colour, sort, group| Swatch { name: name.into(), colour, sort, group };
        Palette {
            name: "Örnek".into(),
            groups: vec!["Sıcak".into(), "Serin".into()],
            swatches: vec![
                swatch("Zemin", Colour::of_bytes([250, 245, 235]), Sort::Plain, None),
                swatch("Kırmızı çok", Colour::Cmyk([0.0, 0.9, 0.85, 0.05]), Sort::Global, Some(0)),
                swatch("Marka 1", Colour::Lab([52.0, 60.0, -13.0]), Sort::Spot, Some(0)),
                swatch("Gece", Colour::of_bytes([18, 24, 56]), Sort::Plain, Some(1)),
                swatch("Gri", Colour::Grey(0.5), Sort::Plain, None),
            ],
        }
    }

    #[test]
    fn a_colour_without_a_name_is_called_by_its_numbers() {
        assert_eq!(Swatch::plain("", Colour::of_bytes([255, 0, 10])).name(), "R=255 G=0 B=10");
        assert_eq!(Swatch::plain("", Colour::Cmyk([0.0, 0.5, 1.0, 0.0])).name(), "C=0 M=50 Y=100 K=0");
        assert_eq!(Colour::Lab([50.0, -0.2, 3.0]).told(), "Lab 50 0 3");
        assert_eq!(Colour::Grey(0.25).told(), "K 75");
    }

    #[test]
    fn runs_keep_the_order() {
        let palette = sample();
        let runs: Vec<_> = palette.runs().map(|(name, run)| (name, run.len())).collect();
        assert_eq!(runs, [(None, 1), (Some("Sıcak"), 2), (Some("Serin"), 1), (None, 1)]);
    }
}
