use std::collections::HashSet;

use serde::Serialize;

use crate::error::{Error, Result};

pub struct Document {
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub icc_profile: Option<Vec<u8>>,
    pub background: Background,
    /// Topmost first.
    pub nodes: Vec<Node>,
    pub losses: Vec<Loss>,
    /// Whether the flattened picture of the source still shows this document.
    pub is_whole: bool,
}

pub const LEFT_OUT: &str = "left out as asked";

/// What happened `count` times, told once.
pub fn times(what: &str, count: usize) -> String {
    if count > 1 { format!("{what} ({count} times)") } else { what.to_owned() }
}

impl Document {
    /// How many names of layers and groups there are.
    pub fn count_names(&self) -> usize {
        let mut names = HashSet::new();
        note(&self.nodes, "", &mut names);
        names.len()
    }

    /// Takes the layers and groups with these names out. What is clipped to one of them goes with it.
    pub fn leave_out(&mut self, names: &[String]) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let mut gone = Vec::new();
        prune(&mut self.nodes, "", names, &mut gone);
        if let Some(name) = names.iter().find(|&name| !gone.iter().any(|loss| loss.layer == *name)) {
            return Err(Error::NoLayer(name.clone()));
        }
        if self.nodes.is_empty() {
            return Err(Error::NothingLeft);
        }
        let mut left = HashSet::new();
        note(&self.nodes, "", &mut left);
        self.losses.retain(|loss| loss.layer.is_empty() || left.contains(&loss.layer));
        let mut told: Vec<(Loss, usize)> = Vec::new();
        for loss in gone {
            match told.iter_mut().find(|(other, _)| *other == loss) {
                Some((_, count)) => *count += 1,
                None => told.push((loss, 1)),
            }
        }
        self.losses.extend(told.into_iter().map(|(loss, count)| Loss { what: times(&loss.what, count), layer: loss.layer }));
        self.is_whole = false;
        Ok(())
    }
}

/// The name of a node with those of the groups around it.
pub fn path_of(path: &str, node: &Node) -> String {
    let name = match node {
        Node::Group(group) => &group.name,
        Node::Layer(layer) => &layer.name,
    };
    if path.is_empty() { name.clone() } else { format!("{path}/{name}") }
}

fn note(nodes: &[Node], path: &str, names: &mut HashSet<String>) {
    for node in nodes {
        let path = path_of(path, node);
        if let Node::Group(group) = node {
            note(&group.children, &path, names);
        }
        names.insert(path);
    }
}

fn prune(nodes: &mut Vec<Node>, path: &str, names: &[String], gone: &mut Vec<Loss>) {
    // From the bottom up, because a layer is clipped to the first one below it that is not clipped itself.
    let mut is_base_gone = false;
    for index in (0..nodes.len()).rev() {
        let name = path_of(path, &nodes[index]);
        let is_clipped = match &nodes[index] {
            Node::Group(group) => group.clipped,
            Node::Layer(layer) => layer.clipped,
        };
        let is_asked = names.contains(&name);
        if !is_clipped {
            is_base_gone = is_asked;
        }
        if is_asked || is_base_gone {
            nodes.remove(index);
            let what = if is_asked { LEFT_OUT } else { "left out with the layer it is clipped to" };
            gone.push(Loss { layer: name, what: what.to_owned() });
        } else if let Node::Group(group) = &mut nodes[index] {
            prune(&mut group.children, &name, names, gone);
        }
    }
}

pub struct Background {
    pub rgb: [u8; 3],
    pub visible: bool,
}

pub enum Node {
    Group(Group),
    Layer(Layer),
}

pub struct Group {
    pub name: String,
    pub opacity: u8,
    pub visible: bool,
    pub clipped: bool,
    pub collapsed: bool,
    /// Topmost first.
    pub children: Vec<Node>,
}

pub struct Layer {
    pub name: String,
    pub opacity: u8,
    pub visible: bool,
    pub clipped: bool,
    pub alpha_locked: bool,
    pub blend: Blend,
    pub pixels: PixelId,
    pub mask: Option<Mask>,
}

pub struct Mask {
    pub visible: bool,
    pub pixels: PixelId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Add,
    Lighten,
    Exclusion,
    Difference,
    Subtract,
    LinearBurn,
    ColorDodge,
    ColorBurn,
    Overlay,
    HardLight,
    Color,
    Luminosity,
    Hue,
    Saturation,
    SoftLight,
    Darken,
    HardMix,
    VividLight,
    LinearLight,
    PinLight,
    LighterColor,
    DarkerColor,
    Divide,
    /// Whole dots here and there in place of half clear ones.
    Dissolve,
}

impl Blend {
    /// How Photoshop calls each.
    const KEYS: [(Self, &'static [u8; 4]); 27] = [
        (Blend::Normal, b"norm"),
        (Blend::Multiply, b"mul "),
        (Blend::Screen, b"scrn"),
        (Blend::Add, b"lddg"),
        (Blend::Lighten, b"lite"),
        (Blend::Exclusion, b"smud"),
        (Blend::Difference, b"diff"),
        (Blend::Subtract, b"fsub"),
        (Blend::LinearBurn, b"lbrn"),
        (Blend::ColorDodge, b"div "),
        (Blend::ColorBurn, b"idiv"),
        (Blend::Overlay, b"over"),
        (Blend::HardLight, b"hLit"),
        (Blend::Color, b"colr"),
        (Blend::Luminosity, b"lum "),
        (Blend::Hue, b"hue "),
        (Blend::Saturation, b"sat "),
        (Blend::SoftLight, b"sLit"),
        (Blend::Darken, b"dark"),
        (Blend::HardMix, b"hMix"),
        (Blend::VividLight, b"vLit"),
        (Blend::LinearLight, b"lLit"),
        (Blend::PinLight, b"pLit"),
        (Blend::LighterColor, b"lgCl"),
        (Blend::DarkerColor, b"dkCl"),
        (Blend::Divide, b"fdiv"),
        (Blend::Dissolve, b"diss"),
    ];

    pub fn key(self) -> &'static [u8; 4] {
        Self::KEYS.iter().find(|(blend, _)| *blend == self).map_or(b"norm", |(_, key)| key)
    }

    pub fn named(key: [u8; 4]) -> Option<Self> {
        Self::KEYS.iter().find(|(_, other)| **other == key).map(|(blend, _)| *blend)
    }
}

/// Something the target file does not carry the way the source did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Loss {
    /// Names from the outermost group to the layer, joined with "/". Empty for the whole document.
    pub layer: String,
    pub what: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PixelId(pub String);

/// Pixels are read one layer at a time, so a file with many layers fits in memory.
pub trait PixelSource {
    /// Red, green, blue, alpha; colour is not multiplied by alpha.
    fn layer(&self, id: &PixelId) -> Result<Raster<4>>;
    /// 255 shows the layer, 0 hides it. Outside the raster the mask is 255.
    fn mask(&self, id: &PixelId) -> Result<Raster<1>>;
    /// The whole picture as the source program shows it.
    fn composite(&self) -> Result<Option<Raster<4>>>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn area(self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn right(self) -> u32 {
        self.left + self.width
    }

    pub fn bottom(self) -> u32 {
        self.top + self.height
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Raster<const CHANNELS: usize> {
    pub rect: Rect,
    /// Row by row, `rect.area()` long.
    pub pixels: Vec<[u8; CHANNELS]>,
}

impl Raster<4> {
    /// All pixels of a canvas of this size; around the raster it is clear.
    pub fn spread(&self, width: u32, height: u32) -> Vec<[u8; 4]> {
        let mut out = vec![[255, 255, 255, 0]; width as usize * height as usize];
        let from = self.rect;
        if from.width > 0 {
            let rows = out.chunks_exact_mut(width as usize).skip(from.top as usize);
            for (row, source) in rows.zip(self.pixels.chunks_exact(from.width as usize)) {
                for (out, pixel) in row[from.left as usize..].iter_mut().zip(source) {
                    if pixel[3] > 0 {
                        *out = *pixel;
                    }
                }
            }
        }
        out
    }
}

impl<const CHANNELS: usize> Raster<CHANNELS> {
    pub fn empty() -> Self {
        Self { rect: Rect::default(), pixels: Vec::new() }
    }

    /// Cuts the rows and columns at the edges in which every pixel is `blank`.
    pub fn trimmed(self, blank: impl Fn(&[u8; CHANNELS]) -> bool) -> Self {
        let width = self.rect.width as usize;
        if width == 0 {
            return Self::empty();
        }
        let (mut left, mut right, mut top, mut bottom) = (width, 0, usize::MAX, 0);
        for (y, row) in self.pixels.chunks_exact(width).enumerate() {
            let Some(first) = row.iter().position(|p| !blank(p)) else { continue };
            let last = row.iter().rposition(|p| !blank(p)).unwrap_or(first);
            left = left.min(first);
            right = right.max(last + 1);
            top = top.min(y);
            bottom = y + 1;
        }
        if top == usize::MAX {
            return Self::empty();
        }
        let rect = Rect {
            left: self.rect.left + left as u32,
            top: self.rect.top + top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        };
        if rect == self.rect {
            return self;
        }
        let pixels = self
            .pixels
            .chunks_exact(width)
            .skip(top)
            .take(bottom - top)
            .flat_map(|row| row[left..right].iter().copied())
            .collect();
        Self { rect, pixels }
    }
}
