//! The steps that lead the pictures of a video over to a screen: whole, with square dots, in the colours that were meant. For
//! another video less has to change.

use crate::error::Result;
use crate::kind::Kind;

use super::bright::{Bright, Light};
use super::ffmpeg::{self, Input, Source, Stream, Stretch};

/// Lines of two moments that lie in one picture, as television sent them, become the picture of one.
const WHOLE: &str = "bwdif=mode=send_frame:deint=interlaced,";
/// Before that, lines of one moment that came in two pictures go together again, as in a film that was sent so. Then only
/// pictures whose lines do not fit count as woven. For these layouts of dots; others would lose some of their shades.
const MATCHED: &str = "fieldmatch=combmatch=full,";
const MATCHING: [&str; 5] = ["yuv420p", "yuv422p", "yuv444p", "yuv411p", "yuv410p"];
/// Finds out which lines come first in a video that does not say that it is made so.
const FIRST_LINES: &str = "idet,";

#[derive(Clone)]
pub struct Screen {
    bright: Option<Bright>,
    /// What makes whole pictures of the lines, with a comma at its end.
    whole: String,
    /// What leads to square dots and to numbers that can be read rightly.
    square: String,
    stream: usize,
    is_drawn: bool,
}

impl Screen {
    pub fn of(stream: &Stream) -> Self {
        /// Videos of these sizes come from the time after BT.709.
        const LARGE: [u32; 2] = [1280, 577];
        let bright = Bright::of(stream);
        let can_match = MATCHING.contains(&stream.pix_fmt.as_str());
        let whole: &[&str] = match (stream.is_drawn(), can_match, stream.is_woven()) {
            (true, ..) => &[],
            (_, false, _) => &[WHOLE],
            (_, _, true) => &[MATCHED, WHOLE],
            _ => &[FIRST_LINES, MATCHED, WHOLE],
        };
        // Where a dot is not square the video grows, so that nothing of it goes.
        let square = "scale=w='if(gt(sar,1),round(iw*sar),iw)':h='if(lt(sar,1),round(ih/sar),ih)'";
        let mixed = match (stream.is_unmarked(), bright) {
            (true, Some(_)) => ":in_color_matrix=bt2020",
            (true, None) if stream.width >= LARGE[0] || stream.height >= LARGE[1] => ":in_color_matrix=bt709",
            _ => "",
        };
        let square = format!("{square}{mixed},setsar=1");
        Self { bright, whole: whole.concat(), square, stream: stream.index, is_drawn: stream.is_drawn() }
    }

    /// For pictures as every player of videos takes them: whole, one for each moment, with even sides and ordinary colours. How
    /// wide a dot is and which colours are meant goes along as a mark, except for light brighter than white.
    pub fn of_a_player(stream: &Stream) -> Self {
        // One for each of the two moments tells the writer of twice as many pictures, also where there are no woven ones. It
        // would then give each half of its bits.
        let whole = if stream.is_woven() { "bwdif=deint=interlaced," } else { WHOLE };
        let square = "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_owned();
        let bright = Bright::of(stream).filter(|bright| bright.light != Light::Usual);
        Self { bright, whole: whole.to_owned(), square, stream: stream.index, is_drawn: stream.is_drawn() }
    }

    /// The same with some steps before all others.
    pub fn after(&self, first: &str) -> Self {
        Self { whole: format!("{first},{}", self.whole), ..self.clone() }
    }

    /// What FFmpeg is told to take the stream through these steps and some more.
    pub fn words(&self, more: &str) -> [String; 4] {
        if self.bright.is_some() {
            ["-filter_complex".into(), format!("{}{more}[v]", self.inlet("")), "-map".into(), "[v]".into()]
        } else {
            ["-map".into(), format!("0:{}", self.stream), "-vf".into(), format!("{}{}{more}", self.whole, self.square)]
        }
    }

    /// The last steps for a video of this kind: how the colours of a drawn picture are kept in it, with a mark that tells it.
    /// Players that find no mark guess, half of them wrong, and show a shade up to 39 of 255 away. A video that comes without a
    /// mark goes on without one.
    pub fn marks(&self, to: Kind) -> String {
        // An AVI has no place for the mark, and what plays it takes the older way for granted.
        if !(self.is_drawn || self.is_bright()) || to == Kind::Avi {
            return String::new();
        }
        // A filmed video carries the curve that all of them carry, which players show as they show that of a screen.
        let curve = if self.is_drawn { "iec61966-2-1" } else { "bt709" };
        let marks = format!("setparams=colorspace=bt709:color_primaries=bt709:color_trc={curve}:range=tv");
        format!(",scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,{marks}")
    }

    pub fn is_bright(&self) -> bool {
        self.bright.is_some_and(|bright| bright.light != Light::Usual)
    }

    /// The first steps of a filter, without those for the colours.
    pub fn plain(&self) -> String {
        format!("[0:{}]{}{}", self.stream, self.whole, self.square)
    }

    /// The same for some of the pictures. `chosen`: what leaves the others out, with a comma at its end. For a glance, lines
    /// that came in two pictures stay apart: to put them together takes ten times as long as all the rest.
    pub fn some(&self, chosen: &str, is_glance: bool) -> String {
        let whole = if is_glance { self.whole.replace(MATCHED, "") } else { self.whole.clone() };
        format!("[0:{}]{whole}{chosen}{}", self.stream, self.square)
    }

    /// The first steps of a filter, some more of them before the colours. The input needs the cube beside it, if there is one.
    pub fn inlet(&self, more: &str) -> String {
        let plain = self.plain();
        if self.bright.is_some() { format!("{plain}{more},format=rgb48le[seen];[seen][1:0]haldclut") } else { plain + more }
    }

    /// The colours of a screen for those of the video, if it has more. How bright the pictures are is looked up at these
    /// seconds.
    pub fn cube(&self, stretch: Stretch, moments: &[f64]) -> Result<Option<Vec<u8>>> {
        const LONGEST: u32 = 480;
        let Some(bright) = self.bright else { return Ok(None) };
        let mut peak = 0.0_f64;
        for &moment in moments.iter().filter(|_| self.is_bright()) {
            let filter =
                format!("{},scale={LONGEST}:{LONGEST}:force_original_aspect_ratio=decrease,format=rgb48le[o]", self.plain());
            let words = ["-filter_complex", &filter, "-map", "[o]", "-frames:v", "1", "-f", "rawvideo", "pipe:1"];
            let (dots, _) = ffmpeg::take(&Input { span: Some(stretch.piece((moment, 1.0))), ..Input::of(stretch) }, &words)?;
            let number = |bytes: [u8; 2]| f64::from(u16::from_le_bytes(bytes)) / 65535.0;
            peak = peak
                .max(bright.peak(dots.as_chunks::<6>().0.iter().map(|&[a, b, c, d, e, f]| [[a, b], [c, d], [e, f]].map(number))));
        }
        Ok(Some(bright.cube(peak)))
    }

    /// The same with places all over the video.
    pub fn cube_of_all(&self, stretch: Stretch, source: &Source) -> Result<Option<Vec<u8>>> {
        const PLACES: u32 = 12;
        let seconds = stretch.span.map_or(source.seconds(), |(_, length)| Some(length)).unwrap_or(0.0);
        let moments: Vec<_> = (0..PLACES).map(|place| seconds * (f64::from(place) + 0.5) / f64::from(PLACES)).collect();
        self.cube(stretch, &moments)
    }
}
