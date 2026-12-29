//! Whether the small picture in the notes of a photo shows the photo as it is, or as it was before somebody changed it.

use std::path::Path;

use crate::kind::Kind;
use crate::media;
use crate::reader::Grey;

/// What is told of one that shows something else.
pub(super) const OLDER: &str = "it differs from the picture and may show an older version";

/// So many parts each way are compared.
const PARTS: usize = 24;

/// False also where one of them cannot be read.
pub(super) fn is_older(path: &Path, kind: Kind, small: &[u8]) -> bool {
    const LONGEST: usize = 240;
    let small = Some(small).filter(|data| data.starts_with(&[0xFF, 0xD8])).and_then(|data| media::grey_in(data, LONGEST).ok());
    let (Some(small), Ok(whole)) = (small, media::grey(path, kind, 0, LONGEST)) else { return false };
    !is_same(&whole, &small)
}

/// Cameras lay bars around the small one, and may have turned only one of them.
fn is_same(whole: &Grey, small: &Grey) -> bool {
    let bare = without_bars(small);
    let mut turned = whole.clone();
    (0..4).any(|_| {
        let is = [Some(small), bare.as_ref()].into_iter().flatten().any(|small| looks_like(&turned, small));
        turned = quarter(&turned);
        is
    })
}

fn looks_like(one: &Grey, other: &Grey) -> bool {
    const SHAPE: f32 = 0.04;
    const MOST: f32 = 34.0;
    const USUAL: f32 = 9.0;
    let shape = |grey: &Grey| grey.width as f32 / grey.height as f32;
    if (shape(one) / shape(other) - 1.0).abs() > SHAPE {
        return false;
    }
    let (one, other) = (parts(one), parts(other));
    // Another profile of colours makes all of it lighter or darker.
    let mean = |parts: &[f32]| parts.iter().sum::<f32>() / parts.len() as f32;
    let lighter = mean(&one) - mean(&other);
    let apart: Vec<f32> = one.iter().zip(&other).map(|(one, other)| (one - other - lighter).abs()).collect();
    lighter.abs() < MOST && mean(&apart) < USUAL && apart.iter().all(|&apart| apart < MOST)
}

/// The mean of each part, line by line.
fn parts(grey: &Grey) -> Vec<f32> {
    let span = |at: usize, side: usize| {
        let from = at * side / PARTS;
        from..((at + 1) * side / PARTS).max(from + 1).min(side)
    };
    let part = |place: usize| {
        let (across, down) = (span(place % PARTS, grey.width), span(place / PARTS, grey.height));
        let count = across.len() * down.len();
        let sum: u32 = down.flat_map(|line| &grey.dots[line * grey.width..][across.clone()]).map(|&dot| u32::from(dot)).sum();
        sum as f32 / count.max(1) as f32
    };
    (0..PARTS * PARTS).map(part).collect()
}

/// Without the black at two sides across from each other.
fn without_bars(grey: &Grey) -> Option<Grey> {
    const DARK: u8 = 24;
    let Grey { width, height, dots } = grey;
    let is_dark_line = |line: usize| dots[line * width..][..*width].iter().all(|&dot| dot < DARK);
    let is_dark_row = |row: usize| (0..*height).all(|line| dots[line * width + row] < DARK);
    let bars = |side: usize, is_dark: &dyn Fn(usize) -> bool| {
        let first = (0..side).find(|&at| !is_dark(at))?;
        let last = (0..side).rfind(|&at| !is_dark(at))?;
        Some(first..last + 1)
    };
    let (down, across) = (bars(*height, &is_dark_line)?, bars(*width, &is_dark_row)?);
    let is_barred = down.len() < *height || across.len() < *width;
    let dots = down.clone().flat_map(|line| dots[line * width..][across.clone()].to_vec()).collect();
    is_barred.then_some(Grey { width: across.len(), height: down.len(), dots })
}

/// Turned by a quarter.
fn quarter(grey: &Grey) -> Grey {
    let Grey { width, height, dots } = grey;
    let turned = (0..*width).flat_map(|row| (0..*height).rev().map(move |line| dots[line * width + row])).collect();
    Grey { width: *height, height: *width, dots: turned }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A light hill in one corner of a slope.
    fn photo(width: usize, height: usize) -> Grey {
        let dot = |at: usize| {
            let (x, y) = ((at % width) as f32 / width as f32, (at / width) as f32 / height as f32);
            (60.0 + x * 80.0 + if (x - 0.7).hypot(y - 0.3) < 0.2 { 100.0 } else { 0.0 }) as u8
        };
        Grey { width, height, dots: (0..width * height).map(dot).collect() }
    }

    fn cut(grey: &Grey, across: std::ops::Range<usize>, down: std::ops::Range<usize>) -> Grey {
        let dots = down.clone().flat_map(|line| grey.dots[line * grey.width..][across.clone()].to_vec()).collect();
        Grey { width: across.len(), height: down.len(), dots }
    }

    #[test]
    fn the_same_photo_is_known_smaller_turned_and_between_bars() {
        let (whole, small) = (photo(240, 160), photo(150, 100));
        assert!(is_same(&whole, &small));
        assert!(is_same(&whole, &quarter(&small)) && is_same(&quarter(&whole), &small));
        let mut barred = Grey { width: 150, height: 112, dots: vec![2; 150 * 112] };
        barred.dots[6 * 150..106 * 150].copy_from_slice(&small.dots);
        assert!(is_same(&whole, &barred));
        let lighter = Grey { dots: small.dots.iter().map(|dot| dot + 12).collect(), ..small };
        assert!(is_same(&whole, &lighter));
    }

    #[test]
    fn what_was_cut_off_or_painted_over_is_seen() {
        let whole = photo(240, 160);
        assert!(!is_same(&cut(&whole, 0..120, 0..160), &whole));
        // The same shape, but nearer.
        assert!(!is_same(&cut(&whole, 60..180, 20..100), &whole));
        let mut hidden = whole.clone();
        for line in 30..70 {
            hidden.dots[line * 240 + 150..][..40].fill(90);
        }
        assert!(!is_same(&hidden, &whole));
    }

    #[test]
    fn a_black_picture_has_no_bars() {
        let black = Grey { width: 30, height: 20, dots: vec![0; 600] };
        assert!(without_bars(&black).is_none() && is_same(&black, &black));
    }
}
