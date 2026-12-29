//! The light that Photoshop throws on a layer that is raised or sunk. Every number here was measured on pictures that
//! Photoshop finished.

use crate::hands::fill;

use super::blur::depths;
use super::change::along;
use super::descriptor::Object;
use super::effects::{contour, spread};

/// Where the slope lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Inside,
    Outside,
    /// Half of it on each side.
    Both,
    /// The same, but the outer half sinks where the inner one rises.
    Pillow,
}

pub struct Bevel {
    pub side: Side,
    size: f32,
    /// How far the slope reaches to one side of the edge.
    half: f32,
    /// How steep it is; less than nothing if it goes down.
    depth: f32,
    slope: Slope,
    soften: f32,
    /// How the slope is bent, and which part of it that takes up.
    bend: Option<(Option<Vec<f32>>, f32)>,
    gloss: Option<Vec<f32>>,
    /// To the right, upwards and towards the one who looks.
    light: [f32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slope {
    Smooth,
    Hard,
    /// Hard, by whole dots.
    Rough,
}

/// A curve that goes on straight past its ends.
fn beyond(curve: &[f32], number: f32) -> f32 {
    let last = curve.len() - 1;
    let steps = last as f32;
    let past =
        if number < 0.0 { number * (curve[1] - curve[0]) } else { (number - 1.0).max(0.0) * (curve[last] - curve[last - 1]) };
    along(curve, number) + past * steps
}

impl Bevel {
    /// `side` counts if its own does not say: along a line it follows the line. `light` is the one that all layers share.
    pub fn read(object: &Object, along_line: Option<Side>, light: (f64, f64)) -> Option<Self> {
        let length = |name| object.number(name).unwrap_or(0.0).max(0.0) as f32;
        let side = match object.word("bvlS") {
            Some("OtrB") => Side::Outside,
            Some("Embs") => Side::Both,
            Some("PlEb") => Side::Pillow,
            Some("strokeEmboss") => along_line?,
            _ => Side::Inside,
        };
        let size = length("blur");
        let half = if matches!(side, Side::Both | Side::Pillow) { (size / 2.0).ceil() } else { size };
        let (angle, height) = if object.is("uglg") == Some(true) {
            light
        } else {
            (object.number("lagl").unwrap_or(120.0), object.number("Lald").unwrap_or(30.0))
        };
        let ((up, right), (near, flat)) = (angle.to_radians().sin_cos(), height.to_radians().sin_cos());
        let is_bent = object.is("useShape") == Some(true);
        let depth = (object.number("srgR").unwrap_or(100.0) / 100.0) as f32;
        Some(Self {
            side,
            size,
            half,
            depth: if object.word("bvlD") == Some("Out") { -depth } else { depth },
            slope: match object.word("bvlT") {
                Some("PrBL") => Slope::Hard,
                Some("Slmt") => Slope::Rough,
                _ => Slope::Smooth,
            },
            soften: length("Sftn"),
            bend: is_bent.then(|| (object.object("MpgS").and_then(contour), object.part("Inpr").unwrap_or(0.5).max(0.01) as f32)),
            gloss: object.object("TrnS").and_then(contour),
            light: [right * flat, up * flat, near].map(|part| part as f32),
        })
    }

    /// How far it is seen, and what has to be known around it.
    pub fn reach(&self) -> f32 {
        self.size + self.soften + 1.0
    }

    /// For each dot how much light falls on it, more than on what lies flat; less than nothing is shadow.
    pub fn shine(&self, cover: &[f32], width: usize) -> Vec<f32> {
        let mut heights = match self.slope {
            Slope::Smooth => spread(cover.to_vec(), width, self.half, 0.0),
            _ => {
                let mut depths = depths(cover, width, self.slope == Slope::Rough);
                let most = self.half + 1.0;
                depths.iter_mut().for_each(|depth| *depth = 0.5 + (*depth / most).clamp(-1.0, 1.0) / 2.0);
                depths
            }
        };
        let steep = self.half * self.depth;
        for height in &mut heights {
            *height = steep
                * match &self.bend {
                    Some((Some(curve), range)) => beyond(curve, (*height - 1.0 + range) / range),
                    Some((None, range)) => *height / range,
                    None => *height,
                };
        }
        let mut shine = vec![0.0; cover.len()];
        let rows = (cover.len() / width.max(1)) as isize;
        fill(&mut shine, width, |y, row| {
            let line = |down: isize| &heights[(y as isize + down).clamp(0, rows - 1) as usize * width..][..width];
            let [above, own, below] = [-1, 0, 1].map(line);
            for (x, shine) in row.iter_mut().enumerate() {
                let (left, right) = (x.saturating_sub(1), (x + 1).min(width - 1));
                let across = |row: &[f32]| row[right] - row[left];
                let mut rise = [
                    (across(above) + 2.0 * across(own) + across(below)) / 8.0,
                    (below[left] - above[left] + 2.0 * (below[x] - above[x]) + below[right] - above[right]) / 8.0,
                ];
                if self.side == Side::Pillow && cover[y * width + x] < 0.5 {
                    rise = rise.map(|rise| -rise);
                }
                *shine = self.falls_on(rise);
            }
        });
        if self.soften > 0.0 { spread(shine, width, self.soften, 0.0) } else { shine }
    }

    /// The light on a place that rises so much to the right and downwards.
    fn falls_on(&self, [right, down]: [f32; 2]) -> f32 {
        let [x, y, flat] = self.light;
        let light = ((down * y - right * x + flat) / (1.0 + right * right + down * down).sqrt()).clamp(0.0, 1.0);
        let part = if light < flat { 0.5 * light / flat } else { 0.5 + 0.5 * (light - flat) / (1.0 - flat).max(1e-6) };
        2.0 * self.gloss.as_ref().map_or(part, |gloss| along(gloss, part)) - 1.0
    }
}
