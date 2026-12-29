//! Numbers of a file whose low byte comes first. Nothing is read past its end.

#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    fn some<const COUNT: usize>(self, at: usize) -> Option<[u8; COUNT]> {
        self.0.get(at..at.checked_add(COUNT)?)?.try_into().ok()
    }

    pub fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    pub fn u16(self, at: usize) -> Option<u16> {
        self.some(at).map(u16::from_le_bytes)
    }

    pub fn i16(self, at: usize) -> Option<i16> {
        self.some(at).map(i16::from_le_bytes)
    }

    pub fn u32(self, at: usize) -> Option<u32> {
        self.some(at).map(u32::from_le_bytes)
    }

    pub fn i32(self, at: usize) -> Option<i32> {
        self.some(at).map(i32::from_le_bytes)
    }

    /// A length or a place in the file.
    pub fn size(self, at: usize) -> Option<usize> {
        self.u32(at).map(|size| size as usize)
    }

    pub fn f32(self, at: usize) -> Option<f64> {
        self.some(at).map(f32::from_le_bytes).filter(|number| number.is_finite()).map(f64::from)
    }

    pub fn part(self, at: usize, length: usize) -> Option<&'a [u8]> {
        self.0.get(at..at.checked_add(length)?)
    }

    pub fn from(self, at: usize) -> Self {
        Self(self.0.get(at..).unwrap_or_default())
    }

    pub fn color(self, at: usize) -> Option<[u8; 3]> {
        self.some(at)
    }
}
