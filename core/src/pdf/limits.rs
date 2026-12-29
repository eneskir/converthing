//! What one file may ask for in all, so that a small or damaged one cannot run on for hours or fill the memory.

use std::cell::Cell;

/// Pixels of all pictures that are drawn here together.
const PIXELS: f64 = (1 << 27) as f64;
/// Pixels of one such picture.
const MOST_PIXELS: f64 = (1 << 23) as f64;
/// Operators in the content of all pages, repeated objects each time.
const OPERATORS: usize = 50_000_000;
/// How often objects that the content repeats are painted.
const FORMS: usize = 200_000;

pub struct Limits {
    pixels: Cell<f64>,
    operators: Cell<usize>,
    forms: Cell<usize>,
    is_coarse: Cell<bool>,
}

/// What is left of something countable.
pub enum Left {
    Some,
    /// This one is the first too many.
    JustOut,
    None,
}

impl Limits {
    pub fn new() -> Self {
        Self { pixels: Cell::new(PIXELS), operators: Cell::new(OPERATORS), forms: Cell::new(FORMS), is_coarse: Cell::new(false) }
    }

    /// Pixels per point for a picture of this size on the page: `finest`, or less when it is large or many came before.
    pub fn resolution(&self, width: f64, height: f64, finest: f64) -> f64 {
        /// So that later pictures get some as well.
        const SHARE: f64 = 8.0;
        let left = self.pixels.get();
        let most = |pixels: f64| (pixels / (width * height)).sqrt();
        let usual = finest.min(most(MOST_PIXELS));
        let resolution = usual.min(most(left / SHARE));
        if resolution < usual {
            self.is_coarse.set(true);
        }
        self.pixels.set(left - width * height * resolution * resolution);
        resolution
    }

    /// Whether so many more pixels may be drawn.
    pub fn take_pixels(&self, count: f64) -> bool {
        let is_free = count <= self.pixels.get() / 2.0;
        if is_free {
            self.pixels.set(self.pixels.get() - count);
        }
        is_free
    }

    /// Whether a picture got fewer pixels because of the others.
    pub fn is_coarse(&self) -> bool {
        self.is_coarse.get()
    }

    pub fn take_operator(&self) -> Left {
        take(&self.operators)
    }

    pub fn take_form(&self) -> Left {
        take(&self.forms)
    }
}

fn take(left: &Cell<usize>) -> Left {
    match left.get() {
        0 => Left::None,
        1 => {
            left.set(0);
            Left::JustOut
        }
        count => {
            left.set(count - 1);
            Left::Some
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_get_coarser_and_never_run_out() {
        let limits = Limits::new();
        assert_eq!(limits.resolution(100.0, 100.0, 4.0), 4.0);
        assert!(!limits.is_coarse());
        let mut pixels = 0.0;
        for _ in 0..500 {
            let resolution = limits.resolution(1000.0, 1000.0, 4.0);
            assert!(resolution > 0.0);
            pixels += 1e6 * resolution * resolution;
        }
        assert!(limits.is_coarse() && pixels <= PIXELS);
    }
}
