//! Numbers and texts one after another, the higher byte first.

/// Reads never past the end.
#[derive(Clone)]
pub struct Cursor<'a> {
    pub data: &'a [u8],
    pub at: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub fn left(&self) -> usize {
        self.data.len().saturating_sub(self.at)
    }

    pub fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(length)?;
        let taken = self.data.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    /// As much of it as there is.
    pub fn take_most(&mut self, length: usize) -> &'a [u8] {
        self.take(length.min(self.left())).unwrap_or_default()
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn byte(&mut self) -> Option<u8> {
        self.array().map(|[byte]| byte)
    }

    pub fn short(&mut self) -> Option<i16> {
        self.array().map(i16::from_be_bytes)
    }

    pub fn whole(&mut self) -> Option<i32> {
        self.array().map(i32::from_be_bytes)
    }

    pub fn count(&mut self) -> Option<usize> {
        self.array().map(u32::from_be_bytes).map(|count| count as usize)
    }

    /// A length, of eight bytes where the file can be large.
    pub fn length(&mut self, is_large: bool) -> Option<usize> {
        if is_large { usize::try_from(u64::from_be_bytes(self.array()?)).ok() } else { self.count() }
    }

    pub fn fraction(&mut self) -> Option<f64> {
        self.array().map(f64::from_be_bytes).map(|number| if number.is_finite() { number } else { 0.0 })
    }

    /// Letters of two bytes, with their number in front; often a zero ends them.
    pub fn text(&mut self) -> Option<String> {
        let count = self.count()?;
        let letters = self.take(count.checked_mul(2)?)?.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        let text: String = char::decode_utf16(letters).map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
        Some(text.trim_end_matches('\0').to_owned())
    }

    /// A short name with its length in a byte, filled up so that all of it is a multiple of `step`.
    pub fn short_name(&mut self, step: usize) -> Option<&'a [u8]> {
        let length = usize::from(self.byte()?);
        let name = self.take(length)?;
        self.take_most((length + 1).next_multiple_of(step) - length - 1);
        Some(name)
    }
}
