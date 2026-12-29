//! How the colours of two layers mix. All numbers run from 0 to 1, where 1 is all light, or no ink.

use crate::document::Blend;

/// The colour where a solid dot lies on a solid one. The numbers of a dot are one for grey, three for lights and four for inks.
pub fn mix(blend: Blend, below: &[f32], above: &[f32], to: &mut [f32]) {
    match blend {
        Blend::Normal | Blend::Dissolve => to.copy_from_slice(above),
        Blend::Hue | Blend::Saturation | Blend::Color | Blend::Luminosity => {
            let ([b0, b1, b2, ..], [a0, a1, a2, ..]) = (below, above) else {
                // Grey has a light and no colour.
                return to.copy_from_slice(if blend == Blend::Luminosity { above } else { below });
            };
            let (below_, above_) = ([*b0, *b1, *b2], [*a0, *a1, *a2]);
            let mixed = match blend {
                Blend::Hue => with_light(with_strength(above_, strength(below_)), light(below_)),
                Blend::Saturation => with_light(with_strength(below_, strength(above_)), light(below_)),
                Blend::Color => with_light(above_, light(below_)),
                _ => with_light(below_, light(above_)),
            };
            to[..3].copy_from_slice(&mixed);
            if let [.., black] = to
                && below.len() == 4
            {
                *black = if blend == Blend::Luminosity { above[3] } else { below[3] };
            }
        }
        Blend::DarkerColor | Blend::LighterColor => {
            // By how light the eye finds them: Photoshop does not go by the sum of the numbers, though its help says so.
            let shine = |dot: &[f32]| match *dot {
                [r, g, b] => light([r, g, b]),
                [r, g, b, black] => light([r, g, b]) * black,
                _ => dot.iter().sum(),
            };
            let (over, under) = (shine(above), shine(below));
            let is_above = if blend == Blend::DarkerColor { over < under } else { over > under };
            to.copy_from_slice(if is_above { above } else { below });
        }
        _ => to.iter_mut().zip(below).zip(above).for_each(|((to, below), above)| *to = number(blend, *below, *above)),
    }
}

/// For the modes that take each colour by itself.
fn number(blend: Blend, below: f32, above: f32) -> f32 {
    let dodge = |below: f32, above: f32| match (below, above) {
        (b, _) if b <= 0.0 => 0.0,
        (_, a) if a >= 1.0 => 1.0,
        _ => (below / (1.0 - above)).min(1.0),
    };
    let burn = |below: f32, above: f32| match (below, above) {
        (b, _) if b >= 1.0 => 1.0,
        (_, a) if a <= 0.0 => 0.0,
        _ => (1.0 - (1.0 - below) / above).max(0.0),
    };
    let hard = |below: f32, above: f32| {
        if above <= 0.5 { 2.0 * below * above } else { 1.0 - 2.0 * (1.0 - below) * (1.0 - above) }
    };
    match blend {
        Blend::Multiply => below * above,
        Blend::Screen => below + above - below * above,
        Blend::Overlay => hard(above, below),
        Blend::HardLight => hard(below, above),
        Blend::SoftLight if above <= 0.5 => below - (1.0 - 2.0 * above) * below * (1.0 - below),
        Blend::SoftLight => below + (2.0 * above - 1.0) * (below.sqrt() - below),
        Blend::Darken => below.min(above),
        Blend::Lighten => below.max(above),
        Blend::ColorDodge => dodge(below, above),
        Blend::ColorBurn => burn(below, above),
        Blend::Add => (below + above).min(1.0),
        Blend::LinearBurn => (below + above - 1.0).max(0.0),
        Blend::Subtract => (below - above).max(0.0),
        Blend::Divide if above <= 0.0 => 1.0,
        Blend::Divide => (below / above).min(1.0),
        Blend::Difference => (below - above).abs(),
        Blend::Exclusion => below + above - 2.0 * below * above,
        Blend::VividLight if above <= 0.5 => burn(below, 2.0 * above),
        Blend::VividLight => dodge(below, 2.0 * above - 1.0),
        Blend::LinearLight => (below + 2.0 * above - 1.0).clamp(0.0, 1.0),
        Blend::PinLight => below.min(2.0 * above).max(2.0 * above - 1.0),
        // Less than half a step of 255 below is the rounding of the file.
        Blend::HardMix => f32::from(below + above >= 1.0 - 0.002),
        _ => above,
    }
}

/// Where the fill of a layer is not solid, these modes do not thin the layer but its effect: the colour comes nearer to the
/// one that changes nothing. Says whether the mode is one of them.
pub fn thin(blend: Blend, fill: f32, dot: &mut [f32]) -> bool {
    let nothing = match blend {
        Blend::ColorBurn | Blend::LinearBurn => 1.0,
        Blend::ColorDodge | Blend::Add | Blend::Difference => 0.0,
        Blend::VividLight | Blend::LinearLight | Blend::HardMix => 0.5,
        _ => return false,
    };
    dot.iter_mut().for_each(|number| *number = nothing + (*number - nothing) * fill);
    true
}

pub fn light([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn strength(dot: [f32; 3]) -> f32 {
    dot.into_iter().fold(0.0, f32::max) - dot.into_iter().fold(1.0, f32::min)
}

/// The same colour as light as asked; what would be out of reach comes nearer to grey.
fn with_light(dot: [f32; 3], wanted: f32) -> [f32; 3] {
    let more = wanted - light(dot);
    let dot = dot.map(|number| number + more);
    let (least, most) = (dot.into_iter().fold(f32::MAX, f32::min), dot.into_iter().fold(f32::MIN, f32::max));
    let light = light(dot);
    let nearer = |part: f32| dot.map(|number| light + (number - light) * part);
    if least < 0.0 && light > least {
        nearer(light / (light - least))
    } else if most > 1.0 && most > light {
        nearer((1.0 - light) / (most - light))
    } else {
        dot
    }
}

/// The same hue, its strongest and its weakest number as far apart as asked.
fn with_strength(dot: [f32; 3], wanted: f32) -> [f32; 3] {
    let least = dot.into_iter().fold(1.0, f32::min);
    let own = strength(dot);
    if own <= 0.0 { [0.0; 3] } else { dot.map(|number| (number - least) * wanted / own) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_mix_as_they_should() {
        let mixed = |blend, below: &[f32], above: &[f32]| {
            let mut to = vec![0.0; below.len()];
            mix(blend, below, above, &mut to);
            to.iter().map(|number| (number * 100.0).round() as i32).collect::<Vec<_>>()
        };
        assert_eq!(mixed(Blend::Multiply, &[0.5], &[0.5]), [25]);
        assert_eq!(mixed(Blend::LinearLight, &[0.5], &[0.6]), [70]);
        assert_eq!(mixed(Blend::VividLight, &[0.5], &[0.75]), [100]);
        assert_eq!(mixed(Blend::HardMix, &[0.5], &[0.4]), [0]);
        assert_eq!(mixed(Blend::Divide, &[0.2], &[0.4]), [50]);
        assert_eq!(mixed(Blend::Color, &[0.5, 0.5, 0.5], &[1.0, 0.0, 0.0]), [100, 29, 29]);
        assert_eq!(mixed(Blend::Luminosity, &[1.0, 0.0, 0.0], &[0.3, 0.3, 0.3]), [100, 0, 0]);
        assert_eq!(mixed(Blend::Saturation, &[1.0, 0.0, 0.0], &[0.3, 0.3, 0.3]), [30, 30, 30]);
        assert_eq!(mixed(Blend::Hue, &[0.6, 0.2, 0.2, 0.9], &[0.0, 0.0, 1.0, 0.1]), [28, 28, 68, 90]);
        let is_darker = |above: [u8; 3]| {
            let [below, above] = [[225, 161, 49], above].map(|dot| dot.map(|number: u8| f32::from(number) / 255.0));
            let mut to = [0.0; 3];
            mix(Blend::DarkerColor, &below, &above, &mut to);
            to == above
        };
        // What Photoshop showed.
        assert!(is_darker([174, 154, 194]));
        for lighter in [[174, 174, 174], [194, 154, 174], [154, 194, 174], [200, 200, 0]] {
            assert!(!is_darker(lighter));
        }
        let mut dot = [1.0];
        assert!(thin(Blend::LinearLight, 0.5, &mut dot) && dot == [0.75] && !thin(Blend::Multiply, 0.5, &mut dot));
    }
}
