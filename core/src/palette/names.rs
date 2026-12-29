//! Plain English names for colours that nobody named.

use std::collections::HashSet;

use super::Swatch;
use super::sheets::to_ok;

/// Where each hue ends, in degrees around the grey, its name, and what it is called when it is dark.
const HUES: [(f32, &str, &str); 14] = [
    (12.0, "pink", "wine red"),
    (38.0, "red", "red"),
    (52.0, "orange red", "rust brown"),
    (75.0, "orange", "brown"),
    (97.0, "gold", "olive brown"),
    (115.0, "yellow", "olive"),
    (133.0, "lime green", "olive green"),
    (160.0, "green", "green"),
    (190.0, "teal", "teal"),
    (225.0, "turquoise", "petrol blue"),
    (245.0, "sky blue", "steel blue"),
    (280.0, "blue", "blue"),
    (318.0, "purple", "purple"),
    (345.0, "magenta", "plum"),
];

/// Such as `deep blue` or `pale yellow`.
fn name(colour: [f32; 3]) -> String {
    let [light, red, yellow] = to_ok(colour);
    let (strong, hue) = (red.hypot(yellow), yellow.atan2(red).to_degrees().rem_euclid(360.0));
    if strong < 0.012 {
        let grey = match light {
            0.985.. => "white",
            0.93.. => "off-white",
            0.8.. => "light grey",
            0.55.. => "grey",
            0.3.. => "dark grey",
            0.14.. => "near black",
            _ => "black",
        };
        return grey.into();
    }
    if strong < 0.035 {
        let is_warm = !(110.0..330.0).contains(&hue);
        return match (light, is_warm) {
            (0.95.., true) => "ivory",
            (0.85.., true) => "cream",
            (0.95.., false) => "cool white",
            (0.6.., true) => "warm grey",
            (0.6.., false) => "cool grey",
            (0.25.., true) => "dark warm grey",
            (0.25.., false) => "dark cool grey",
            _ => "near black",
        }
        .into();
    }
    // What is left of the circle is pink again.
    let (_, plain, dark) = HUES.into_iter().find(|(end, ..)| hue < *end).unwrap_or(HUES[0]);
    // Yellow is never dark: it turns into another colour much sooner.
    let is_dark = light < if (52.0..133.0).contains(&hue) { 0.66 } else { 0.42 };
    let base = if is_dark { dark } else { plain };
    let how = match light {
        ..0.3 => "dark ",
        ..0.42 if base == plain || dark == plain => "deep ",
        0.88.. if strong < 0.1 => "pale ",
        0.72.. if strong < 0.1 => "soft ",
        _ if strong < 0.07 => "muted ",
        _ if strong > 0.2 => "bright ",
        _ => "",
    };
    format!("{how}{base}")
}

/// Names every colour, each differently.
pub fn give(swatches: &mut [Swatch]) {
    let mut taken = HashSet::new();
    for swatch in swatches {
        let mut name = name(swatch.colour.seen());
        name[..1].make_ascii_uppercase();
        let numbered = (2..).map(|number| format!("{name} {number}"));
        let free = std::iter::once(name.clone()).chain(numbered).find(|name| taken.insert(name.clone()));
        swatch.name = free.unwrap_or(name);
    }
}

#[cfg(test)]
mod tests {
    use super::super::Colour;
    use super::*;

    #[test]
    fn colours_are_called_what_people_call_them() {
        for (colour, expected) in [
            ([255, 255, 255], "white"),
            ([0, 0, 0], "black"),
            ([128, 128, 128], "grey"),
            ([245, 240, 230], "ivory"),
            ([255, 0, 0], "bright red"),
            ([255, 221, 0], "yellow"),
            ([90, 50, 30], "muted brown"),
            ([20, 60, 90], "deep steel blue"),
            ([0, 122, 255], "blue"),
            ([250, 200, 210], "soft pink"),
            ([120, 144, 90], "olive green"),
        ] {
            let told = name(Colour::of_bytes(colour).seen());
            assert!(told.contains(expected.split(' ').next_back().unwrap()), "{colour:?} is {expected}, not {told}");
        }
        let mut two = vec![Swatch::plain("", Colour::of_bytes([255, 0, 0])), Swatch::plain("", Colour::of_bytes([254, 0, 0]))];
        give(&mut two);
        assert_eq!([&two[0].name, &two[1].name], ["Bright red", "Bright red 2"]);
    }
}
