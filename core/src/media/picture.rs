//! Settings for pictures.

use std::cmp::Ordering;
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use crate::corners::{self, Corners, Small};
use crate::document::{self, PixelSource};
use crate::error::{Error, Result};
use crate::form::{Area, Cut};
use crate::kind::Kind;
use crate::page;
use crate::photoshop;
use crate::place::Part;
use crate::procreate::Procreate;
use crate::profile::Profile;
use crate::reader::{Grey, Reader, Text};
use crate::touch::{self, Touch};
use crate::vector::Point;
use crate::{bent, rows};

use super::bright::{Bright, Light, RELATIVE_PEAK};
use super::ffmpeg::{self, Input, Progress, Stream, Stretch};
use super::gif::{self, Loss};
use super::labels::{self, Labels, Turn};
use super::paper::{self, Colours, Dots, Sheet};
use super::playing::NOT_BRIGHT;
use super::raw::{Hue, Raw};
use super::{Made, apng, camera, colours, dots, halves, jpeg, jxl, lit, png, whole};

const PAM: &str = "pam_pipe";
const COLOURS: &str = "rgb24|rgba|rgb48be|rgba64be";
pub(super) const CUT: &str = "it ends before the picture does";
const NO_NOTES: &str = "what the camera wrote down, such as the day and the place, is not there";
pub(super) const TOO_BRIGHT: &str = "light brighter than white became white";
const PALER: &str = "strong colours can look paler: this kind keeps no colour profile";

/// How FFmpeg calls the reader of a kind. It is always named, since FFmpeg would trust the name of a file.
fn reader(kind: Kind, data: &[u8]) -> Option<&'static str> {
    Some(match kind {
        Kind::Jpeg => "jpeg_pipe",
        Kind::Png if labels::moves(kind, data) => "apng",
        // It is a PNG by then.
        Kind::Png | Kind::Jxl => "png_pipe",
        Kind::WebP if labels::moves(kind, data) => "webp_anim",
        Kind::WebP => "webp_pipe",
        Kind::Heic | Kind::Avif => "mov",
        Kind::Gif => "gif",
        Kind::Tiff => "tiff_pipe",
        Kind::Bmp => "bmp_pipe",
        Kind::Ico => "ico",
        Kind::Jp2 => "j2k_pipe",
        Kind::Psd => "psd_pipe",
        Kind::Tga => ffmpeg::TGA,
        Kind::Dds => "dds_pipe",
        Kind::Exr => "exr_pipe",
        Kind::Hdr if data.starts_with(b"P") => "pfm_pipe",
        Kind::Hdr => "hdr_pipe",
        Kind::Qoi => "qoi_pipe",
        Kind::Pcx => "pcx_pipe",
        Kind::Ppm => match data.get(1) {
            Some(b'1' | b'4') => "pbm_pipe",
            Some(b'2' | b'5') => "pgm_pipe",
            Some(b'7') => PAM,
            _ => "ppm_pipe",
        },
        Kind::Xbm => "xbm_pipe",
        Kind::Procreate | Kind::Raw => PAM,
        _ => return None,
    })
}

/// One thread: each further one keeps room for a picture of its own, and there is only one to write.
const STILL: &str = "-threads 1 -frames:v 1 -update 1 -f image2";

const ALL_COLOURS: u32 = 0;
/// The best quality of a WebP, which a moving picture without a loss keeps as it is.
const EXACT_WEBP: u32 = 90;

/// The qualities a kind can be written in, the usual one first and the poorest that still looks good last.
pub fn qualities(kind: Kind) -> &'static [u32] {
    match kind {
        Kind::Jpeg => &[92, 88, 84, 78, 72, 66, 60],
        Kind::WebP => &[EXACT_WEBP, 85, 80, 75, 70, 60, 50],
        // Close together at the end: there one step can take away most of the bytes.
        Kind::Avif => &[20, 24, 28, 32, 34, 36, 38, 39, 40, 41, 42, 43, 44],
        // How many colours, or all.
        Kind::Png => &[ALL_COLOURS, 256, 128, 64, 32, 16],
        // By how much a dot may change and still stays what it was. Nobody sees either.
        Kind::Gif => &[1, 3],
        _ => &[0],
    }
}

/// The ones after these, for a limit that must hold. Whoever looks closely sees the difference.
pub fn rougher(kind: Kind) -> &'static [u32] {
    if kind == Kind::Jpeg { &[50, 40, 30, 20, 10] } else { &[] }
}

/// The settings of a kind that can be written, without its filters.
fn writer(kind: Kind, motion: Option<&Motion>, quality: u32, longest: u32) -> Option<String> {
    /// From here on an AVIF is made three times as fast, and about a twelfth larger.
    const LARGE: u32 = 2000;
    /// Else FFmpeg moves every time to the nearest one of an even beat.
    const CLOCK: &str = "-enc_time_base 1:1000";
    let speed = if longest > LARGE { 6 } else { 4 };
    Some(match kind {
        // Written here, out of the dots.
        Kind::Jpeg | Kind::Gif => String::new(),
        // Packed here.
        Kind::Png => "-frames:v 1 -c:v png -pred none -compression_level 1 -f image2pipe pipe:1".into(),
        Kind::Tiff => format!("-c:v tiff -compression_algo lzw {STILL}"),
        Kind::Bmp => format!("-c:v bmp {STILL}"),
        Kind::WebP if let Some(motion) = motion => {
            let how = if motion.is_exact && quality == EXACT_WEBP {
                "-lossless 1 -quality 100".into()
            } else {
                format!("-quality {quality}")
            };
            format!("-c:v libwebp_anim -compression_level 6 {how} -fps_mode passthrough {CLOCK} -loop {} -f webp", motion.plays)
        }
        Kind::WebP => format!("-c:v libwebp -compression_level 6 -quality {quality} -frames:v 1 -f webp"),
        Kind::Avif if let Some(motion) = motion => {
            let quality = format!("-crf {quality} -cpu-used {} -row-mt 1", speed + 1);
            format!("-c:v libaom-av1 {quality} -fps_mode passthrough {CLOCK} -loop {} -f avif", motion.plays)
        }
        Kind::Avif => format!("-c:v libaom-av1 -still-picture 1 -crf {quality} -cpu-used {speed} -row-mt 1 -frames:v 1 -f avif"),
        Kind::Ico => "-c:v png -frames:v 1 -f ico".into(),
        _ => return None,
    })
}

pub fn can_write(kind: Kind) -> bool {
    writer(kind, None, 0, 0).is_some()
}

pub fn can_read(kind: Kind) -> bool {
    reader(kind, &[]).is_some()
}

pub fn can(from: Kind, to: Kind) -> bool {
    from != to && can_read(from) && (can_write(to) || to == Kind::Pdf)
}

/// Whether a picture of this kind can be cut and get another size as one of that. An icon has sizes of its own.
pub fn can_resize(from: Kind, to: Kind) -> bool {
    can_read(from) && to != Kind::Ico && can_write(to)
}

pub fn straighten(path: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Made> {
    if to == Kind::Pdf {
        return paper::convert(path, from, true, output, progress);
    }
    let mut picture = Picture::open(path, from, to)?;
    let missed = picture.straighten()?;
    let mut made = convert_whole(&picture, to, output, progress)?;
    made.losses.extend(missed.map(str::to_owned));
    Ok(made)
}

/// Whether a picture of this kind can be straightened into one of that.
pub fn can_straighten(from: Kind, to: Kind) -> bool {
    can_read(from) && (can_write(to) || to == Kind::Pdf)
}

pub fn convert(path: &Path, from: Kind, to: Kind, output: &Path, progress: Progress) -> Result<Made> {
    if to == Kind::Pdf {
        return paper::convert(path, from, false, output, progress);
    }
    let picture = Picture::open(path, from, to)?;
    let mut made = convert_whole(&picture, to, output, progress)?;
    // What a picture lost before leaves grain behind that is costly to keep: a copy need not weigh more than it.
    const STEPS: usize = 2;
    let had_losses = matches!(from, Kind::Jpeg | Kind::Heic | Kind::Avif | Kind::WebP | Kind::Jxl);
    if had_losses && matches!(to, Kind::WebP | Kind::Avif) && picture.scene.motion.is_none() {
        let most = fs::metadata(path)?.len();
        for &quality in qualities(to).iter().skip(1).take(STEPS) {
            if fs::metadata(output)?.len() <= most {
                break;
            }
            made = picture.write(Take { quality, shape: Shape::Whole }, output, progress)?;
        }
    }
    Ok(made)
}

/// `is_last` says that the PNG is the result, worth packing well.
/// A PNG that is read again right away.
const QUICK: &str = "-frames:v 1 -c:v png -compression_level 1 -f image2pipe pipe:1";

pub fn touch(path: &Path, from: Kind, touch: Touch, output: &Path, is_last: bool, progress: Progress) -> Result<Made> {
    const TOUCHED: f32 = 0.95;
    let mut picture = Picture::open(path, from, Kind::Png)?;
    if picture.moves() {
        return Err(Error::Unsupported("taking the background out of a moving picture, or enlarging one".into()));
    }
    let words = ["-filter_complex".to_owned(), format!("{},format=rgba[o]", picture.scene.inlet), "-map".into(), "[o]".into()];
    let (pam, complaint) = picture.pam(&words, &|_| progress(0.0))?;
    let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))?;
    let folder = Part::folder(&output.with_added_extension("touch"))?;
    let touched = touch::touched(dots, touch, &folder.0, &|done| progress(done * TOUCHED))?;
    drop(pam);
    let shown = Shown {
        longest: dots::Dots::read(&touched).map_or(0, |dots| dots.width.max(dots.height)) as u32,
        pam: touched,
        complaint: complaint.or_else(|| picture.complaint()),
        has_table: false,
        is_clear: true,
        light: picture.scene.light,
        is_settled: true,
    };
    picture.scene = Scene::shown(&shown, Kind::Png);
    picture.shown = Some(shown);
    let mut made = if is_last {
        convert_whole(&picture, Kind::Png, output, &|_| progress(TOUCHED))?
    } else {
        let words = picture.scene.filters(Kind::Png, Take { quality: ALL_COLOURS, shape: Shape::Whole });
        let (png, _) = picture.taken(&words, QUICK, &|_| progress(TOUCHED))?;
        fs::write(output, picture.labels.write(Kind::Png, &png).unwrap_or(png))?;
        let losses = picture.scene.losses(from, Kind::Png, &picture.data, &picture.labels, &picture.labels);
        Made { losses, of_layers: picture.of_layers.clone(), complaint: picture.complaint() }
    };
    if touch.times > 1 {
        made.losses.push(touch::GUESSED.to_owned());
    }
    Ok(made)
}

pub fn cleared(path: &Path, from: Kind, longest: u32) -> Result<Vec<u8>> {
    let picture = Picture::open(path, from, Kind::Png)?;
    let smaller = format!("scale=w='min(iw,{longest})':h='min(ih,{longest})':force_original_aspect_ratio=decrease:flags=area");
    let filter = format!("{},{smaller},format=rgba[o]", picture.scene.inlet);
    let words = ["-filter_complex".to_owned(), filter, "-map".into(), "[o]".into()];
    let (pam, _) = picture.pam(&words, &|_| ControlFlow::Continue(()))?;
    let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))?;
    let touch = touch::Touch { no_ground: true, times: 1 };
    // Only what is made larger needs a folder.
    let pam = touch::touched(dots, touch, Path::new(""), &|_| ControlFlow::Continue(()))?;
    let dots = dots::Dots::read(&pam).ok_or(Error::Broken)?;
    let input = Input { bytes: Some(dots.bytes), raw: Some(("rgba", dots.width, dots.height)), ..Input::whole(Path::new("")) };
    Ok(ffmpeg::take(&input, &QUICK.split(' ').collect::<Vec<_>>())?.0)
}

const PLAIN: [&str; 8] = ["-map", "[o]", "-frames:v", "1", "-c:v", "rawvideo", "-f", "rawvideo"];

pub fn drawn_as(dots: dots::Dots, is_clear: bool, (width, height): (usize, usize)) -> Result<Vec<u8>> {
    let ground = if is_clear { format!("{ON_WHITE},") } else { String::new() };
    let filter = format!("[0:v]{ground}scale={width}:{height}:flags=bicubic,format=rgb24[o]");
    let input = Input { bytes: Some(dots.bytes), raw: Some(("rgba", dots.width, dots.height)), ..Input::whole(Path::new("")) };
    plain(&input, &filter, (width, height))
}

pub fn colours_in(path: &Path, (width, height): (usize, usize)) -> Result<Vec<u8>> {
    let filter = format!("[0:v]scale={width}:{height}:flags=area,format=rgb24[o]");
    plain(&Input { reader: Some("png_pipe"), ..Input::whole(path) }, &filter, (width, height))
}

fn plain(input: &Input, filter: &str, (width, height): (usize, usize)) -> Result<Vec<u8>> {
    let words: Vec<_> = ["-filter_complex", filter].into_iter().chain(PLAIN).chain(["pipe:1"]).collect();
    let (colours, _) = ffmpeg::take(input, &words)?;
    if colours.len() == width * height * 3 { Ok(colours) } else { Err(Error::Lacks("picture")) }
}

pub fn quick_png(colours: &[u8], (width, height): (usize, usize)) -> Result<Vec<u8>> {
    let input = Input { bytes: Some(colours), raw: Some(("rgb24", width, height)), ..Input::whole(Path::new("")) };
    Ok(ffmpeg::take(&input, &QUICK.split(' ').collect::<Vec<_>>())?.0)
}

pub fn convert_whole(picture: &Picture, to: Kind, output: &Path, progress: Progress) -> Result<Made> {
    picture.write(Take { quality: qualities(to)[0], shape: Shape::Whole }, output, progress)
}

/// How good and how large a picture is written.
#[derive(Clone, Copy)]
pub struct Take {
    pub quality: u32,
    pub shape: Shape,
}

#[derive(Clone, Copy)]
pub enum Shape {
    Whole,
    Smaller(f64),
    Cut(Cut),
}

impl Shape {
    fn filter(self) -> String {
        match self {
            Self::Whole => String::new(),
            Self::Smaller(scale) => format!(",scale=ceil(iw*{scale}):ceil(ih*{scale})"),
            // Of a picture that is too tall more goes away below: heads are above.
            Self::Cut(Cut { scaled, kept }) => {
                format!(",scale={}:{},crop={}:{}:(iw-ow)/2:(ih-oh)/3:exact=1,setsar=1", scaled.0, scaled.1, kept.0, kept.1)
            }
        }
    }
}

/// The picture that Procreate keeps beside the layers of a drawing, as a PAM file, and what is known of it.
fn drawn(file: Vec<u8>) -> Result<(Vec<u8>, Labels)> {
    let (document, source) = Procreate::open(file)?;
    let (width, height) = (document.width, document.height);
    let pixels = source.composite()?.ok_or(Error::Lacks("picture"))?.spread(width, height);
    let mut data = format!("P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n").into_bytes();
    data.extend_from_slice(pixels.as_flattened());
    Ok((data, Labels { dots_an_inch: Some(document.dpi.round() as u32), ..Labels::with(document.icc_profile) }))
}

/// A picture that was read once and can be written several times.
pub struct Picture<'a> {
    path: &'a Path,
    data: Vec<u8>,
    from: Kind,
    to: Kind,
    scene: Scene,
    labels: Labels,
    with_notes: bool,
    /// Where the pages of the file are noted.
    pages: Vec<usize>,
    /// Not a file, or one that was changed to begin with another page.
    is_only_here: bool,
    /// Where it came from, and whether it was clear, before it was straightened. Then the bytes of the file are no longer it.
    before: Option<(String, bool)>,
    /// What it was before the bend was taken out of the paper in it.
    bent: Option<(Scene, Option<Shown>)>,
    /// The height in inches, when it is known what paper it is.
    paper: Option<f64>,
    /// How it looks on a screen, where FFmpeg would not show it so.
    shown: Option<Shown>,
    /// The colours of a screen for those of a video.
    cube: Option<Vec<u8>>,
    /// The part of a video that is wanted.
    span: Option<(f64, f64)>,
    /// What layers lack that had to be put together here.
    of_layers: Vec<document::Loss>,
}

/// A picture that was read here.
struct Shown {
    pam: Vec<u8>,
    /// What is wrong with the file.
    complaint: Option<String>,
    longest: u32,
    has_table: bool,
    is_clear: bool,
    /// What became of light that a screen does not have, or of what a sensor saw.
    light: Option<&'static str>,
    /// Its colours are those of a screen now, so that its profile no longer holds.
    is_settled: bool,
}

impl Shown {
    /// Nothing if FFmpeg reads it right.
    fn of(file: &Input, data: &[u8], from: Kind) -> Result<Option<Self>> {
        if lit::is(from) {
            let (raw, complaint) = lit::read(file)?;
            return Ok(Some(Self {
                pam: colours::on_screen(&raw, None, Turn::default()),
                complaint,
                longest: raw.longest(),
                has_table: false,
                is_clear: raw.cover.is_some(),
                light: raw.is_too_bright.then_some(NOT_BRIGHT),
                is_settled: true,
            }));
        }
        if labels::lacks_its_picture(from, data) {
            return Err(Error::NoFinishedPicture);
        }
        let Some(raw) = Raw::read(from, data) else {
            let is_unknown = labels::has_tiles(from, data);
            return if is_unknown { Err(Error::Unsupported("the way this TIFF is packed".into())) } else { Ok(None) };
        };
        // Red, green and blue keep their numbers, and the profile goes along.
        let is_settled = raw.hue != Hue::Lights || raw.was_light;
        let own = if is_settled { labels::own_profile(from, data).as_deref().and_then(Profile::read) } else { None };
        let own = own.filter(|own| raw.hue != Hue::Grey || raw.was_light || !own.is_ordinary());
        Ok(Some(Self {
            pam: colours::on_screen(&raw, own.as_ref(), labels::turn(from, data)),
            complaint: raw.is_cut.then(|| CUT.to_owned()),
            longest: raw.longest(),
            has_table: raw.has_table,
            is_clear: raw.cover.is_some(),
            light: raw.is_too_bright.then_some(TOO_BRIGHT),
            is_settled,
        }))
    }
}

impl<'a> Picture<'a> {
    pub fn open(path: &'a Path, from: Kind, to: Kind) -> Result<Self> {
        if from == Kind::Raw { Self::developed(path, to) } else { Self::of_bytes(path, fs::read(path)?, (from, to), false) }
    }

    /// One that is in no file.
    pub fn in_memory(data: Vec<u8>, from: Kind, to: Kind) -> Result<Picture<'static>> {
        Picture::of_bytes(Path::new(""), data, (from, to), true)
    }

    fn developed(path: &'a Path, to: Kind) -> Result<Self> {
        let camera::Developed { pam, longest, labels, complaint, is_beside } = camera::develop(path, to == Kind::Tiff)?;
        let light = is_beside.then_some(camera::ONLY_BESIDE);
        let no_notes = || document::Loss { layer: String::new(), what: NO_NOTES.to_owned() };
        let of_layers = if labels.camera.is_none() { vec![no_notes()] } else { Vec::new() };
        let shown = Shown { pam, complaint, longest, has_table: false, is_clear: false, light, is_settled: true };
        Ok(Self {
            path,
            from: Kind::Raw,
            scene: Scene::shown(&shown, to),
            labels,
            shown: Some(shown),
            of_layers,
            ..Self::of_dots(Vec::new(), to)
        })
    }

    fn of_bytes(path: &'a Path, data: Vec<u8>, (from, to): (Kind, Kind), is_only_here: bool) -> Result<Self> {
        if from == Kind::Jxl {
            let jxl::Found { png, losses } = jxl::read(&data)?;
            let losses = losses.into_iter().map(|what| document::Loss { layer: String::new(), what: what.to_owned() });
            return Ok(Self { of_layers: losses.collect(), ..Self::of_bytes(path, png, (Kind::Png, to), true)? });
        }
        let usual = if from == Kind::Tiff { labels::as_usual_tiff(&data) } else { None };
        let mut is_only_here = is_only_here || usual.is_some();
        let mut data = usual.unwrap_or(data);
        let mut of_layers = Vec::new();
        if labels::lacks_its_picture(from, &data) {
            (data, of_layers) = photoshop::finish(&data)?;
            is_only_here = true;
        }
        let (data, labels) = if from == Kind::Procreate {
            drawn(data)?
        } else {
            let labels = Labels::read(from, &data);
            (data, labels)
        };
        let file = input(path, from, &data, is_only_here);
        let shown = Shown::of(&file, &data, from)?;
        let scene = match &shown {
            Some(shown) => Scene::shown(shown, to),
            None => Scene::of(&file, &data, from, to)?,
        };
        let pages = labels::pages(from, &data);
        let mut picture = Self {
            path,
            data,
            from,
            to,
            scene,
            labels,
            with_notes: true,
            pages,
            is_only_here,
            before: None,
            bent: None,
            paper: None,
            shown,
            cube: None,
            span: None,
            of_layers,
        };
        picture.settle()?;
        Ok(picture)
    }

    /// Leads the colours over as the profile says where that cannot go along.
    fn settle(&mut self) -> Result<()> {
        const GREYS: &str = "gray|ya8|gray16be|ya16be|rgb24|rgba";
        if self.shown.as_ref().is_some_and(|shown| shown.is_settled) {
            self.labels.profile = None;
            return Ok(());
        }
        if self.scene.motion.is_some() {
            self.dim_moving();
            return Ok(());
        }
        let own = labels::own_profile(self.from, &self.data).as_deref().and_then(Profile::read);
        let bright = labels::told_lights(self.from, &self.data).and_then(Bright::of_numbers);
        if let Some(bright) = bright.filter(|bright| bright.light != Light::Usual || own.is_none()) {
            return self.dim(bright);
        }
        let Some(own) = own.filter(|own| match own.numbers() {
            // Hardly any program looks for a profile of greys.
            1 => !own.is_ordinary(),
            3 if own.is_even() => !matches!(self.to, Kind::Tiff | Kind::Png),
            3 => !Labels::have_room_in(self.to) && !self.labels.ordinary_colours(),
            _ => false,
        }) else {
            return Ok(());
        };
        let steps = format!("{},format={}[o]", self.scene.inlet, if own.numbers() == 1 { GREYS } else { COLOURS });
        let words = ["-filter_complex", &steps, "-map", "[o]"].map(str::to_owned);
        let (pam, complaint) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let Some(raw) = Raw::from_pam(&pam).filter(|raw| raw.hue.numbers() == own.numbers()) else { return Ok(()) };
        let shown = Shown {
            pam: colours::on_screen(&raw, Some(&own), Turn::default()),
            complaint,
            longest: raw.longest(),
            has_table: self.scene.palette,
            is_clear: raw.cover.is_some(),
            light: self.scene.light,
            is_settled: true,
        };
        self.scene = Scene::shown(&shown, self.to);
        self.shown = Some(shown);
        self.labels.profile = None;
        Ok(())
    }

    /// Leads colours that a screen does not have over to those it has.
    fn dim(&mut self, bright: Bright) -> Result<()> {
        let steps = format!("{},format={COLOURS}[o]", self.scene.inlet);
        let words = ["-filter_complex", &steps, "-map", "[o]"].map(str::to_owned);
        let (pam, complaint) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let Some(mut raw) = Raw::from_pam(&pam).filter(|raw| raw.hue == Hue::Lights) else { return Ok(()) };
        bright.settle(&mut raw.dots, raw.bytes, raw.width);
        let shown = Shown {
            pam: colours::on_screen(&raw, None, Turn::default()),
            complaint,
            longest: raw.longest(),
            has_table: false,
            is_clear: raw.cover.is_some(),
            light: Some(if bright.light == Light::Usual { PALER } else { NOT_BRIGHT }),
            is_settled: true,
        };
        self.scene = Scene::shown(&shown, self.to);
        self.shown = Some(shown);
        self.labels.profile = None;
        Ok(())
    }

    /// The same for one that moves, as for a video. The cube has no room for how clear a dot is.
    fn dim_moving(&mut self) {
        let bright = labels::told_lights(self.from, &self.data).and_then(Bright::of_numbers);
        if let Some(bright) = bright.filter(|bright| bright.light != Light::Usual && !self.scene.clear && !self.is_only_here) {
            self.scene.inlet += ",format=rgb48le[seen];[seen][1:0]haldclut";
            self.scene.light = Some(NOT_BRIGHT);
            self.cube = Some(bright.cube(RELATIVE_PEAK));
        }
    }

    /// A page that was drawn as a PNG.
    pub fn drawn(data: Vec<u8>, to: Kind, dots_an_inch: u32) -> Result<Picture<'static>> {
        let (path, from) = (Path::new(""), Kind::Png);
        let scene = Scene::of(&input(path, from, &data, true), &data, from, to)?;
        let labels = Labels { dots_an_inch: Some(dots_an_inch), ..Labels::default() };
        Ok(Picture {
            path,
            data,
            from,
            to,
            scene,
            labels,
            with_notes: true,
            pages: vec![0],
            is_only_here: true,
            before: None,
            bent: None,
            paper: None,
            shown: None,
            cube: None,
            span: None,
            of_layers: Vec::new(),
        })
    }

    /// A picture whose dots are there already, in the colours of a screen, as a PAM.
    pub fn of_dots(pam: Vec<u8>, to: Kind) -> Picture<'static> {
        let longest = dots::Dots::read(&pam).map_or(0, |dots| dots.width.max(dots.height)) as u32;
        let shown = Shown { pam, complaint: None, longest, has_table: false, is_clear: false, light: None, is_settled: true };
        Picture {
            path: Path::new(""),
            data: Vec::new(),
            from: Kind::Png,
            to,
            scene: Scene::shown(&shown, to),
            labels: Labels::default(),
            with_notes: true,
            pages: vec![0],
            is_only_here: true,
            before: None,
            bent: None,
            paper: None,
            shown: Some(shown),
            cube: None,
            span: None,
            of_layers: Vec::new(),
        }
    }

    /// The pictures of a video as a moving one. `inlet` leads them there, with this cube beside the video; it leaves so many a
    /// second, or all.
    pub fn of_a_video(
        Stretch { path, span, .. }: Stretch<'a>,
        (stream, inlet, cube): (usize, String, Option<Vec<u8>>),
        (rate, longest): (Option<f64>, u32),
        to: Kind,
    ) -> Self {
        let motion = Some(Motion { stream, plays: 0, is_exact: false, is_video: true, rate });
        Picture {
            path,
            data: Vec::new(),
            from: Kind::Mp4,
            to,
            scene: Scene { inlet, longest, motion, clear: false, palette: false, light: None },
            labels: Labels::default(),
            with_notes: true,
            pages: vec![0],
            is_only_here: false,
            before: None,
            bent: None,
            paper: None,
            shown: None,
            cube,
            span,
            of_layers: Vec::new(),
        }
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    /// From here on this page counts as the picture.
    pub fn turn_page(&mut self, number: usize) -> Result<()> {
        labels::begin_with(&mut self.data, self.pages[number]);
        self.is_only_here = true;
        (self.before, self.bent, self.paper) = (None, None, None);
        self.labels = Labels::read(self.from, &self.data);
        self.shown = Shown::of(&input(self.path, self.from, &self.data, self.is_only_here), &self.data, self.from)?;
        self.scene = match &self.shown {
            Some(shown) => Scene::shown(shown, self.to),
            None => Scene::of(&self.input(), &self.data, self.from, self.to)?,
        };
        self.settle()
    }

    /// The picture as a PDF holds it, and what it lacks there.
    pub fn sheet(&self, progress: Progress) -> Result<(Sheet, Made)> {
        const DOTS: &str = "-c:v pam";
        const FINEST: u32 = 92;
        const LINES: &str = "-c:v png -pred none -compression_level 1";
        const EXACT: &str = "-c:v png -pred mixed";
        let turn = labels::turn(self.from, &self.data);
        let dots_an_inch = self.labels.dots_an_inch.map(|dots| [f64::from(dots); 2]);
        let dots_an_inch = dots_an_inch
            .or_else(|| labels::dots_an_inch(self.from, &self.data))
            .filter(|dots| !labels::is_of_a_camera(self.from, &self.data, *dots));
        let own = if self.from == Kind::Jpeg && self.before.is_none() { labels::jpeg_for_a_pdf(&self.data) } else { None };
        if let Some(own) = own {
            let complaint = ffmpeg::run::<&str>(&self.file(), &[], None, None, progress)?;
            let profile = labels::jpeg_profile(&self.data, own.colours);
            let dots = Dots { data: self.data.clone(), ..own };
            return Ok((Sheet { dots, cover: None, profile, turn, dots_an_inch }, Made { complaint, ..Made::default() }));
        }

        let is_print = self.before.is_none() && labels::has_inks_for_a_pdf(self.from, &self.data);
        if let Some(raw) = if is_print { Raw::read(self.from, &self.data) } else { None } {
            let (dots, cover) = colours::for_a_pdf(raw);
            let profile = labels::print_profile(self.from, &self.data);
            let mut losses = if self.from == Kind::Psd { vec![LAYERS.to_owned()] } else { Vec::new() };
            losses.extend(labels::lost_of_inks(self.from, &self.data, Kind::Pdf));
            return Ok((
                Sheet { dots, cover, profile, turn, dots_an_inch },
                Made { losses, of_layers: self.of_layers.clone(), complaint: self.complaint() },
            ));
        }

        let mut complaints = String::new();
        let mut take = |steps: &str, writer: &str| -> Result<Vec<u8>> {
            let steps = format!("{},{steps}[o]", self.scene.inlet);
            let mut words = vec!["-filter_complex", &steps, "-map", "[o]"];
            words.extend(writer.split_whitespace());
            words.extend(["-frames:v", "1", "-f", "image2pipe", "pipe:1"]);
            let (data, told) = ffmpeg::take(&self.input(), &words)?;
            complaints += &told;
            Ok(data)
        };
        let is_labelled = self.labels.profile.is_some();
        let packed = |take: &mut dyn FnMut(&str, &str) -> Result<Vec<u8>>, steps: &str| {
            png::for_a_pdf(&take(steps, LINES)?, is_labelled, false).map_or_else(|| paper::from_png(&take(steps, EXACT)?), Ok)
        };
        let mut kept = self.labels.clone();
        // What was packed with loss would only grow without it.
        let (dots, cover) = if !self.scene.clear && labels::is_packed_with_loss(self.from, &self.data) {
            let data = take("format=rgb24|gray", DOTS)?;
            let data = dots::Dots::read(&data).and_then(|dots| jpeg::write(dots, FINEST)).ok_or(Error::Lacks("picture"))?;
            let data = Labels { profile: None, ..kept.clone() }.write(Kind::Jpeg, &data).unwrap_or(data);
            let dots = labels::jpeg_for_a_pdf(&data).ok_or(Error::Broken)?;
            (Dots { data, ..dots }, None)
        } else if self.scene.clear {
            kept.camera = None;
            let colours = packed(&mut take, "format=rgba|rgba64le,format=rgb24|rgb48be")?;
            // One kind only: `alphaextract` cannot choose between two.
            let cover = take("format=rgba,alphaextract,format=gray", LINES)?;
            let cover = if png::shows_all(&cover) {
                None
            } else {
                Some(png::for_a_pdf(&cover, false, true).map_or_else(|| paper::from_png(&cover), Ok)?)
            };
            (colours, cover)
        } else {
            kept.camera = None;
            (packed(&mut take, "format=rgb24|gray|rgb48be|gray16be|monob|pal8")?, None)
        };
        kept.profile = kept.profile.filter(|_| dots.colours == Colours::Rgb);
        let losses = self.scene.losses(self.from, self.to, &self.data, &self.labels, &kept);
        // FFmpeg has turned the picture already.
        let dots_an_inch = dots_an_inch.map(|[across, down]| if turn.lies() { [down, across] } else { [across, down] });
        let dots_an_inch = self.paper.map(|high| [dots.height as f64 / high; 2]).or(dots_an_inch);
        let sheet = Sheet { dots, cover, profile: kept.profile, turn: Turn::default(), dots_an_inch };
        let complaint = ffmpeg::reason(&complaints).or_else(|| self.complaint());
        Ok((sheet, Made { losses, of_layers: self.of_layers.clone(), complaint }))
    }

    /// The camera's notes stay away when they would take more than `most` bytes from the picture.
    pub fn drop_notes_over(&mut self, most: u64) {
        self.with_notes = self.labels.camera.as_ref().is_none_or(|camera| camera.len() as u64 <= most);
    }

    /// Forms get no notes of where and when it was taken.
    pub fn ready_for_a_form(&mut self, dots_an_inch: Option<u32>) {
        self.with_notes = false;
        self.labels.dots_an_inch = dots_an_inch;
    }

    /// From here on only this part of it counts as the picture.
    pub fn keep(&mut self, area: Area) -> Result<()> {
        let (left, top, width, height) = area.dots(self.size()?);
        self.scene.inlet += &format!(",crop={width}:{height}:{left}:{top}:exact=1");
        Ok(())
    }

    pub fn input(&self) -> Input<'_> {
        let input = self.shown.as_ref().map_or_else(|| self.file(), |shown| on_screen(self.path, shown));
        Input { cube: self.cube.as_deref(), span: self.span, ..input }
    }

    fn file(&self) -> Input<'_> {
        input(self.path, self.from, &self.data, self.is_only_here)
    }

    /// What is wrong with the file, as far as it was found when it was opened.
    fn complaint(&self) -> Option<String> {
        let own = self.shown.as_ref().and_then(|shown| shown.complaint.clone());
        own.or_else(|| whole::is_cut(self.from, &self.data).then(|| CUT.to_owned()))
    }

    /// Where the whole picture comes from, as the first step of a filter.
    pub fn inlet(&self) -> &str {
        &self.scene.inlet
    }

    pub fn profile(&self) -> Option<&Vec<u8>> {
        self.labels.profile.as_ref()
    }

    /// Width and height as it is shown.
    pub fn size(&self) -> Result<(u32, u32)> {
        let inlet = format!("{}[o]", self.scene.inlet);
        let words = ["-filter_complex", &inlet, "-map", "[o]", "-frames:v", "1", "-f", "framecrc", "-"];
        dimensions(&ffmpeg::ask(&self.input(), &words)?)
    }

    /// Makes a sheet of paper that was photographed fill the picture, upright, and sets right what leans. Says what of it
    /// could not be done.
    pub fn straighten(&mut self) -> Result<Option<&'static str>> {
        /// Enough to tell how the text lies.
        const READ: usize = 2500;
        /// Less than this nobody sees.
        const LEAST: f64 = 0.2;
        /// So far a scan can lean. Text that leans more was meant to.
        const MOST: f64 = 15.0;
        const TRIM: f64 = 0.004;
        let (whole, was_clear) = (self.scene.inlet.clone(), self.scene.clear);
        let mut has_sheet = false;
        let (width, height) = self.size()?;
        let (width, height) = (f64::from(width), f64::from(height));
        // A sheet that is bent a little looks nearly like a straight one.
        if let Some(shape) = self.lay_flat()? {
            has_sheet = true;
            self.paper = paper(shape);
        } else if let Some(corners) = self.corners()? {
            has_sheet = true;
            let corners = corners.trimmed(TRIM);
            let (wide, high) = corners.size(width, height);
            self.take_out(corners, (wide.round(), high.round()));
            self.paper = paper(high / wide);
        }
        let read = match Reader::new() {
            Err(Error::NoReader) => None,
            reader => Some(reader?.read(&self.grey(READ)?)?),
        };
        // A few signs that look like letters are in many a photo.
        if let Some(read) = read.filter(Text::is_certain) {
            self.scene.inlet += ["", ",transpose=clock", ",hflip,vflip", ",transpose=cclock"][usize::from(read.turns % 4)];
            if read.turns % 2 == 1 {
                self.paper = self.paper.map(|high| if high == A4_LONG { A4_LONG / corners::A4 } else { A4_LONG });
            }
            if (LEAST..MOST).contains(&read.lean.abs()) {
                let (width, height) =
                    if self.paper.is_some() || self.scene.inlet != whole { self.size()? } else { (width as u32, height as u32) };
                let (width, height) = (f64::from(width), f64::from(height));
                self.take_out(Corners::leaning(read.lean, width, height), (width, height));
            }
            if !has_sheet && let Some(rows) = rows::find(&self.grey(rows::LONGEST)?) {
                self.redraw(|dots| {
                    let (level, height) = rows.draw(dots.bytes, dots.width, dots.height);
                    Some((level, dots.width, height))
                })?;
            }
        }
        let is_changed = self.bent.is_some() || self.scene.inlet != whole;
        self.before = is_changed.then_some((whole, was_clear));
        Ok(match (has_sheet, is_changed) {
            (true, _) => None,
            (false, true) => Some("the edges of the paper were not found, so only its lines of text were set level"),
            (false, false) => Some("no sheet of paper was found in it, so it lies as it did"),
        })
    }

    pub fn is_straightened(&self) -> bool {
        self.before.is_some()
    }

    /// Undoes that.
    pub fn lay_back(&mut self) {
        if let Some(bent) = self.bent.take() {
            (self.scene, self.shown) = bent;
        }
        if let Some(before) = self.before.take() {
            (self.scene.inlet, self.scene.clear) = before;
            self.paper = None;
        }
    }

    /// Of a sheet of paper in it.
    fn corners(&self) -> Result<Option<Corners>> {
        let Some((found, from, to)) = self.looked_for(corners::find, |first, room| first.around(room))? else { return Ok(None) };
        Ok(Some(Corners(found.0.map(|corner| from_near(corner, from, to)))))
    }

    /// Does so with a bent sheet of paper in it and tells its height by its width.
    fn lay_flat(&mut self) -> Result<Option<f64>> {
        let Some((found, from, to)) = self.looked_for(bent::find, |first, room| first.around(room))? else { return Ok(None) };
        let outline = found.moved(|at| from_near(at, from, to));
        let mut shape = None;
        self.redraw(|dots| {
            let flat = outline.unrolled(dots.width as f64, dots.height as f64)?;
            shape = Some(flat.shape);
            Some((flat.draw(dots.bytes, dots.width, dots.height), flat.width, flat.height))
        })?;
        Ok(shape)
    }

    /// From here on what is made of its dots, three numbers each, counts as the picture: those dots, their width and height.
    fn redraw(&mut self, make: impl FnOnce(dots::Dots) -> Option<(Vec<u8>, usize, usize)>) -> Result<()> {
        let ground = if self.scene.clear { format!(",{ON_WHITE}") } else { String::new() };
        let words =
            ["-filter_complex".to_owned(), format!("{}{ground},format=rgb24[o]", self.scene.inlet), "-map".into(), "[o]".into()];
        let (pam, complaint) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 3).ok_or(Error::Lacks("picture"))?;
        let Some((made, width, height)) = make(dots) else { return Ok(()) };
        let head = format!("P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n");
        let mut whole = head.into_bytes();
        whole.extend(made);
        let shown = Shown {
            pam: whole,
            complaint: complaint.or_else(|| self.complaint()),
            longest: width.max(height) as u32,
            has_table: false,
            is_clear: false,
            light: self.scene.light,
            is_settled: true,
        };
        let scene = std::mem::replace(&mut self.scene, Scene::shown(&shown, self.to));
        let before = (scene, self.shown.replace(shown));
        self.bent.get_or_insert(before);
        Ok(())
    }

    /// What is found in it, and the part of the picture that its places count in. Something small is looked at once more from
    /// near; `around` tells the part that holds it with some room.
    fn looked_for<T>(
        &self,
        find: impl Fn(&Small) -> Option<T>,
        around: impl Fn(&T, f64) -> (Point, Point),
    ) -> Result<Option<(T, Point, Point)>> {
        const ROOM: f64 = 0.08;
        const SMALL: f64 = 0.7;
        const WHOLE: (Point, Point) = (Point { x: 0.0, y: 0.0 }, Point { x: 1.0, y: 1.0 });
        let look = |inlet: &str| -> Result<Option<T>> {
            let (width, height, dots) = page::dots(&self.small(inlet, corners::LONGEST)?, |dot| dot).ok_or(Error::Broken)?;
            Ok(find(&Small { width, height, dots }))
        };
        let Some(first) = look(&self.scene.inlet)? else { return Ok(None) };
        let (from, to) = around(&first, ROOM);
        let (width, height) = (to.x - from.x, to.y - from.y);
        if width.max(height) > SMALL {
            return Ok(Some((first, WHOLE.0, WHOLE.1)));
        }
        let near = format!("{},crop=iw*{width}:ih*{height}:iw*{}:ih*{}:exact=1", self.scene.inlet, from.x, from.y);
        Ok(Some(look(&near)?.map_or((first, WHOLE.0, WHOLE.1), |near| (near, from, to))))
    }

    /// From here on what lies between these corners counts as the picture, in this size.
    fn take_out(&mut self, corners: Corners, (width, height): (f64, f64)) {
        let [upper_left, upper_right, lower_right, lower_left] = corners.0;
        let places = [upper_left, upper_right, lower_left, lower_right].into_iter().enumerate();
        let places: String = places.map(|(place, corner)| format!("x{place}={}*W:y{place}={}*H:", corner.x, corner.y)).collect();
        let ground = if self.scene.clear { format!(",{ON_WHITE}") } else { String::new() };
        self.scene.clear = false;
        self.scene.inlet +=
            &format!("{ground},format=gbrp,perspective={places}interpolation=cubic:sense=source,scale={width}:{height},setsar=1");
    }

    /// In shades of grey on white, its sides at most `longest`.
    pub fn grey(&self, longest: usize) -> Result<Grey> {
        page::grey(&self.small(&self.scene.inlet, longest)?).ok_or(Error::Broken)
    }

    /// On black, drawn as `width` by `height` dots whatever its own shape is.
    pub fn dots(&self, shape: Shape, width: usize, height: usize) -> Result<Vec<[u8; 3]>> {
        let ground = if self.scene.clear { format!("{},", ON_WHITE.replace("white", "black")) } else { String::new() };
        let filter = format!("{}{},{ground}scale={width}:{height},format=rgb24[o]", self.scene.inlet, shape.filter());
        let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "rawvideo", "-f", "rawvideo", "pipe:1"];
        let (dots, _) = ffmpeg::take(&self.input(), &words)?;
        let dots = dots.as_chunks::<3>().0;
        if dots.len() == width * height { Ok(dots.to_vec()) } else { Err(Error::Lacks("picture")) }
    }

    /// All dots of it, and how large it is on paper.
    pub fn dotted(&self) -> Result<super::Dotted> {
        let words = ["-filter_complex".to_owned(), format!("{},format=rgba[o]", self.scene.inlet), "-map".into(), "[o]".into()];
        let (pam, _) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))?;
        let (width, height) = (dots.width, dots.height);
        let own = self.labels.dots_an_inch.map(|dots| [f64::from(dots); 2]);
        let own = own
            .or_else(|| labels::dots_an_inch(self.from, &self.data))
            .filter(|dots| !labels::is_of_a_camera(self.from, &self.data, *dots))
            .map(|[across, down]| if labels::turn(self.from, &self.data).lies() { [down, across] } else { [across, down] });
        let own = self.paper.map(|high| [height as f64 / high; 2]).or(own);
        Ok(super::Dotted { width, height, bytes: dots.bytes.to_vec(), size: paper::size([width, height], own) })
    }

    /// Its width and single dots of it with how much of each can be seen, at most `longest` along a side.
    pub fn sample(&self, longest: usize) -> Result<(usize, Vec<[u8; 4]>)> {
        let size = format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease:flags=neighbor");
        let words =
            ["-filter_complex".to_owned(), format!("{},{size},format=rgba[o]", self.scene.inlet), "-map".into(), "[o]".into()];
        let (pam, _) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let dots = dots::Dots::read(&pam).filter(|dots| dots.depth == 4).ok_or(Error::Lacks("picture"))?;
        Ok((dots.width, dots.bytes.as_chunks::<4>().0.to_vec()))
    }

    /// A BMP of it on white, its sides at most `longest`.
    fn small(&self, inlet: &str, longest: usize) -> Result<Vec<u8>> {
        const WRITER: &str = "-map [o] -frames:v 1 -c:v bmp -f image2pipe pipe:1";
        let ground = if self.scene.clear { format!("{ON_WHITE},") } else { String::new() };
        let size = format!("scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease");
        let filter = format!("{inlet},{ground}{size},format=bgr24[o]");
        let words: Vec<_> = ["-filter_complex", &filter].into_iter().chain(WRITER.split(' ')).collect();
        Ok(ffmpeg::take(&self.input(), &words)?.0)
    }

    /// Its dots after these filters, and what FFmpeg complained about.
    fn pam(&self, filters: &[String], progress: Progress) -> Result<(Vec<u8>, Option<String>)> {
        self.taken(filters, "-frames:v 1 -c:v pam -f image2pipe pipe:1", progress)
    }

    /// What this writer makes of it, held in memory.
    fn taken(&self, filters: &[String], writer: &str, progress: Progress) -> Result<(Vec<u8>, Option<String>)> {
        let words: Vec<_> = filters.iter().map(String::as_str).chain(writer.split(' ')).collect();
        let (mut taken, mut is_short) = (Vec::new(), false);
        let complaint = ffmpeg::stream(&self.input(), &words, &mut |part| {
            if taken.try_reserve(part.len()).is_err() {
                is_short = true;
                return ControlFlow::Break(());
            }
            taken.extend_from_slice(part);
            progress(0.0)
        });
        if is_short { Err(Error::NoMemory) } else { Ok((taken, complaint?)) }
    }

    /// All of it in the middle of a canvas of this size, four parts for each dot, as a PAM, and what it lacks there. What can
    /// be seen through stays so, or is white between black bars.
    pub fn laid(&self, (width, height): (u32, u32), stays_clear: bool) -> Result<(Vec<u8>, Made)> {
        let is_white = self.scene.clear && !stays_clear;
        let (ground, bars) = (if is_white { ON_WHITE } else { "format=rgba" }, if stays_clear { "black@0" } else { "black" });
        let steps = format!(
            "{},{ground},scale={width}:{height}:force_original_aspect_ratio=decrease,format=rgba,\
             pad={width}:{height}:-1:-1:color={bars}[o]",
            self.scene.inlet
        );
        let words = ["-filter_complex", &steps, "-map", "[o]"].map(str::to_owned);
        let (pam, complaint) = self.pam(&words, &|_| ControlFlow::Continue(()))?;
        let mut losses = self.scene.losses(self.from, Kind::Bmp, &self.data, &self.labels, &Labels::default());
        losses.retain(|loss| is_white || loss != WHITE);
        Ok((pam, Made { losses, of_layers: self.of_layers.clone(), complaint: complaint.or_else(|| self.complaint()) }))
    }

    /// All of it, drawn as large as this whatever its own shape is, four parts for each dot, as a PAM.
    pub fn stretched(&self, (width, height): (u32, u32)) -> Result<Vec<u8>> {
        let steps = format!("{},scale={width}:{height}:flags=lanczos,format=rgba[o]", self.scene.inlet);
        let words = ["-filter_complex", &steps, "-map", "[o]"].map(str::to_owned);
        Ok(self.pam(&words, &|_| ControlFlow::Continue(()))?.0)
    }

    /// Whether some of its dots are not as they were drawn already.
    pub fn is_packed_with_loss(&self) -> bool {
        labels::is_packed_with_loss(self.from, &self.data)
    }

    /// From here on its dots may change a little, for a moving picture that would be large without it.
    pub fn may_lose(&mut self) {
        if let Some(motion) = &mut self.scene.motion {
            motion.is_exact = false;
        }
    }

    pub fn moves(&self) -> bool {
        self.scene.motion.is_some()
    }

    pub fn write(&self, take: Take, output: &Path, progress: Progress) -> Result<Made> {
        let mut words = self.scene.filters(self.to, take);
        let motion = self.scene.motion.as_ref();
        let writer = writer(self.to, motion, take.quality, self.scene.longest).ok_or(Error::Broken)?;
        let mut ended = None;
        let complaint = match self.to {
            Kind::Png if let Some(motion) = motion => {
                let mut times = ffmpeg::times(&self.input(), motion.stream)?;
                if let (Some(rate), Some((begin, length))) = (motion.rate, times.last().copied()) {
                    let count = ((begin + length) * rate).round().max(1.0) as usize;
                    times = (0..=count).map(|number| (number as f64 / rate, 1.0 / rate)).collect();
                }
                let go_on = |done: usize| progress((done as f32 / times.len().max(1) as f32).min(1.0));
                apng::write(&self.input(), &words, &times, motion.plays, output, &go_on)?
            }
            Kind::Jpeg => {
                let (pam, complaint) = self.pam(&words, progress)?;
                let dots = dots::Dots::read(&pam).ok_or(Error::Lacks("picture"))?;
                fs::write(output, jpeg::write(dots, take.quality).ok_or(Error::Lacks("picture"))?)?;
                complaint
            }
            Kind::Png => {
                /// One that cannot be packed here, for it is too large, is left to FFmpeg.
                const OTHER: &str = "-frames:v 1 -c:v png -pred mixed -compression_level 6 -f image2pipe pipe:1";
                let (mut png, mut complaint) = self.taken(&words, &writer, progress)?;
                let most = Some(take.quality).filter(|&colours| colours != ALL_COLOURS).map(|colours| colours as usize);
                if let Some(packed) = png::pack(&png, self.labels.profile.is_some(), most) {
                    png = packed;
                } else {
                    (png, complaint) = self.taken(&words, OTHER, progress)?;
                }
                fs::write(output, png)?;
                complaint
            }
            Kind::Gif => {
                /// For one more than were counted.
                const USUAL: u32 = 10;
                let times = match motion {
                    Some(motion) => gif::schedule(&ffmpeg::times(&self.input(), motion.stream)?),
                    None => vec![Some(0)],
                };
                let shown = |number| times.get(number).copied().unwrap_or(Some(USUAL));
                let loss = Loss { unseen: take.quality as u8, is_tight: matches!(take.shape, Shape::Smaller(_)) };
                let plays = motion.map_or(0, |motion| motion.plays);
                gif::write(&self.input(), &words, shown, (loss, plays), output, |_, _| progress(0.0))?
            }
            Kind::WebP if motion.is_none() => {
                let (pam, complaint) = self.pam(&words, progress)?;
                let dots = dots::Dots::read(&pam).ok_or(Error::Lacks("picture"))?;
                let values = halves::of(dots).for_a_webp(dots);
                let raw = Some((if dots.depth == 4 { "yuva420p" } else { "yuv420p" }, dots.width, dots.height));
                let words: Vec<_> = writer.split_whitespace().collect();
                let input = Input { bytes: Some(&values), raw, ..Input::whole(self.path) };
                ffmpeg::run(&input, &words, Some(output), None, progress)?;
                complaint
            }
            _ => {
                words.extend(writer.split_whitespace().map(str::to_owned));
                let complaint = ffmpeg::run(&self.input(), &words, Some(output), None, progress)?;
                // FFmpeg gives the last picture of a WebP as much time as the others have on average.
                if let Some(motion) = motion.filter(|motion| self.to == Kind::WebP && motion.rate.is_none()) {
                    let end = ffmpeg::times(&self.input(), motion.stream)?.last().map_or(0.0, |(begin, length)| begin + length);
                    let mut made = fs::read(output)?;
                    labels::end_webp_at(&mut made, (end * 1000.0).round() as usize);
                    ended = Some(made);
                }
                complaint
            }
        };

        let camera = self.labels.camera.clone().filter(|_| self.with_notes);
        let dots_an_inch = self.labels.dots_an_inch.or_else(|| labels::even_dots_an_inch(self.from, &self.data));
        let labels = Labels { camera, dots_an_inch, ..self.labels.clone() };
        let is_changed = ended.is_some();
        let mut made = ended.map_or_else(|| fs::read(output), Ok)?;
        let labelled = labels.write(self.to, &made);
        if is_changed || labelled.is_some() {
            made = labelled.unwrap_or(made);
            fs::write(output, &made)?;
        }
        let mut losses = self.scene.losses(self.from, self.to, &self.data, &self.labels, &Labels::read(self.to, &made));
        if self.to == Kind::Png && take.quality != ALL_COLOURS {
            losses.push(format!("it has at most {} colours now", take.quality));
        }
        Ok(Made { losses, of_layers: self.of_layers.clone(), complaint: complaint.or_else(|| self.complaint()) })
    }
}

fn on_screen<'a>(path: &'a Path, shown: &'a Shown) -> Input<'a> {
    Input { reader: Some(PAM), bytes: Some(&shown.pam), ..Input::whole(path) }
}

/// A picture that is in no file.
pub fn in_memory(data: &[u8], kind: Kind) -> Input<'_> {
    input(Path::new(""), kind, data, true)
}

fn input<'a>(path: &'a Path, from: Kind, data: &'a [u8], is_only_here: bool) -> Input<'a> {
    let bytes = (from == Kind::Procreate || is_only_here).then_some(data);
    Input { reader: reader(from, data), bytes, ..Input::whole(path) }
}

/// A JPEG in memory in shades of grey, its sides at most `longest`.
pub fn grey_in(jpeg: &[u8], longest: usize) -> Result<Grey> {
    let filter =
        format!("[0:v]scale='min({longest},iw)':'min({longest},ih)':force_original_aspect_ratio=decrease,format=bgr24[o]");
    let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-c:v", "bmp", "-f", "image2pipe", "pipe:1"];
    page::grey(&ffmpeg::take(&in_memory(jpeg, Kind::Jpeg), &words)?.0).ok_or(Error::Broken)
}

/// The height in inches of an A4 whose height by width is this.
fn paper(shape: f64) -> Option<f64> {
    let is = |other: f64| (shape / other - 1.0).abs() < 1e-6;
    is(corners::A4).then_some(A4_LONG).or(is(1.0 / corners::A4).then_some(A4_LONG / corners::A4))
}

/// Out of the part of a picture that begins and ends there.
fn from_near(at: Point, from: Point, to: Point) -> Point {
    Point { x: from.x + at.x * (to.x - from.x), y: from.y + at.y * (to.y - from.y) }
}

/// Width and height out of what the writer `framecrc` tells.
pub fn dimensions(told: &str) -> Result<(u32, u32)> {
    let size = told.lines().find_map(|line| line.strip_prefix("#dimensions 0: ")?.trim().split_once('x'));
    let size = size.and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
    size.filter(|&(width, height)| width > 0 && height > 0).ok_or(Error::Lacks("picture"))
}

/// How a picture moves.
struct Motion {
    /// The one that moves among the streams of the file.
    stream: usize,
    /// How often, 0 for forever.
    plays: u32,
    /// Whether every dot is as it was drawn.
    is_exact: bool,
    is_video: bool,
    /// How many come every second, where that is not what the file tells.
    rate: Option<f64>,
}

/// What a picture holds, as far as it decides how it is converted.
struct Scene {
    /// Where the whole picture comes from, as the first step of a filter.
    inlet: String,
    longest: u32,
    /// None where it stands still.
    motion: Option<Motion>,
    /// Some place in it can be seen through.
    clear: bool,
    palette: bool,
    /// What became of light that a screen does not have.
    light: Option<&'static str>,
}

impl Scene {
    /// Of a picture that was read here, all is known.
    fn shown(shown: &Shown, to: Kind) -> Self {
        Self {
            inlet: "[0:0]null".into(),
            longest: shown.longest,
            motion: None,
            clear: shown.is_clear && shows_what_is_under(to),
            palette: shown.has_table,
            light: shown.light,
        }
    }

    fn of(input: &Input, data: &[u8], from: Kind, to: Kind) -> Result<Self> {
        let source = ffmpeg::probe(input)?;
        let moves = labels::moves(from, data) && moves_in(to);
        // An AVIF that moves has its first picture beside them, too.
        let longest_of = |stream: &&Stream| if moves { (stream.count(), stream.width) } else { (0, stream.width) };
        let is_first =
            |stream: &Stream, other: &Stream| if stream.index < other.index { Ordering::Greater } else { Ordering::Less };
        let largest = source.videos().max_by(|a, b| longest_of(a).cmp(&longest_of(b)).then(is_first(a, b)));
        let largest = largest.ok_or(Error::Lacks("picture"))?;
        let mut streams = source.videos().filter(|stream| !moves || stream.count() == largest.count());
        let inlet = match (source.grid(), streams.next(), streams.next(), streams.next()) {
            (Some(grid), ..) => format!("[0:g:{grid}]null"),
            // A second picture in shades of grey tells how much of the first can be seen through.
            (None, Some(colours), Some(alpha), None) if labels::has_alpha_beside(from, data) => {
                format!("[0:{}][0:{}]alphamerge", colours.index, alpha.index)
            }
            _ => format!("[0:{}]null", largest.index),
        };
        let may_be_clear = inlet.contains("alphamerge") || has_alpha(largest);
        let clear = may_be_clear && shows_what_is_under(to) && lets_through(input, &inlet)?;
        let longest = source.grid().map_or(largest.width.max(largest.height), |_| u32::MAX);
        Ok(Self {
            inlet,
            longest,
            motion: moves.then(|| Motion {
                stream: largest.index,
                plays: labels::plays(from, data),
                is_exact: matches!(from, Kind::Gif | Kind::Png),
                is_video: false,
                rate: None,
            }),
            clear,
            palette: largest.pix_fmt == "pal8" || from == Kind::Gif,
            light: None,
        })
    }

    fn filters(&self, to: Kind, take: Take) -> Vec<String> {
        const CLEAR_APART: &str = "format=yuva444p,split[a][b];[a]format=yuv444p[o0];[b]alphaextract[o1]";
        const DOTS: &str = "format=rgb24|gray";
        let steps = match to {
            Kind::Jpeg if self.clear => format!("{ON_WHITE},{DOTS}[o0]"),
            Kind::Jpeg => format!("{DOTS}[o0]"),
            Kind::WebP if self.motion.is_none() => "format=rgb24|rgba[o0]".into(),
            Kind::WebP if self.motion.as_ref().is_some_and(|motion| motion.is_exact) => "format=bgra[o0]".into(),
            Kind::Png if self.motion.is_some() => "format=rgba[o0]".into(),
            Kind::Bmp if self.clear => format!("{ON_WHITE},format=bgr24[o0]"),
            Kind::Bmp => "format=bgr24[o0]".into(),
            Kind::Tiff => "format=rgb24|rgba|gray|rgb48le|rgba64le|gray16le|pal8|monob[o0]".into(),
            Kind::Avif if self.clear => CLEAR_APART.into(),
            // The colours of a video come in quarters already.
            Kind::Avif if self.is_a_video() => "format=yuv420p[o0]".into(),
            Kind::Avif => "format=yuv444p|yuv420p|gray[o0]".into(),
            Kind::Gif => "format=rgba[o0]".into(),
            Kind::Ico => self.icon(),
            _ => "null[o0]".into(),
        };
        let outlets = steps.matches("[o").count();
        let mut words = vec!["-filter_complex".into(), format!("{}{},{steps}", self.inlet, take.shape.filter())];
        words.extend((0..outlets).flat_map(|place| ["-map".into(), format!("[o{place}]")]));
        words
    }

    fn is_a_video(&self) -> bool {
        self.motion.as_ref().is_some_and(|motion| motion.is_video)
    }

    /// The sizes Windows asks for, each on its own square.
    fn icon(&self) -> String {
        let mut sizes: Vec<_> = [self.longest.min(ICON), 48, 32, 16].into_iter().filter(|&size| size <= self.longest).collect();
        sizes.dedup();
        let places = |letter| (0..sizes.len()).map(move |place| format!("[{letter}{place}]")).collect::<String>();
        let square = |(place, size): (usize, &u32)| {
            let whole = format!("scale={size}:{size}:force_original_aspect_ratio=decrease");
            format!(";[s{place}]{whole},pad={size}:{size}:-1:-1:color=black@0[o{place}]")
        };
        format!("format=rgba,split={}{}{}", sizes.len(), places('s'), sizes.iter().enumerate().map(square).collect::<String>())
    }

    fn losses(&self, from: Kind, to: Kind, data: &[u8], before: &Labels, after: &Labels) -> Vec<String> {
        let facts = [
            (matches!(from, Kind::Psd | Kind::Procreate), LAYERS),
            (labels::moves(from, data) && !moves_in(to), "only the first picture of the animation is there"),
            (to != Kind::Pdf && labels::pages(from, data).len() > 1, "only the first page is there"),
            (self.clear && matches!(to, Kind::Jpeg | Kind::Bmp), WHITE),
            (to == Kind::Gif && !self.palette, "a GIF has at most 256 colours"),
            (to == Kind::Ico && self.longest > ICON, "an icon is at most 256 dots across"),
            (labels::is_for_print(from, data), "print colours (CMYK) became screen colours"),
            (after.profile != before.profile && !before.ordinary_colours(), PALER),
            (after.camera != before.camera, NO_NOTES),
        ];
        let facts = facts.into_iter().filter(|(lost, _)| *lost).map(|(_, what)| what);
        let facts = facts.chain(self.light).map(str::to_owned);
        facts.chain(labels::lost_of_inks(from, data, to)).collect()
    }
}

/// Whether pictures of this kind can move.
pub fn moves_in(kind: Kind) -> bool {
    matches!(kind, Kind::Gif | Kind::WebP | Kind::Png | Kind::Avif)
}

const ON_WHITE: &str = "format=rgba,split[a][b];[a]drawbox=c=white@1:t=fill:replace=1[w];[w][b]overlay=format=auto";
const ICON: u32 = 256;
const WHITE: &str = "see-through places became white";
const LAYERS: &str = "its layers became one picture";
/// In inches.
const A4_LONG: f64 = 297.0 / 25.4;

fn has_alpha(stream: &Stream) -> bool {
    let format = stream.pix_fmt.as_str();
    ["yuva", "gbrap", "ya", "pal8"].iter().any(|start| format.starts_with(start))
        || ["rgba", "bgra", "argb", "abgr"].iter().any(|name| format.contains(name))
}

/// Whether see-through places need care in this kind.
fn shows_what_is_under(to: Kind) -> bool {
    matches!(to, Kind::Jpeg | Kind::Bmp | Kind::Avif | Kind::Pdf)
}

/// Whether some place really can be seen through; most pictures that could have such places have none.
fn lets_through(input: &Input, inlet: &str) -> Result<bool> {
    let measure = format!("{inlet},format=rgba,alphaextract,signalstats,metadata=print:key=lavfi.signalstats.YMIN:file=-[o]");
    let words = ["-filter_complex", &measure, "-map", "[o]", "-frames:v", "1", "-f", "null", "-"];
    let told = ffmpeg::ask(input, &words)?;
    let lowest = told.lines().find_map(|line| line.strip_prefix("lavfi.signalstats.YMIN=")?.trim().parse::<f32>().ok());
    Ok(lowest.is_none_or(|lowest| lowest < 255.0))
}
