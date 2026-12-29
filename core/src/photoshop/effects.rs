//! The effects that Photoshop draws around and on a layer.

use crate::document::Blend;

use super::bevel::{Bevel, Side};
use super::blur::{grown, soften};
use super::colour::{self, Shade};
use super::cursor::Cursor;
use super::descriptor::Object;
use super::sheet::{MOST, over};
use super::{Layer, Photo, Place};

/// Where one of them lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    DropShadow,
    OuterGlow,
    Pattern,
    Gradient,
    Color,
    Satin,
    InnerGlow,
    InnerShadow,
    Stroke,
    Bevel,
}

/// From the lowest to the highest, with the names of a single one and of several.
const KINDS: [(Kind, &str, &str); 10] = [
    (Kind::DropShadow, "DrSh", "dropShadowMulti"),
    (Kind::OuterGlow, "OrGl", ""),
    (Kind::Pattern, "patternFill", ""),
    (Kind::Gradient, "GrFl", "gradientFillMulti"),
    (Kind::Color, "SoFi", "solidFillMulti"),
    (Kind::Satin, "ChFX", ""),
    (Kind::InnerGlow, "IrGl", ""),
    (Kind::InnerShadow, "IrSh", "innerShadowMulti"),
    (Kind::Stroke, "FrFX", "frameFXMulti"),
    (Kind::Bevel, "ebbl", ""),
];

struct Effect<'a> {
    kind: Kind,
    object: Object<'a>,
}

impl Effect<'_> {
    fn length(&self, name: &str) -> f32 {
        self.object.number(name).unwrap_or(0.0).max(0.0) as f32
    }

    /// Whether a line lies half inside and half outside.
    fn is_on_edge(&self) -> bool {
        self.object.word("Styl") == Some("CtrF")
    }
}

pub struct Effects<'a> {
    list: Vec<Effect<'a>>,
    /// Those that are not drawn.
    pub missing: Vec<&'static str>,
}

/// One of them, ready to be laid on a sheet.
pub struct Drawn {
    pub blend: Blend,
    pub opacity: f32,
    pub shade: Shade,
    pub cover: Vec<f32>,
    /// How far it reaches around the layer, if it is a line of one colour.
    pub line: Option<f32>,
}

/// All of a layer, for the same place.
#[derive(Default)]
pub struct DrawnAll {
    /// Under the layer, the lowest first.
    pub below: Vec<Drawn>,
    /// So many of these are seen where the layer is itself half clear.
    pub seen_through: usize,
    pub within: Vec<Drawn>,
}

impl Drawn {
    /// Lays it on a dot.
    pub fn on(&self, at: usize, (x, y): (i32, i32), opacity: f32, dot: &mut [f32]) {
        let part = opacity * self.opacity * self.cover[at];
        if part <= 0.0 {
            return;
        }
        let numbers = dot.len() - 1;
        let (mut above, solid) = (self.shade)(x, y);
        over(dot, &mut above[..numbers], self.blend, part * solid);
    }
}

impl<'a> Effects<'a> {
    /// Nothing if none is switched on.
    pub fn of(layer: &Layer<'a>) -> Option<Self> {
        let body = [b"lmfx", b"lfxs", b"lfx2"].into_iter().find_map(|name| layer.tag(name))?;
        let mut from = Cursor::new(body);
        from.take(8)?;
        let all = Object::read(&mut from)?;
        if all.is("masterFXSwitch") == Some(false) {
            return None;
        }
        let is_on = |object: &&Object| object.is("enab") == Some(true);
        let mut list = Vec::new();
        for (kind, one, several) in KINDS {
            let several: Vec<_> = all.objects(several).collect();
            // The highest of several stands first.
            let these: Vec<_> = if several.is_empty() { all.object(one).into_iter().collect() } else { several };
            list.extend(these.into_iter().rev().filter(is_on).map(|object| Effect { kind, object: object.clone() }));
        }
        (!list.is_empty()).then_some(Self { list, missing: Vec::new() })
    }

    /// Whether some of them change the look of the layer itself.
    pub fn are_within(&self) -> bool {
        let is_within = |effect: &Effect| match effect.kind {
            Kind::DropShadow | Kind::OuterGlow => false,
            Kind::Stroke => matches!(effect.object.word("Styl"), Some("InsF" | "CtrF")),
            Kind::Bevel => self.bevel(effect, (0.0, 0.0)).is_some_and(|bevel| bevel.side != Side::Outside),
            _ => true,
        };
        self.list.iter().any(is_within)
    }

    /// How far they reach beyond the layer.
    pub fn reach(&self) -> i32 {
        let far = |effect: &Effect| match effect.kind {
            Kind::DropShadow | Kind::InnerShadow => effect.length("Dstn") + effect.length("blur"),
            Kind::OuterGlow | Kind::InnerGlow => effect.length("blur"),
            Kind::Stroke => effect.length("Sz"),
            Kind::Satin => effect.length("Dstn") + effect.length("blur"),
            Kind::Bevel => self.bevel(effect, (0.0, 0.0)).map_or(0.0, |bevel| bevel.reach()),
            _ => 0.0,
        };
        self.list.iter().map(far).fold(0.0, f32::max).min(10_000.0).ceil() as i32 + 2
    }

    /// Draws them for a layer that covers these dots of `place`. `own` is where the layer itself has dots.
    pub fn draw(&mut self, cover: &[f32], place: Place, own: Place, photo: &Photo) -> DrawnAll {
        let mut all = DrawnAll::default();
        let mut missing = Vec::new();
        for effect in self.list.iter().filter(|effect| effect.kind != Kind::Bevel) {
            let object = &effect.object;
            let word = object.word("Md").unwrap_or("Nrml");
            let blend = blend_named(word);
            let opacity = object.part("Opct").unwrap_or(1.0) as f32;
            let Some(shade) = colour::shade(object, own, photo) else {
                missing.push("the colours of one of its effects are left out");
                continue;
            };
            let (shape, is_below) = Self::shape(effect, cover, place, photo);
            if effect.kind == Kind::DropShadow && object.is("layerConceals") == Some(false) {
                all.seen_through += 1;
            }
            let is_line = effect.kind == Kind::Stroke && !effect.is_on_edge() && is_below && object.object("Clr").is_some();
            let line = is_line.then(|| effect.length("Sz"));
            let drawn = Drawn { blend, opacity, shade, cover: shape, line };
            if is_below { all.below.push(drawn) } else { all.within.push(drawn) }
        }
        all.within.extend(self.inner_strokes(cover, place, own, photo));
        for effect in self.list.iter().filter(|effect| effect.kind == Kind::Bevel) {
            if effect.object.is("useTexture") == Some(true) {
                missing.push("the texture of its bevel is left out");
            }
            self.shine(effect, cover, place, photo, &mut all);
        }
        self.missing.extend(missing);
        all
    }

    /// The line that a bevel may follow.
    fn stroke(&self) -> Option<&Effect<'a>> {
        self.list.iter().rfind(|effect| effect.kind == Kind::Stroke)
    }

    fn bevel(&self, effect: &Effect, light: (f64, f64)) -> Option<Bevel> {
        let along_line = self.stroke().map(|stroke| match stroke.object.word("Styl") {
            Some("InsF") => Side::Inside,
            Some("CtrF") => Side::Both,
            _ => Side::Outside,
        });
        Bevel::read(&effect.object, along_line, light)
    }

    /// The light and the shadow of a bevel, which lie above everything else.
    fn shine(&self, effect: &Effect, cover: &[f32], place: Place, photo: &Photo, all: &mut DrawnAll) {
        let (object, width) = (&effect.object, place.width());
        let Some(bevel) = self.bevel(effect, photo.light) else { return };
        let mut shine = bevel.shine(cover, width);
        if object.word("bvlS") == Some("strokeEmboss")
            && let Some(stroke) = self.stroke()
        {
            let size = stroke.length("Sz") / if stroke.is_on_edge() { 2.0 } else { 1.0 };
            let turned: Vec<_> = cover.iter().map(|cover| 1.0 - cover).collect();
            let (outer, inner) = (grown(cover, width, size), grown(&turned, width, size));
            for (at, shine) in shine.iter_mut().enumerate() {
                *shine *= outer[at].min(inner[at]);
            }
        }
        for (mode, color, opacity, sign) in [("sdwM", "sdwC", "sdwO", -1.0), ("hglM", "hglC", "hglO", 1.0)] {
            let Some(color) = object.object(color).and_then(|color| colour::of(color, photo.hue)) else { continue };
            let drawn = || Drawn {
                blend: blend_named(object.word(mode).unwrap_or("Nrml")),
                opacity: object.part(opacity).unwrap_or(1.0) as f32,
                shade: Box::new(move |_, _| (color, 1.0)),
                cover: shine.iter().map(|shine| (shine * sign).max(0.0)).collect(),
                line: None,
            };
            if bevel.side != Side::Inside {
                all.below.push(drawn());
            }
            if bevel.side != Side::Outside {
                all.within.push(drawn());
            }
        }
    }

    /// How solid the effect is at each dot, and whether it lies under the layer.
    fn shape(effect: &Effect, cover: &[f32], place: Place, photo: &Photo) -> (Vec<f32>, bool) {
        let width = place.width();
        let object = &effect.object;
        let turned = || cover.iter().map(|cover| 1.0 - cover).collect::<Vec<_>>();
        let size = effect.length("blur");
        let choke = object.part("Ckmt").unwrap_or(0.0) as f32;
        let curve = |mut shape: Vec<f32>| {
            let range = object.part("Inpr").unwrap_or(1.0).max(0.01) as f32;
            if let Some(contour) = object.object("TrnS").and_then(contour) {
                shape.iter_mut().for_each(|dot| *dot = super::change::along(&contour, *dot / range));
            } else if range < 1.0 {
                shape.iter_mut().for_each(|dot| *dot = (*dot / range).min(1.0));
            }
            shape
        };
        match effect.kind {
            Kind::Pattern | Kind::Gradient | Kind::Color => (vec![1.0; cover.len()], false),
            Kind::DropShadow | Kind::InnerShadow => {
                let is_shared = object.is("uglg") == Some(true);
                let angle = if is_shared { photo.light.0 } else { object.number("lagl").unwrap_or(120.0) };
                let (sin, cos) = angle.to_radians().sin_cos();
                let far = f64::from(effect.length("Dstn"));
                let is_below = effect.kind == Kind::DropShadow;
                let shape = if is_below { cover.to_vec() } else { turned() };
                let shape = moved(&shape, width, (-far * cos, far * sin), if is_below { 0.0 } else { 1.0 });
                (curve(spread(shape, width, size, choke)), is_below)
            }
            Kind::Satin => {
                let (sin, cos) = object.number("lagl").unwrap_or(19.0).to_radians().sin_cos();
                let far = f64::from(effect.length("Dstn"));
                let (right, down) = ((far * cos).round(), (-far * sin).round());
                let mut shape = spread(cover.to_vec(), width, size, 0.0);
                if let Some(bend) = object.object("MpgS").and_then(contour) {
                    shape.iter_mut().for_each(|dot| *dot = super::change::along(&bend, *dot));
                }
                let mut one = moved(&shape, width, (right, down), 0.0);
                let other = moved(&shape, width, (-right, -down), 0.0);
                let is_turned = object.is("Invr") == Some(true);
                for (one, other) in one.iter_mut().zip(other) {
                    let apart = (*one - other).abs();
                    *one = if is_turned { 1.0 - apart } else { apart };
                }
                (one, false)
            }
            Kind::Bevel => (Vec::new(), false),
            Kind::OuterGlow => (curve(spread(cover.to_vec(), width, size, choke)), true),
            Kind::InnerGlow => {
                let mut shape = spread(turned(), width, size, choke);
                if object.word("glwS") == Some("SrcC") {
                    shape.iter_mut().for_each(|dot| *dot = 1.0 - *dot);
                }
                (curve(shape), false)
            }
            Kind::Stroke => {
                let size = effect.length("Sz");
                match object.word("Styl") {
                    Some("InsF") => (grown(&turned(), width, size), false),
                    Some("CtrF") => (grown(cover, width, size / 2.0), true),
                    _ => (grown(cover, width, size), true),
                }
            }
        }
    }

    /// The inner half of strokes that lie on the edge.
    fn inner_strokes(&self, cover: &[f32], place: Place, own: Place, photo: &Photo) -> Vec<Drawn> {
        let is_middle = |effect: &&Effect| effect.kind == Kind::Stroke && effect.is_on_edge();
        let turned: Vec<_> = cover.iter().map(|cover| 1.0 - cover).collect();
        self.list
            .iter()
            .filter(is_middle)
            .filter_map(|effect| {
                let object = &effect.object;
                Some(Drawn {
                    blend: blend_named(object.word("Md")?),
                    opacity: object.part("Opct")? as f32,
                    shade: colour::shade(object, own, photo)?,
                    cover: grown(&turned, place.width(), effect.length("Sz") / 2.0),
                    line: None,
                })
            })
            .collect()
    }
}

/// A part of the size makes the shape wider, the rest its edge softer.
pub fn spread(shape: Vec<f32>, width: usize, size: f32, choke: f32) -> Vec<f32> {
    let wider = (size * choke).round();
    let mut shape = if wider > 0.0 { grown(&shape, width, wider) } else { shape };
    // Two boxes, each as wide as what is left of the size, as the shadows of finished pictures show.
    soften(&mut shape, width, &[((size - wider - 1.0) / 2.0).max(0.0); 2]);
    shape
}

/// The shape at another place; what comes in from outside is `outside`.
fn moved(shape: &[f32], width: usize, (right, down): (f64, f64), outside: f32) -> Vec<f32> {
    let height = shape.len() / width.max(1);
    let (first, line) = (right.floor(), down.floor());
    let (part, share) = ((right - first) as f32, (down - line) as f32);
    let at = |x: i64, y: i64| {
        let is_inside = (0..width as i64).contains(&x) && (0..height as i64).contains(&y);
        if is_inside { shape[y as usize * width + x as usize] } else { outside }
    };
    let mut moved = vec![0.0; shape.len()];
    crate::hands::fill(&mut moved, width, |y, row| {
        for (x, dot) in row.iter_mut().enumerate() {
            let (x, y) = (x as i64 - first as i64, y as i64 - line as i64);
            let above = at(x, y - 1) * (1.0 - part) + at(x - 1, y - 1) * part;
            let own = at(x, y) * (1.0 - part) + at(x - 1, y) * part;
            *dot = above * share + own * (1.0 - share);
        }
    });
    moved
}

/// How the strength of an effect is led on, if not evenly.
pub fn contour(object: &Object) -> Option<Vec<f32>> {
    let points: Vec<_> = object
        .objects("Crv")
        .filter_map(|point| Some((point.number("Hrzn")? as f32 / 255.0, point.number("Vrtc")? as f32 / 255.0)))
        .collect();
    let is_even = points.iter().all(|(at, to)| (at - to).abs() < 1e-3);
    if is_even { None } else { super::change::smooth(&points) }
}

fn blend_named(word: &str) -> Blend {
    const WORDS: [(&str, Blend); 44] = [
        ("Nrml", Blend::Normal),
        ("Dslv", Blend::Dissolve),
        ("Mltp", Blend::Multiply),
        ("Scrn", Blend::Screen),
        ("Ovrl", Blend::Overlay),
        ("SftL", Blend::SoftLight),
        ("HrdL", Blend::HardLight),
        ("Drkn", Blend::Darken),
        ("Lghn", Blend::Lighten),
        ("CDdg", Blend::ColorDodge),
        ("CBrn", Blend::ColorBurn),
        ("linearBurn", Blend::LinearBurn),
        ("linearDodge", Blend::Add),
        ("vividLight", Blend::VividLight),
        ("linearLight", Blend::LinearLight),
        ("pinLight", Blend::PinLight),
        ("hardMix", Blend::HardMix),
        ("Dfrn", Blend::Difference),
        ("Xclu", Blend::Exclusion),
        ("H", Blend::Hue),
        ("Strt", Blend::Saturation),
        ("Clr", Blend::Color),
        ("Lmns", Blend::Luminosity),
        ("darkerColor", Blend::DarkerColor),
        ("lighterColor", Blend::LighterColor),
        ("blendSubtraction", Blend::Subtract),
        ("blendDivide", Blend::Divide),
        // Newer ones write these names out.
        ("normal", Blend::Normal),
        ("dissolve", Blend::Dissolve),
        ("multiply", Blend::Multiply),
        ("screen", Blend::Screen),
        ("overlay", Blend::Overlay),
        ("softLight", Blend::SoftLight),
        ("hardLight", Blend::HardLight),
        ("darken", Blend::Darken),
        ("lighten", Blend::Lighten),
        ("colorDodge", Blend::ColorDodge),
        ("colorBurn", Blend::ColorBurn),
        ("difference", Blend::Difference),
        ("exclusion", Blend::Exclusion),
        ("hue", Blend::Hue),
        ("saturation", Blend::Saturation),
        ("color", Blend::Color),
        ("luminosity", Blend::Luminosity),
    ];
    WORDS.iter().find(|(other, _)| *other == word).map_or(Blend::Normal, |(_, blend)| *blend)
}

/// Lays all of them on one dot, one after the other.
pub fn on_dot(list: &[Drawn], at: usize, place: (i32, i32), dot: &mut [f32]) {
    debug_assert!(dot.len() <= MOST);
    list.iter().for_each(|drawn| drawn.on(at, place, 1.0, dot));
}
