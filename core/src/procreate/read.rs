use std::collections::HashMap;

use super::keyed::{Keyed, Object};
use super::tiles::{Canvas, Tile, Turn};
use super::zip::Archive;
use crate::document::{Background, Blend, Document, Group, Layer, Loss, Mask, Node, PixelId, PixelSource, Raster};
use crate::error::{Error, Result, damaged};

const LARGEST_PROPERTY_LIST: usize = 512 << 20;
const DEEPEST_GROUP: usize = 64;

pub struct Procreate {
    archive: Archive,
    tiles: HashMap<String, Vec<Tile>>,
    canvas: Canvas,
    composite: Option<PixelId>,
}

impl Procreate {
    pub fn open(bytes: Vec<u8>) -> Result<(Document, Self)> {
        let archive = Archive::open(bytes)?;
        let keyed = Keyed::parse(&archive.read("Document.archive", LARGEST_PROPERTY_LIST)?)?;
        let root = keyed.root()?;
        let canvas = canvas(root)?;

        let mut tiles: HashMap<String, Vec<Tile>> = HashMap::new();
        for (layer, tile) in archive.names().filter_map(Tile::parse) {
            tiles.entry(layer.to_owned()).or_default().push(tile);
        }

        let mut losses = Vec::new();
        let nodes = nodes(&root.list("unwrappedLayers")?, "", 0, &mut losses)?;
        let (width, height) = canvas.shown_size();
        let document = Document {
            width,
            height,
            dpi: root.number("SilicaDocumentArchiveDPIKey").filter(|dpi| (1.0..=30000.0).contains(dpi)).unwrap_or(72.0),
            icc_profile: root.object("colorProfile").and_then(|p| p.data("SiColorProfileArchiveICCDataKey")).map(<[u8]>::to_vec),
            background: Background { rgb: background_rgb(root), visible: !root.flag("backgroundHidden") },
            nodes,
            losses,
            is_whole: true,
        };
        let composite = root.object("composite").and_then(|c| c.text("UUID")).map(|id| PixelId(id.to_owned()));
        Ok((document, Self { archive, tiles, canvas, composite }))
    }

    fn join<const C: usize>(&self, id: &PixelId, blank: [u8; C]) -> Result<Raster<C>> {
        let tiles = self.tiles.get(&id.0).map_or(&[][..], Vec::as_slice);
        self.canvas.join(&self.archive, tiles, blank)
    }
}

impl PixelSource for Procreate {
    fn layer(&self, id: &PixelId) -> Result<Raster<4>> {
        let mut raster = self.join(id, [0; 4])?.trimmed(|p| p[3] == 0);
        raster.pixels.iter_mut().for_each(divide_by_alpha);
        Ok(raster)
    }

    fn mask(&self, id: &PixelId) -> Result<Raster<1>> {
        self.join(id, [255])
    }

    fn composite(&self) -> Result<Option<Raster<4>>> {
        match &self.composite {
            Some(id) if self.tiles.contains_key(&id.0) => self.layer(id).map(Some),
            _ => Ok(None),
        }
    }
}

fn divide_by_alpha(pixel: &mut [u8; 4]) {
    let alpha = pixel[3] as u32;
    match alpha {
        0 => *pixel = [0; 4],
        255 => {}
        _ => {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

fn canvas(root: Object) -> Result<Canvas> {
    let size = root.text("size").and_then(|text| {
        let (width, height) = text.trim_matches(['{', '}']).split_once(',')?;
        Some((width.trim().parse::<f64>().ok()? as u32, height.trim().parse::<f64>().ok()? as u32))
    });
    let Some((width, height)) = size.filter(|&(w, h)| w > 0 && h > 0) else {
        return damaged("the canvas size is missing");
    };
    let tile_size = root.integer("tileSize").and_then(|n| u32::try_from(n).ok()).unwrap_or(256);
    if tile_size == 0 || tile_size > 4096 {
        return Err(Error::Unsupported(format!("tile size {tile_size}")));
    }
    let turn =
        Turn::new(root.integer("orientation").unwrap_or(1), root.flag("flippedHorizontally"), root.flag("flippedVertically"))?;
    Ok(Canvas { width, height, tile_size, turn })
}

fn background_rgb(root: Object) -> [u8; 3] {
    let mut rgb = [255; 3];
    if let Some(bytes) = root.data("backgroundColor") {
        for (channel, value) in rgb.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *channel = byte(f32::from_le_bytes(*value) as f64);
        }
    }
    rgb
}

fn byte(share: f64) -> u8 {
    (share.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn nodes(items: &[Object], path: &str, depth: usize, losses: &mut Vec<Loss>) -> Result<Vec<Node>> {
    if depth > DEEPEST_GROUP {
        return damaged("groups are nested too deeply");
    }
    let mut nodes = Vec::with_capacity(items.len());
    for &item in items {
        let is_group = item.has("children");
        let name = item.text("name").unwrap_or(if is_group { "Group" } else { "Layer" }).to_owned();
        let path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
        let opacity = byte(item.number("opacity").unwrap_or(1.0));
        nodes.push(if is_group {
            Node::Group(Group {
                opacity,
                visible: !item.flag("isHidden"),
                clipped: item.flag("isClipped"),
                collapsed: item.flag("isCollapsed"),
                children: self::nodes(&item.list("children")?, &path, depth + 1, losses)?,
                name,
            })
        } else {
            Node::Layer(layer(item, name, path, opacity, losses)?)
        });
    }
    Ok(nodes)
}

fn layer(item: Object, name: String, path: String, opacity: u8, losses: &mut Vec<Loss>) -> Result<Layer> {
    let mut lost = |what: String| losses.push(Loss { layer: path.clone(), what });
    let Some(id) = item.text("UUID") else {
        return damaged(format!("layer {path} has no id"));
    };
    let number = item.integer("extendedBlend").or_else(|| item.integer("blend")).unwrap_or(0);
    let blend = blend(number).unwrap_or_else(|| {
        lost(format!("unknown blend mode {number}, written as Normal"));
        Blend::Normal
    });
    if item.has("text") {
        lost("text is written as pixels, not as editable text".into());
    }
    let mask = item.object("mask").and_then(|mask| {
        let id = mask.text("UUID")?;
        Some(Mask { visible: !mask.flag("hidden"), pixels: PixelId(id.to_owned()) })
    });
    Ok(Layer {
        name,
        opacity,
        visible: !item.flag("hidden"),
        clipped: item.flag("clipped"),
        alpha_locked: item.flag("preserve"),
        blend,
        pixels: PixelId(id.to_owned()),
        mask,
    })
}

fn blend(number: i64) -> Option<Blend> {
    Some(match number {
        0 => Blend::Normal,
        1 => Blend::Multiply,
        2 => Blend::Screen,
        3 => Blend::Add,
        4 => Blend::Lighten,
        5 => Blend::Exclusion,
        6 => Blend::Difference,
        7 => Blend::Subtract,
        8 => Blend::LinearBurn,
        9 => Blend::ColorDodge,
        10 => Blend::ColorBurn,
        11 => Blend::Overlay,
        12 => Blend::HardLight,
        13 => Blend::Color,
        14 => Blend::Luminosity,
        15 => Blend::Hue,
        16 => Blend::Saturation,
        17 => Blend::SoftLight,
        19 => Blend::Darken,
        20 => Blend::HardMix,
        21 => Blend::VividLight,
        22 => Blend::LinearLight,
        23 => Blend::PinLight,
        24 => Blend::LighterColor,
        25 => Blend::DarkerColor,
        26 => Blend::Divide,
        _ => return None,
    })
}
