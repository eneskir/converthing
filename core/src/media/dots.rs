//! The dots of a picture as FFmpeg hands them over, and many hands to work on them.

/// Row by row, one byte for grey, three for colours, and one more for how much of it can be seen.
#[derive(Clone, Copy, Debug)]
pub struct Dots<'a> {
    pub width: usize,
    pub height: usize,
    pub depth: usize,
    pub bytes: &'a [u8],
}

impl<'a> Dots<'a> {
    /// Of a picture that FFmpeg wrote as a PAM.
    pub fn read(pam: &'a [u8]) -> Option<Self> {
        Self::fine(pam).filter(|(_, bytes)| *bytes == 1).map(|(dots, _)| dots)
    }

    /// The same with one or two bytes for each number, the higher one first, and how many they are.
    pub fn fine(pam: &'a [u8]) -> Option<(Self, usize)> {
        let Head { begin, end, width, height, depth, bytes } = Head::read(pam)?;
        Some((Self { width, height, depth, bytes: pam.get(begin..end)? }, bytes))
    }

    /// All values of a dot; beyond the edge it is the last one again.
    pub fn values(&self, x: usize, y: usize) -> &'a [u8] {
        let at = (y.min(self.height - 1) * self.width + x.min(self.width - 1)) * self.depth;
        &self.bytes[at..at + self.depth]
    }

    /// Red, green and blue of a dot.
    pub fn colours(&self, x: usize, y: usize) -> [f32; 3] {
        let values = self.values(x, y);
        let colours = if self.depth < 3 { [values[0]; 3] } else { [values[0], values[1], values[2]] };
        colours.map(f32::from)
    }
}

/// Where the dots of a PAM are, and what they are.
struct Head {
    begin: usize,
    end: usize,
    width: usize,
    height: usize,
    depth: usize,
    /// Of each number.
    bytes: usize,
}

impl Head {
    fn read(pam: &[u8]) -> Option<Self> {
        const END: &str = "ENDHDR\n";
        const LONGEST: usize = 200;
        let head = pam.get(..LONGEST.min(pam.len()))?;
        let begin = head.windows(END.len()).position(|word| word == END.as_bytes())? + END.len();
        let words = str::from_utf8(&head[..begin]).ok()?;
        let number = |name: &str| words.lines().find_map(|line| line.strip_prefix(name)?.trim().parse::<usize>().ok());
        let (width, height, depth) = (number("WIDTH ")?, number("HEIGHT ")?, number("DEPTH ")?);
        let bytes = match number("MAXVAL ")? {
            255 => 1,
            65535 => 2,
            _ => return None,
        };
        let end = width.checked_mul(height)?.checked_mul(depth * bytes)?.checked_add(begin)?;
        let is_known = (1..=4).contains(&depth) && end > begin;
        is_known.then_some(Self { begin, end, width, height, depth, bytes })
    }
}

/// Takes PAMs as they come out of a pipe, and hands over each as soon as it is whole.
#[derive(Default)]
pub struct Pams {
    held: Vec<u8>,
    taken: usize,
}

impl Pams {
    /// Nothing if there is no room for it in memory.
    pub fn put(&mut self, part: &[u8]) -> Option<()> {
        self.held.try_reserve(part.len()).ok()?;
        self.held.extend_from_slice(part);
        Some(())
    }

    pub fn next_whole(&mut self) -> Option<&[u8]> {
        self.held.drain(..self.taken);
        self.taken = 0;
        let end = Head::read(&self.held)?.end;
        if end > self.held.len() {
            return None;
        }
        self.taken = end;
        Some(&self.held[..end])
    }
}

/// How light a dot is, and how far it is from grey towards blue and red. All go from -128 to 127.
pub fn light_and_colours([red, green, blue]: [f32; 3]) -> [f32; 3] {
    [
        0.299 * red + 0.587 * green + 0.114 * blue - 128.0,
        -0.168_735_9 * red - 0.331_264_1 * green + 0.5 * blue,
        0.5 * red - 0.418_687_6 * green - 0.081_312_4 * blue,
    ]
}

/// The way back, kept to what a dot can be.
pub fn red_green_blue([light, to_blue, to_red]: [f32; 3]) -> [f32; 3] {
    let light = light + 128.0;
    [light + 1.402 * to_red, light - 0.344_136_3 * to_blue - 0.714_136_3 * to_red, light + 1.772 * to_blue]
        .map(|colour| colour.clamp(0.0, 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_pictures_are_read() {
        let pam = |bytes: &[u8]| {
            let head = "P7\nWIDTH 3\nHEIGHT 2\nDEPTH 1\nMAXVAL 255\nTUPLTYPE GRAYSCALE\nENDHDR\n";
            [head.as_bytes(), bytes].concat()
        };
        let whole = pam(&[10, 20, 30, 40, 50, 60]);
        let dots = Dots::read(&whole).unwrap();
        assert_eq!((dots.width, dots.height, dots.depth, dots.bytes), (3, 2, 1, &[10, 20, 30, 40, 50, 60][..]));
        assert_eq!(dots.colours(9, 1), [60.0; 3]);
        assert!(Dots::read(&pam(&[10, 20])).is_none());
        assert!(Dots::read(b"P7").is_none() && Dots::read(&[]).is_none());

        let mut pams = Pams::default();
        let mut seen = Vec::new();
        for part in [&whole[..], &pam(&[9; 6])].concat().chunks(7) {
            pams.put(part).unwrap();
            while let Some(pam) = pams.next_whole() {
                seen.push(Dots::read(pam).unwrap().bytes.to_vec());
            }
        }
        assert_eq!(seen, [vec![10, 20, 30, 40, 50, 60], vec![9; 6]]);
    }

    #[test]
    fn colours_come_back() {
        for colours in [[0.0, 0.0, 0.0], [255.0, 0.0, 10.0], [12.0, 200.0, 77.0]] {
            let back = red_green_blue(light_and_colours(colours));
            assert!(colours.iter().zip(back).all(|(one, other)| (one - other).abs() < 0.01), "{back:?}");
        }
    }
}
