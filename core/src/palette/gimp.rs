//! GPL, the palettes of GIMP, Inkscape and Krita.

use crate::error::{Result, damaged};

use super::{Colour, Lost, Palette, Swatch};

/// The kind has no groups, but notes, and nothing reads those.
const GROUP: &str = "# Group:";

pub fn read(text: &str) -> Result<Palette> {
    let mut lines = text.lines();
    if !lines.next().is_some_and(|line| line.trim_start_matches('\u{FEFF}').starts_with("GIMP Palette")) {
        return damaged("the palette does not begin as one");
    }
    let mut palette = Palette::default();
    let mut group = None;
    for line in lines {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Name:") {
            palette.name = name.trim().to_owned();
        } else if let Some(name) = line.strip_prefix(GROUP) {
            group = (!name.trim().is_empty()).then_some(palette.groups.len());
            palette.groups.extend(group.map(|_| name.trim().to_owned()));
        } else if !line.starts_with('#')
            && let Some((colour, name)) = colour(line)
        {
            // As GIMP calls all that nobody gave a name.
            let name = if name == "Untitled" { "" } else { name };
            palette.swatches.push(Swatch { group, ..Swatch::plain(name, colour) });
        }
    }
    Ok(palette)
}

/// Three numbers and a name.
fn colour(line: &str) -> Option<(Colour, &str)> {
    let mut rest = line;
    let mut number = || {
        let end = rest.find(|sign: char| !sign.is_ascii_digit()).unwrap_or(rest.len());
        let (number, after) = rest.split_at(end);
        rest = after.trim_start();
        number.parse::<u32>().ok().map(|number| number.min(255) as u8)
    };
    let bytes = [number()?, number()?, number()?];
    Some((Colour::of_bytes(bytes), rest))
}

pub fn write(palette: &Palette, lost: &mut Lost) -> String {
    lost.only_rgb(palette);
    let on_one_line = |name: &str| name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = format!("GIMP Palette\nName: {}\nColumns: 0\n#\n", on_one_line(&palette.name));
    let mut is_grouped = false;
    for (group, run) in palette.runs() {
        if group.is_some() || is_grouped {
            out += format!("{GROUP} {}", on_one_line(group.unwrap_or_default())).trim_end();
            out.push('\n');
        }
        is_grouped = group.is_some();
        for swatch in run {
            let [red, green, blue] = swatch.colour.bytes();
            let name = if swatch.name.is_empty() { "Untitled" } else { &on_one_line(&swatch.name) };
            out += &format!("{red:3} {green:3} {blue:3}\t{name}\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;
    use super::super::{ONLY_RGB, SPOT};
    use super::*;

    #[test]
    fn palettes_are_read_as_gimp_reads_them() {
        let text = "GIMP Palette\r\nName: Bears\r\nColumns: 8\r\n# made by hand\r\n  8   8   8\tgrey3\r\n68 44 44\r\n 80   8  12\tKoyu Kırmızı\r\nnothing\r\n";
        let palette = read(text).unwrap();
        assert_eq!(palette.name, "Bears");
        let told: Vec<_> = palette.swatches.iter().map(|swatch| (swatch.colour.bytes(), swatch.name.as_str())).collect();
        assert_eq!(told, [([8, 8, 8], "grey3"), ([68, 44, 44], ""), ([80, 8, 12], "Koyu Kırmızı")]);
        assert!(read("Palette\n1 2 3\n").is_err());
    }

    #[test]
    fn groups_come_back() {
        let mut lost = Lost::default();
        let palette = sample();
        let text = write(&palette, &mut lost);
        assert_eq!(lost.0, [ONLY_RGB, SPOT]);
        assert!(text.starts_with("GIMP Palette\nName: Örnek\nColumns: 0\n#\n250 245 235\tZemin\n# Group: Sıcak\n"), "{text}");
        let back = read(&text).unwrap();
        assert_eq!(back.groups, palette.groups);
        assert!(
            back.swatches.iter().zip(&palette.swatches).all(|(one, other)| (&one.name, one.group) == (&other.name, other.group))
        );
        assert_eq!(write(&back, &mut lost), text);
    }
}
