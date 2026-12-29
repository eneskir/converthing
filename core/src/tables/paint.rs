//! How the cells of a sheet look beside their numbers: what the letters are like, and the colour behind them.

use std::hash::{Hash, Hasher};

use crate::writing::Align;
use crate::xml::Element;

pub type Colour = [u8; 3];

pub const BLACK: Colour = [0; 3];
/// Of words that lead somewhere, in Excel and Word.
pub const LINK: Colour = [5, 99, 193];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Paint {
    pub is_bold: bool,
    pub is_italic: bool,
    pub is_underlined: bool,
    pub is_struck: bool,
    /// Of its letters, where they are not black.
    pub ink: Option<Colour>,
    /// Of the cell behind them.
    pub ground: Option<Colour>,
    pub side: Align,
}

impl Hash for Paint {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let marks = [self.is_bold, self.is_italic, self.is_underlined, self.is_struck];
        (marks, self.ink, self.ground, self.side as u8).hash(state);
    }
}

impl Paint {
    /// Without what programs give words only because they lead somewhere.
    pub fn without_link(self) -> Self {
        let is_link = self.is_underlined && [Some(LINK), Some([0, 0, 255])].contains(&self.ink);
        if is_link { Self { is_underlined: false, ink: None, ..self } } else { self }
    }

    /// The colour of the letters when something else has to know it: on a ground of their own, letters are black in Excel,
    /// where other programs may choose what can be read best.
    pub fn told_ink(&self) -> Option<Colour> {
        self.ink.or(self.ground.map(|_| BLACK))
    }
}

/// What a page says of cells with this paint.
pub fn in_css(paint: &Paint) -> String {
    let lines = [(paint.is_underlined, "underline"), (paint.is_struck, "line-through")];
    let lines: Vec<_> = lines.iter().filter(|(is_there, _)| *is_there).map(|(_, line)| *line).collect();
    let side = match paint.side {
        Align::Usual => "",
        Align::Left => "left",
        Align::Middle => "center",
        Align::Right => "right",
        Align::Both => "justify",
    };
    let says = [
        ("font-weight", if paint.is_bold { "bold" } else { "" }.to_owned()),
        ("font-style", if paint.is_italic { "italic" } else { "" }.to_owned()),
        ("text-decoration", lines.join(" ")),
        ("color", paint.told_ink().map(written).unwrap_or_default()),
        ("background", paint.ground.map(written).unwrap_or_default()),
        ("text-align", side.to_owned()),
    ];
    says.iter().filter(|(_, value)| !value.is_empty()).map(|(name, value)| format!(" {name}: {value};")).collect()
}

/// `#1f77b4` and `1F77B4`; of eight digits, the first two say how much is seen of it.
pub fn read(text: &str) -> Option<Colour> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let digits = if digits.len() == 8 { digits.get(2..)? } else { digits };
    let number = u32::from_str_radix(digits, 16).ok().filter(|_| digits.len() == 6)?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}

pub fn written([red, green, blue]: Colour) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// The colours that older workbooks name by a number, from the eighth on.
const NUMBERED: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000,
    0x800080, 0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF,
    0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99,
    0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696,
    0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

fn numbered(number: usize) -> Option<Colour> {
    // The first eight are there twice.
    let at = if number < 8 { number } else { number - 8 };
    NUMBERED.get(at).map(|&colour| [(colour >> 16) as u8, (colour >> 8) as u8, colour as u8])
}

/// The colours that a code for numbers names by a word.
const NAMED: [(&str, usize); 8] =
    [("black", 8), ("white", 9), ("red", 10), ("green", 11), ("blue", 12), ("yellow", 13), ("magenta", 14), ("cyan", 15)];

/// `Red` or `Color 10`, as they stand in a code for numbers.
pub fn named(word: &str) -> Option<Colour> {
    let word = word.to_ascii_lowercase();
    let number = NAMED.iter().find(|(name, _)| *name == word).map(|(_, number)| *number);
    numbered(number.or_else(|| Some(word.strip_prefix("color")?.trim().parse::<usize>().ok().filter(|&own| own > 0)? + 7))?)
}

/// The word that a code for numbers has for a colour.
pub fn name_of(colour: Colour) -> Option<String> {
    let at = (8..64).find(|&number| numbered(number) == Some(colour))?;
    Some(NAMED.iter().find(|(_, number)| *number == at).map_or_else(|| format!("Color{}", at - 7), |(name, _)| name.to_string()))
}

/// The colours that a workbook takes from its theme, in the order in which cells name them.
#[derive(Default)]
pub struct Theme(Vec<Colour>);

impl Theme {
    pub fn read(theme: &Element) -> Self {
        let colour = |place: &Element| {
            let told = place.children().next()?;
            read(told.get("lastClr").or(told.get("val"))?)
        };
        let all = theme.find("clrScheme").map(|scheme| scheme.children().map(|place| colour(place).unwrap_or(BLACK)).collect());
        let mut all: Vec<Colour> = all.unwrap_or_default();
        // In the theme the dark ones stand first, for the cells the light ones do.
        if all.len() > 3 {
            all.swap(0, 1);
            all.swap(2, 3);
        }
        Self(all)
    }

    /// What an element such as `fgColor` means; nothing where that is up to the program.
    pub fn colour(&self, told: &Element) -> Option<Colour> {
        const BY_ITSELF: usize = 64;
        let number = |name: &str| told.get(name).and_then(|number| number.parse::<usize>().ok());
        let plain = if let Some(rgb) = told.get("rgb") {
            read(rgb)?
        } else if let Some(at) = number("theme") {
            *self.0.get(at)?
        } else {
            numbered(number("indexed").filter(|&number| number < BY_ITSELF)?)?
        };
        let tint = told.get("tint").and_then(|tint| tint.parse::<f64>().ok()).filter(|tint| tint.abs() <= 1.0);
        Some(tint.map_or(plain, |tint| tinted(plain, tint)))
    }
}

/// The colour made lighter, or darker below zero, without changing its hue.
fn tinted(colour: Colour, tint: f64) -> Colour {
    let [red, green, blue] = colour.map(|part| f64::from(part) / 255.0);
    let (most, least) = (red.max(green).max(blue), red.min(green).min(blue));
    let (light, range) = ((most + least) / 2.0, most - least);
    let strength = if range == 0.0 { 0.0 } else { range / (1.0 - (2.0 * light - 1.0).abs()) };
    let light = if tint < 0.0 { light * (1.0 + tint) } else { light + (1.0 - light) * tint };
    let new_range = (1.0 - (2.0 * light - 1.0).abs()) * strength;
    let part = |part: f64| {
        let share = if range == 0.0 { 0.5 } else { (part - least) / range };
        ((light - new_range / 2.0 + share * new_range) * 255.0).round() as u8
    };
    [part(red), part(green), part(blue)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_told_in_many_ways() {
        assert_eq!(
            [read("#1f77b4"), read("FF1F77B4"), read("1F77"), read("#ışık")],
            [Some([31, 119, 180]), Some([31, 119, 180]), None, None]
        );
        assert_eq!(
            [named("Red"), named("Color 10"), named("Color0"), named("h")],
            [Some([255, 0, 0]), Some([0, 128, 0]), None, None]
        );
        assert_eq!(
            [name_of([255, 0, 0]), name_of([0, 128, 0]), name_of([1, 2, 3])],
            [Some("red".into()), Some("Color10".into()), None]
        );
        assert_eq!(written([31, 119, 180]), "#1f77b4");
    }

    #[test]
    fn a_theme_gives_lighter_and_darker_ones_too() {
        let place = |name: &str, colour: &str| format!("<{name}><srgbClr val='{colour}'/></{name}>");
        let theme = format!(
            "<theme><themeElements><clrScheme><dk1><sysClr val='windowText' lastClr='000000'/></dk1><lt1><sysClr val='window' lastClr='FFFFFF'/></lt1>{}{}{}</clrScheme></themeElements></theme>",
            place("dk2", "44546A"),
            place("lt2", "E7E6E6"),
            place("accent1", "4472C4")
        );
        let theme = Theme::read(&Element::read(&theme).unwrap());
        let colour = |told: &str| theme.colour(&Element::read(&format!("<a {told}/>")).unwrap());
        assert_eq!([colour("theme='0'"), colour("theme='1'")], [Some([255; 3]), Some([0; 3])]);
        // As Excel itself shows these two, which rounds a little differently.
        for (tint, shown) in [("0.7999816888943144", [218, 227, 243]), ("-0.249977111117893", [48, 84, 150])] {
            let ours = colour(&format!("theme='4' tint='{tint}'")).unwrap();
            assert!(ours.iter().zip(shown).all(|(&one, other): (&u8, u8)| one.abs_diff(other) < 2), "{ours:?}");
        }
        assert_eq!(
            [colour("indexed='10'"), colour("indexed='64'"), colour("auto='1'"), colour("theme='99'")],
            [Some([255, 0, 0]), None, None, None]
        );
    }
}
