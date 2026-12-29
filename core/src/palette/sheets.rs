//! Colours in style sheets: the variables of CSS, SCSS and Less, and without any the colours that are used.

use std::collections::{HashMap, HashSet};

use crate::css;
use crate::error::Result;
use crate::profile;

use super::adobe::of_hue;
use super::{CLEAR, Colour, Lost, Palette, Sort, Swatch};

/// A colour, and whether one sees through it.
type Found = (Colour, bool);

/// What stands in a sheet, in its order.
enum Piece<'a> {
    /// A note, and whether something stands before it on its line.
    Note(&'a str, bool),
    /// What a block is for.
    Open(&'a str),
    Close,
    /// A name and what it is said to be.
    Told(&'a str, &'a str),
}

fn pieces(text: &str) -> Vec<Piece<'_>> {
    let bytes = text.as_bytes();
    let mut pieces = Vec::new();
    let (mut at, mut start) = (0, 0);
    let told = |start: usize, end: usize| {
        let (name, value) = text[start..end].split_once(':')?;
        Some(Piece::Told(name.trim(), value.trim()))
    };
    while at < bytes.len() {
        let rest = &bytes[at..];
        // Addresses have two strokes behind a colon.
        let is_line = rest.starts_with(b"//") && !bytes[..at].ends_with(b":");
        if is_line || rest.starts_with(b"/*") {
            let inside = &text[at + 2..];
            let end = if is_line { "\n" } else { "*/" };
            let length = inside.find(end).unwrap_or(inside.len());
            let next = (at + 2 + length + if is_line { 0 } else { 2 }).min(bytes.len());
            // A note in the middle of something says nothing here.
            if text[start..at].trim().is_empty() {
                let is_behind = !text[..at].rsplit('\n').next().unwrap_or("").trim().is_empty();
                pieces.push(Piece::Note(&inside[..length], is_behind));
                start = next;
            }
            at = next;
            continue;
        }
        match bytes[at] {
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' => {
                pieces.push(Piece::Open(text[start..at].trim()));
                start = at + 1;
            }
            b';' | b'}' => {
                pieces.extend(told(start, at));
                if bytes[at] == b'}' {
                    pieces.push(Piece::Close);
                }
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    pieces.extend(told(start.min(text.len()), text.len()));
    pieces
}

/// A block that is there for everything and gives its variables no name.
fn is_for_all(block: &str) -> bool {
    block.split(',').all(|part| matches!(part.trim(), ":root" | "html" | ":host" | "*" | "body" | "" | ":export"))
        || block.starts_with("@theme")
        || block.starts_with("@layer")
}

fn is_variable(name: &str) -> bool {
    name.starts_with("--") || name.starts_with('$') || name.starts_with('@')
}

pub fn read(text: &str, lost: &mut Lost) -> Result<Palette> {
    const LONGEST: usize = 60;
    let pieces = pieces(text);
    let mut variables: HashMap<&str, &str> = HashMap::new();
    for piece in &pieces {
        if let Piece::Told(name, value) = piece
            && is_variable(name)
        {
            // Other values follow for the dark, for print and so on.
            variables.entry(name).or_insert(value);
        }
    }
    let mut palette = Palette::default();
    let mut blocks: Vec<&str> = Vec::new();
    // The note that the next colours stand under, and the group that it became.
    let (mut note, mut group): (Option<&str>, Option<usize>) = (None, None);
    let mut is_told = false;
    for piece in &pieces {
        let was_told = std::mem::take(&mut is_told);
        match *piece {
            Piece::Note(words, true) if was_told => {
                if let Some(swatch) = palette.swatches.last_mut() {
                    retell(words, swatch);
                }
            }
            Piece::Note(words, _) => {
                let line = words.trim_matches(|sign: char| sign.is_whitespace() || "=-*#~_/".contains(sign));
                if words.trim().is_empty() {
                    (note, group) = (None, None);
                } else if !line.is_empty() && !line.contains('\n') && line.chars().count() <= LONGEST {
                    if blocks.is_empty() && palette.name.is_empty() && palette.swatches.is_empty() {
                        line.clone_into(&mut palette.name);
                    } else {
                        (note, group) = (Some(line), None);
                    }
                }
            }
            Piece::Open(block) => {
                blocks.push(block);
                (note, group) = (None, None);
            }
            Piece::Close => {
                blocks.pop();
                (note, group) = (None, None);
            }
            Piece::Told(name, value) if is_variable(name) => {
                let Some((colour, is_clear)) = resolved(value, &variables) else { continue };
                lost.add_if(is_clear, CLEAR);
                let block = blocks.last().copied().filter(|block| !is_for_all(block));
                if group.is_none() && (note.is_some() || block.is_some()) {
                    let words = block.into_iter().chain(note).collect::<Vec<_>>().join(" / ");
                    group = palette.groups.iter().position(|group| *group == words).or(Some(palette.groups.len()));
                    if group == Some(palette.groups.len()) {
                        palette.groups.push(words);
                    }
                }
                let name = name.trim_start_matches(['-', '$', '@']);
                palette.swatches.push(Swatch { group, ..Swatch::plain(name, colour) });
                is_told = true;
            }
            Piece::Told(..) => {}
        }
    }
    if palette.swatches.is_empty() {
        used(&pieces, &mut palette, lost);
    }
    Ok(palette)
}

/// Every colour that the sheet uses, once.
fn used(pieces: &[Piece], palette: &mut Palette, lost: &mut Lost) {
    let mut seen = HashSet::new();
    for piece in pieces {
        let Piece::Told(_, value) = piece else { continue };
        for word in words(value) {
            let Some((colour, is_clear)) = colour(word) else { continue };
            lost.add_if(is_clear, CLEAR);
            if seen.insert(colour.bytes()) {
                palette.swatches.push(Swatch::plain("", colour));
            }
        }
    }
}

/// The words of a value; what stands in brackets belongs to the word before them, and the shades of a gradient count too.
fn words(value: &str) -> Vec<&str> {
    let mut depth = 0_usize;
    let parts = value.split(|sign: char| {
        match sign {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && (sign.is_whitespace() || sign == ',')
    });
    let mut words = Vec::new();
    for part in parts {
        match part.split_once('(').filter(|(name, _)| name.ends_with("gradient")) {
            Some((_, inside)) => words.extend(self::words(inside.strip_suffix(')').unwrap_or(inside))),
            None => words.push(part),
        }
    }
    words
}

const SPOT: &str = "spot";
const GLOBAL: &str = "global";

/// What stands behind a colour here says what the sheet itself cannot: its real name, its inks, and what it is for a printer.
fn retell(words: &str, swatch: &mut Swatch) {
    let mut parts: Vec<&str> = words.trim().split(", ").collect();
    let numbers = |words: &str| {
        let parts = words.split(' ').map(|part| part.strip_suffix('%')?.parse::<f64>().ok().map(|part| (part / 100.0) as f32));
        parts.collect::<Option<Vec<_>>>()
    };
    let colour = match parts.last().copied().unwrap_or_default().split_once(' ') {
        Some(("CMYK", inks)) => numbers(inks).and_then(|inks| inks.try_into().ok()).map(Colour::Cmyk),
        Some(("grey", light)) => numbers(light).and_then(|light| light.first().copied()).map(Colour::Grey),
        _ => None,
    };
    if let Some(colour) = colour {
        swatch.colour = colour;
        parts.pop();
    }
    if let Some(sort @ (SPOT | GLOBAL)) = parts.last().copied() {
        swatch.sort = if sort == SPOT { Sort::Spot } else { Sort::Global };
        parts.pop();
    }
    let name = parts.join(", ");
    // Other people's notes say something else than the name.
    if !name.is_empty() && swatch.name.starts_with(&slug(&name)) {
        swatch.name = name;
    }
}

/// A value, or that of the variable which it names.
fn resolved(value: &str, variables: &HashMap<&str, &str>) -> Option<Found> {
    const DEEPEST: usize = 16;
    let mut value = value;
    for _ in 0..DEEPEST {
        value = value.split('!').next()?.trim();
        if let Some(found) = colour(value).or_else(|| bare_hue(value)) {
            return Some(found);
        }
        let name = match value.strip_prefix("var(").and_then(|inside| inside.strip_suffix(')')) {
            Some(inside) => match inside.split_once(',') {
                Some((name, instead)) if !variables.contains_key(name.trim()) => {
                    value = instead;
                    continue;
                }
                Some((name, _)) => name.trim(),
                None => inside.trim(),
            },
            None => value,
        };
        value = variables.get(name)?;
    }
    None
}

/// `222 47% 11%`, as some kits write what goes into `hsl()` later.
fn bare_hue(value: &str) -> Option<Found> {
    let [hue, strong, light] = <[&str; 3]>::try_from(value.split_whitespace().collect::<Vec<_>>()).ok()?;
    let is_so = hue.parse::<f32>().is_ok() && strong.ends_with('%') && light.ends_with('%');
    if is_so { colour(&format!("hsl({value})")) } else { None }
}

/// What a browser takes for a colour.
pub fn colour(text: &str) -> Option<Found> {
    let text = text.trim();
    let Some((name, inside)) = text.strip_suffix(')').and_then(|text| text.split_once('(')) else {
        let is_clear = matches!(text.strip_prefix('#').map(str::len), Some(4 | 8)) && !text.to_ascii_lowercase().ends_with('f');
        return css::plain(text).map(|bytes| (Colour::of_bytes(bytes), is_clear));
    };
    let mut name = name.to_ascii_lowercase();
    let parts = inside.split(|sign: char| sign.is_whitespace() || sign == ',' || sign == '/');
    let mut parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    if name == "color" && !parts.is_empty() {
        name = parts.remove(0).to_ascii_lowercase();
    }
    let count = if name == "device-cmyk" { 4 } else { 3 };
    let is_clear = match parts.get(count) {
        Some(clear) => number(clear, 1.0)? < 1.0,
        None => false,
    };
    let part = |at: usize, whole: f32| number(parts.get(at)?, whole);
    let three = |wholes: [f32; 3]| Some([part(0, wholes[0])?, part(1, wholes[1])?, part(2, wholes[2])?]);
    let of_angle = |[light, strong, hue]: [f32; 3]| [light, strong * hue.to_radians().cos(), strong * hue.to_radians().sin()];
    let colour = match name.as_str() {
        "rgb" | "rgba" => Colour::Rgb(three([255.0; 3])?.map(|light| (light / 255.0).clamp(0.0, 1.0))),
        "hsl" | "hsla" => {
            let [hue, strong, light] = three([360.0, 100.0, 100.0])?;
            let (strong, light) = ((strong / 100.0).clamp(0.0, 1.0), (light / 100.0).clamp(0.0, 1.0));
            let bright = light + strong * light.min(1.0 - light);
            let strong = if bright > 0.0 { 2.0 * (1.0 - light / bright) } else { 0.0 };
            Colour::Rgb(of_hue(hue, strong, bright))
        }
        "hwb" => {
            let [hue, white, black] = three([360.0, 100.0, 100.0])?;
            let all = ((white + black) / 100.0).max(1.0);
            let (white, black) = (white / 100.0 / all, black / 100.0 / all);
            Colour::Rgb(of_hue(hue, 1.0, 1.0).map(|light| light * (1.0 - white - black) + white))
        }
        "lab" => Colour::Lab(three([100.0, 125.0, 125.0])?),
        "lch" => Colour::Lab(of_angle(three([100.0, 150.0, 360.0])?)),
        "oklab" => within(of_ok(three([1.0, 0.4, 0.4])?)),
        "oklch" => within(of_ok(of_angle(three([1.0, 0.4, 360.0])?))),
        "srgb" => Colour::Rgb(three([1.0; 3])?.map(|light| light.clamp(0.0, 1.0))),
        "srgb-linear" => within(three([1.0; 3])?),
        "display-p3" => {
            let [red, green, blue] = three([1.0; 3])?.map(profile::light);
            within([
                1.224_94 * red - 0.224_94 * green,
                -0.042_057 * red + 1.042_057 * green,
                -0.019_638 * red - 0.078_636 * green + 1.098_274 * blue,
            ])
        }
        "device-cmyk" => Colour::Cmyk([part(0, 1.0)?, part(1, 1.0)?, part(2, 1.0)?, part(3, 1.0)?]),
        _ => return None,
    };
    Some((colour, is_clear))
}

/// A number, a part of `whole`, or an angle in degrees.
fn number(text: &str, whole: f32) -> Option<f32> {
    let text = text.to_ascii_lowercase();
    if text == "none" {
        return Some(0.0);
    }
    let units = [("%", whole / 100.0), ("deg", 1.0), ("grad", 0.9), ("rad", 180.0 / std::f32::consts::PI), ("turn", 360.0)];
    let (digits, unit) =
        units.into_iter().find_map(|(name, unit)| Some((text.strip_suffix(name)?, unit))).unwrap_or((&text, 1.0));
    digits.parse::<f32>().ok().filter(|number| number.is_finite()).map(|number| number * unit)
}

/// From the numbers in which equal steps look equal (Oklab) to the lights of a screen, which may be beyond it.
pub fn of_ok([light, red, yellow]: [f32; 3]) -> [f32; 3] {
    let long = (light + 0.396_337_78 * red + 0.215_803_76 * yellow).powi(3);
    let middle = (light - 0.105_561_346 * red - 0.063_854_17 * yellow).powi(3);
    let short = (light - 0.089_484_18 * red - 1.291_485_5 * yellow).powi(3);
    [
        4.076_741_7 * long - 3.307_711_6 * middle + 0.230_969_94 * short,
        -1.268_438 * long + 2.609_757_4 * middle - 0.341_319_4 * short,
        -0.004_196_086_3 * long - 0.703_418_6 * middle + 1.707_614_7 * short,
    ]
}

/// The way back, from red, green and blue.
pub fn to_ok(colour: [f32; 3]) -> [f32; 3] {
    let [red, green, blue] = colour.map(profile::light);
    let long = (0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue).cbrt();
    let middle = (0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue).cbrt();
    let short = (0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue).cbrt();
    [
        0.210_454_26 * long + 0.793_617_8 * middle - 0.004_072_047 * short,
        1.977_998_5 * long - 2.428_592_2 * middle + 0.450_593_7 * short,
        0.025_904_037 * long + 0.782_771_77 * middle - 0.808_675_77 * short,
    ]
}

/// Lights as red, green and blue, or as Lab where no ordinary screen shows them.
fn within(lights: [f32; 3]) -> Colour {
    const SLACK: f32 = 1e-3;
    const ROWS: [([f32; 3], f32); 3] = [
        ([0.436_075, 0.385_065, 0.143_08], 0.9642),
        ([0.222_505, 0.716_879, 0.060_617], 1.0),
        ([0.013_932, 0.097_105, 0.714_173], 0.8249),
    ];
    if lights.iter().all(|light| (-SLACK..=1.0 + SLACK).contains(light)) {
        return Colour::Rgb(lights.map(profile::on_screen));
    }
    let [x, y, z] = ROWS.map(|(row, white)| {
        let light = row.iter().zip(lights).map(|(part, light)| part * light).sum::<f32>() / white;
        if light > 0.008_856_452 { light.cbrt() } else { light * 7.787_037 + 4.0 / 29.0 }
    });
    Colour::Lab([116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)])
}

/// Letters with marks as people type them where only plain ones go.
const PLAIN: [(&str, &str); 17] = [
    ("àáâãäåāăą", "a"),
    ("æ", "ae"),
    ("çćč", "c"),
    ("ďđ", "d"),
    ("èéêëēėęě", "e"),
    ("ğģ", "g"),
    ("ıìíîïīį", "i"),
    ("łļľ", "l"),
    ("ñńňņ", "n"),
    ("òóôõöøőō", "o"),
    ("ŕř", "r"),
    ("śşšș", "s"),
    ("ß", "ss"),
    ("ťţț", "t"),
    ("ùúûüūůűų", "u"),
    ("ýÿ", "y"),
    ("źżž", "z"),
];

/// A name as a variable has it: `Koyu Yeşil` as `koyu-yesil`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    // A Turkish İ leaves its dot behind.
    for sign in name.to_lowercase().chars().filter(|&sign| sign != '\u{307}') {
        match PLAIN.iter().find(|(marked, _)| marked.contains(sign)) {
            Some((_, plain)) => out += plain,
            None if sign.is_alphanumeric() || sign == '_' => out.push(sign),
            None if out.ends_with('-') || out.is_empty() => {}
            None => out.push('-'),
        }
    }
    out.truncate(out.trim_end_matches('-').len());
    out
}

/// A part of a whole in hundredths, with as many digits as it takes to be the same again.
fn hundredths(part: f32) -> String {
    let told = |digits: usize| format!("{:.digits$}", f64::from(part) * 100.0);
    let is_same = |text: &String| text.parse::<f64>().is_ok_and(|number| (number / 100.0) as f32 == part);
    (0..10).map(told).find(is_same).unwrap_or_else(|| told(10))
}

/// Whether two digits for each say it as well as it can be seen or measured.
fn is_in_bytes(lights: [f32; 3]) -> bool {
    const SLACK: f32 = 0.01;
    lights.iter().all(|light| (light * 255.0 - (light * 255.0).round()).abs() < SLACK)
}

pub fn write(palette: &Palette) -> String {
    let note = |words: &str| words.replace("*/", "* /").split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = format!("/* {} */\n:root {{\n", note(&palette.name));
    let mut taken = HashSet::new();
    let mut is_grouped = false;
    for (group, run) in palette.runs() {
        match group {
            Some(group) => out += &format!("  /* {} */\n", note(group)),
            None if is_grouped => out += "  /* */\n",
            None => {}
        }
        is_grouped = group.is_some();
        for swatch in run {
            let base = Some(slug(&swatch.name)).filter(|slug| !slug.is_empty()).unwrap_or_else(|| "color".into());
            let numbered = (2..).map(|number| format!("{base}-{number}"));
            let own = std::iter::once(base.clone()).chain(numbered).find(|name| taken.insert(name.clone())).unwrap_or(base);
            let mut behind = Vec::new();
            if !swatch.name.is_empty() && swatch.name != own {
                behind.push(note(&swatch.name));
            }
            match swatch.sort {
                Sort::Plain => {}
                Sort::Global => behind.push(GLOBAL.into()),
                Sort::Spot => behind.push(SPOT.into()),
            }
            let value = match swatch.colour {
                Colour::Rgb(lights) if !is_in_bytes(lights) => {
                    format!("rgb({})", lights.map(|light| hundredths(light) + "%").join(" "))
                }
                Colour::Lab(lab) => format!("lab({})", lab.map(|part| (part + 0.0).to_string()).join(" ")),
                Colour::Cmyk(inks) => {
                    behind.push(format!("CMYK {}", inks.map(|ink| hundredths(ink) + "%").join(" ")));
                    swatch.colour.hex()
                }
                Colour::Grey(light) => {
                    behind.push(format!("grey {}%", hundredths(light)));
                    swatch.colour.hex()
                }
                Colour::Rgb(_) => swatch.colour.hex(),
            };
            let behind = if behind.is_empty() { String::new() } else { format!(" /* {} */", behind.join(", ")) };
            out += &format!("  --{own}: {value};{behind}\n");
        }
    }
    out + "}\n"
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::*;

    fn told(text: &str) -> Vec<(String, String, Option<String>)> {
        let palette = read(text, &mut Lost::default()).unwrap();
        let group = |swatch: &Swatch| swatch.group.map(|group| palette.groups[group].clone());
        palette.swatches.iter().map(|swatch| (swatch.name.clone(), swatch.colour.hex(), group(swatch))).collect()
    }

    #[test]
    fn colours_are_read_as_browsers_read_them() {
        for (text, hex) in [
            ("#FF8000", "#ff8000"),
            ("rgb(255, 128, 0)", "#ff8000"),
            ("rgb(100% 50.2% 0% / 40%)", "#ff8000"),
            ("rgba(255,128,0,.5)", "#ff8000"),
            ("hsl(30.1deg 100% 50%)", "#ff8000"),
            ("hsl(210, 40%, 96.1%)", "#f1f5f9"),
            ("hwb(30.1 0% 0%)", "#ff8000"),
            ("hwb(0 60% 60%)", "#808080"),
            ("lab(54.29 80.8 69.89)", "#ff0000"),
            ("lch(54.29 106.84 40.86)", "#ff0000"),
            ("oklab(0.628 0.2249 0.1258)", "#ff0000"),
            ("oklch(62.8% 0.2577 29.23)", "#ff0000"),
            ("color(srgb 1 0.502 0)", "#ff8000"),
            ("color(display-p3 0.502 0.502 0.502)", "#808080"),
            ("rebeccapurple", "#663399"),
        ] {
            assert_eq!(colour(text).map(|(colour, _)| colour.hex()).as_deref(), Some(hex), "{text}");
        }
        for text in ["", "rgb(1 2)", "solid", "calc(1 + 2)", "url(a.png)", "rgb(a b c)", "color()"] {
            assert_eq!(colour(text), None, "{text}");
        }
        assert!(matches!(colour("color(display-p3 1 0 0)"), Some((Colour::Lab([light, ..]), false)) if light > 50.0));
        assert_eq!([colour("#ff800080"), colour("#ff8000ff")].map(|found| found.map(|found| found.1)), [Some(true), Some(false)]);
    }

    #[test]
    fn variables_are_found_with_their_groups() {
        let text = "/* Kit */\n@import url(\"a;b.css\");\n:root {\n  --size: 4px;\n  /* === Brand === */\n  --primary: #0a0;\n  --button: var(--primary);\n  --text: 222.2 47.4% 11.2%;\n  --with: var(--none, red);\n}\n.dark { --primary: #fff; color: blue }\n";
        let own = |name: &str, hex: &str, group: &str| (name.to_owned(), hex.to_owned(), Some(group.to_owned()));
        let expected = [
            own("primary", "#00aa00", "Brand"),
            own("button", "#00aa00", "Brand"),
            own("text", "#0f172a", "Brand"),
            own("with", "#ff0000", "Brand"),
            own("primary", "#ffffff", ".dark"),
        ];
        assert_eq!(told(text), expected);
        assert_eq!(told("$a: #123456; // note\n@b: $a;")[1].1, "#123456");
        assert_eq!(told("a{b:var(--c)}--c:var(--c)"), []);
    }

    #[test]
    fn without_variables_every_colour_counts_once() {
        let text = "a { color: red; border: 1px solid #00f } b { background: linear-gradient(90deg, rgb(255 0 0), #0f0 50%) }";
        let hexes: Vec<_> = told(text).into_iter().map(|(_, hex, _)| hex).collect();
        assert_eq!(hexes, ["#ff0000", "#0000ff", "#00ff00"]);
    }

    #[test]
    fn everything_comes_back_from_a_sheet() {
        let palette = sample();
        let text = write(&palette);
        assert!(text.contains("; /* Kırmızı çok, global, CMYK 0% 90% 85% 5% */\n"), "{text}");
        assert!(text.contains("  --marka-1: lab(52 60 -13); /* Marka 1, spot */\n"), "{text}");
        assert_eq!(read(&text, &mut Lost::default()).unwrap(), palette);
    }

    #[test]
    fn numbers_keep_as_many_digits_as_they_need() {
        assert_eq!([0.5, 0.0, 1.0, 0.123_456].map(hundredths), ["50", "0", "100", "12.3456"]);
        for part in [0.1_f32, 1.0 / 3.0, 0.749_999_9, 1e-7] {
            assert_eq!((hundredths(part).parse::<f64>().unwrap() / 100.0) as f32, part);
        }
        assert_eq!(slug("  İLK Yeşil / Açık (2) "), "ilk-yesil-acik-2");
    }
}
