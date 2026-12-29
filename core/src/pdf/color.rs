//! Colour spaces, and what a colour in one of them becomes in the drawing.

use std::rc::Rc;

use crate::error::{Error, Result, damaged};
use crate::pdf::file::File;
use crate::pdf::function::Function;
use crate::pdf::object::{Dict, Object, readable};
use crate::vector::Color;

const MAX_DEPTH: usize = 8;

#[derive(Debug)]
pub enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab {
        range: Vec<f64>,
    },
    Indexed {
        base: Rc<Space>,
        table: Vec<u8>,
    },
    /// Named inks, with the colour that stands for them.
    Inks {
        names: Vec<String>,
        base: Rc<Space>,
        tint: Function,
    },
    /// The space colours the pattern when it has no colour of its own.
    /// Holds the space of the one colour that a pattern without colours of its own is painted in.
    Pattern(Option<Rc<Space>>),
}

impl Space {
    /// `resources` names the spaces of the page; a space may also stand in the content itself.
    pub fn read(file: &File, object: &Object, resources: &Dict) -> Result<Rc<Self>> {
        Self::read_part(file, object, resources, 0)
    }

    fn read_part(file: &File, object: &Object, resources: &Dict, depth: usize) -> Result<Rc<Self>> {
        if depth > MAX_DEPTH {
            return damaged("colour spaces nested too deeply");
        }
        let object = file.resolve(object);
        if let Some(name) = object.name() {
            return Ok(Rc::new(match name {
                "DeviceGray" | "CalGray" | "G" => Self::Gray,
                "DeviceRGB" | "CalRGB" | "RGB" => Self::Rgb,
                "DeviceCMYK" | "CMYK" => Self::Cmyk,
                "Pattern" => Self::Pattern(None),
                other => {
                    let Some(named) = file.dict(resources.get("ColorSpace")).get(other).cloned() else {
                        return damaged(format!("the colour space {other} is not listed"));
                    };
                    return Self::read_part(file, &named, resources, depth + 1);
                }
            }));
        }
        let Some(parts) = object.array() else { return damaged("a colour space is missing") };
        let part = |index: usize| parts.get(index).map_or(Object::Null, |part| file.resolve(part));
        let space = |index: usize| Self::read_part(file, &part(index), resources, depth + 1);
        Ok(Rc::new(match part(0).name().unwrap_or_default() {
            "ICCBased" => {
                let profile = file.dict(parts.get(1));
                match file.entry(&profile, "N").number().map(|count| count as usize) {
                    Some(1) => Self::Gray,
                    Some(3) => {
                        let lab = file
                            .entry(&profile, "Alternate")
                            .array()
                            .is_some_and(|parts| parts.first().and_then(Object::name) == Some("Lab"));
                        if lab {
                            return Self::read_part(file, &file.entry(&profile, "Alternate"), resources, depth + 1);
                        }
                        Self::Rgb
                    }
                    Some(4) => Self::Cmyk,
                    _ => return damaged("a colour profile has a wrong number of channels"),
                }
            }
            "CalGray" | "DeviceGray" | "G" => Self::Gray,
            "CalRGB" | "DeviceRGB" | "RGB" => Self::Rgb,
            "DeviceCMYK" | "CMYK" => Self::Cmyk,
            "Lab" => {
                let settings = file.dict(parts.get(1));
                let range = settings.get("Range").map(|value| file.numbers(value)).unwrap_or_default();
                Self::Lab { range: if range.len() == 4 { range } else { vec![-100.0, 100.0, -100.0, 100.0] } }
            }
            "Indexed" | "I" => {
                let table = match part(3) {
                    Object::String(bytes) => bytes.to_vec(),
                    Object::Stream(stream) => file.unpack_stream(&stream)?,
                    _ => return damaged("an indexed colour space has no colours"),
                };
                Self::Indexed { base: space(1)?, table }
            }
            "Separation" => {
                let names = vec![readable(part(1).name().unwrap_or_default())];
                Self::Inks { names, base: space(2)?, tint: Function::read(file, &part(3))? }
            }
            "DeviceN" => {
                let names =
                    part(1).array().unwrap_or_default().iter().filter_map(|n| file.resolve(n).name().map(readable)).collect();
                Self::Inks { names, base: space(2)?, tint: Function::read(file, &part(3))? }
            }
            "Pattern" => Self::Pattern(parts.get(1).map(|_| space(1)).transpose()?),
            other => return Err(Error::Unsupported(format!("the colour space {other}"))),
        }))
    }

    pub fn components(&self) -> usize {
        match self {
            Self::Gray | Self::Indexed { .. } => 1,
            Self::Rgb | Self::Lab { .. } => 3,
            Self::Cmyk => 4,
            Self::Inks { names, .. } => names.len(),
            Self::Pattern(base) => base.as_ref().map_or(0, |base| base.components()),
        }
    }

    /// The colour a space starts with: black, or full ink.
    pub fn initial(&self) -> Vec<f64> {
        match self {
            Self::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Self::Inks { names, .. } => vec![1.0; names.len()],
            _ => vec![0.0; self.components()],
        }
    }

    pub fn color(&self, parts: &[f64]) -> Color {
        let raw = |index: usize| parts.get(index).copied().unwrap_or(0.0);
        let part = |index: usize| raw(index).clamp(0.0, 1.0);
        match self {
            Self::Pattern(Some(base)) => base.color(parts),
            Self::Gray | Self::Pattern(None) => Color::Gray(part(0)),
            Self::Rgb => Color::Rgb([part(0), part(1), part(2)]),
            Self::Cmyk => Color::Cmyk([part(0), part(1), part(2), part(3)]),
            Self::Lab { range } => {
                let axis = |value: f64, at: usize| value.max(range[at]).min(range[at + 1]);
                lab_to_rgb([raw(0).clamp(0.0, 100.0), axis(raw(1), 0), axis(raw(2), 2)])
            }
            Self::Indexed { base, table } => {
                let width = base.components();
                let at = raw(0).max(0.0) as usize * width;
                let entry: Vec<_> = (at..at + width).map(|at| f64::from(*table.get(at).unwrap_or(&0)) / 255.0).collect();
                base.color(&base.in_range(&entry))
            }
            Self::Inks { names, base, tint } => {
                let parts: Vec<_> = (0..names.len()).map(part).collect();
                base.color(&tint.at(&parts))
            }
        }
    }

    /// Values of 0 to 1, as pictures and tables hold them, in the space's own range.
    pub fn in_range(&self, parts: &[f64]) -> Vec<f64> {
        let mut parts = parts.to_vec();
        if let (Self::Lab { range }, [l, a, b]) = (self, &mut parts[..]) {
            *l *= 100.0;
            *a = range[0] + *a * (range[1] - range[0]);
            *b = range[2] + *b * (range[3] - range[2]);
        }
        parts
    }

    /// The inks that are lost when their colour is written instead of their name.
    pub fn spot_inks(&self) -> Vec<&str> {
        const PROCESS: [&str; 6] = ["Cyan", "Magenta", "Yellow", "Black", "None", "All"];
        match self {
            Self::Inks { names, .. } => names.iter().map(String::as_str).filter(|name| !PROCESS.contains(name)).collect(),
            Self::Indexed { base, .. } => base.spot_inks(),
            _ => Vec::new(),
        }
    }

    /// Ink named «None» leaves no mark.
    pub fn is_invisible(&self) -> bool {
        matches!(self, Self::Inks { names, .. } if names.iter().all(|name| name == "None"))
    }
}

fn lab_to_rgb([l, a, b]: [f64; 3]) -> Color {
    let middle = (l + 16.0) / 116.0;
    let back = |t: f64| if t > 6.0 / 29.0 { t.powi(3) } else { 3.0 * (6.0_f64 / 29.0).powi(2) * (t - 4.0 / 29.0) };
    // Lab counts from its own white; sRGB's is D65.
    let [x, y, z] =
        [(middle + a / 500.0, 0.95047), (middle, 1.0), (middle - b / 200.0, 1.08883)].map(|(t, light)| back(t) * light);
    let rows = [[3.2406, -1.5372, -0.4986], [-0.9689, 1.8758, 0.0415], [0.0557, -0.2040, 1.0570]];
    Color::Rgb(rows.map(|row| {
        let light = (row[0] * x + row[1] * y + row[2] * z).clamp(0.0, 1.0);
        if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_white_and_red() {
        let Color::Rgb(white) = lab_to_rgb([100.0, 0.0, 0.0]) else { panic!("not RGB") };
        assert!(white.iter().all(|part| *part > 0.995));
        let Color::Rgb([r, g, b]) = lab_to_rgb([53.24, 80.09, 67.2]) else { panic!("not RGB") };
        assert!(r > 0.99 && g < 0.02 && b < 0.02);
    }

    #[test]
    fn an_indexed_colour() {
        let space = Space::Indexed { base: Rc::new(Space::Rgb), table: vec![0, 0, 0, 255, 0, 51] };
        assert_eq!(space.color(&[1.0]), Color::Rgb([1.0, 0.0, 0.2]));
    }
}
