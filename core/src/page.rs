//! Draws pages of a PDF file with the part of Windows that does it for other programs.

use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, absolute};

use serde::{Deserialize, Serialize};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::BitmapEncoder;
use windows::Storage::FileAccessMode;
use windows::Storage::Streams::{DataReader, DataWriter, FileRandomAccessStream, InMemoryRandomAccessStream};
use windows::UI::Color;
use windows::core::{HRESULT, HSTRING};

use crate::aside::{self, Aside};
use crate::error::{Error, Result};
use crate::pdf;
use crate::reader::Grey;

pub struct Paper {
    count: u32,
    hand: Hand,
}

enum Hand {
    Own(Sheets),
    Helper(Aside),
}

/// A document that is open in this process.
pub struct Sheets {
    document: PdfDocument,
    /// How much larger its pages are than those of the file.
    larger: f64,
}

/// What is wanted of a page.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Drawing {
    number: u32,
    size: Size,
    ground: bool,
    /// Quicker to write and to read, but larger.
    as_bmp: bool,
}

/// How a page is drawn.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Size {
    /// The longer side in dots.
    Longest(u32),
    DotsAnInch(u32),
    /// The longer side in dots, but no more than so many an inch.
    Within {
        longest: u32,
        dots_an_inch: u32,
    },
}

/// A drawn page, as a PNG.
pub struct Drawn {
    pub data: Vec<u8>,
    pub dots_an_inch: f64,
}

/// A painted page: red, green and blue of each dot, from the upper left one on.
pub struct Seen {
    pub width: usize,
    pub height: usize,
    pub dots: Vec<[u8; 3]>,
    pub dots_an_inch: f64,
}

impl Paper {
    pub fn open(path: &Path) -> Result<Self> {
        let open = || {
            let path: Vec<u16> = absolute(path)?.as_os_str().encode_wide().collect();
            if aside::is_wanted() {
                let helper = Aside::new()?;
                return Ok(Self { count: helper.open(path)?, hand: Hand::Helper(helper) });
            }
            let sheets = Sheets::open(&path)?;
            Ok(Self { count: sheets.count()?, hand: Hand::Own(sheets) })
        };
        open().map_err(fault)
    }

    pub fn pages(&self) -> u32 {
        self.count
    }

    /// Without `ground` it is drawn on nothing instead of on white.
    pub fn draw(&self, number: u32, size: Size, ground: bool) -> Result<Drawn> {
        self.drawn(Drawing { number, size, ground, as_bmp: false })
    }

    /// In shades of grey on white, with the dots an inch that it got.
    pub fn grey(&self, number: u32, size: Size) -> Result<(Grey, f64)> {
        let drawn = self.drawn(Drawing { number, size, ground: true, as_bmp: true })?;
        Ok((grey(&drawn.data).ok_or(Error::Broken)?, drawn.dots_an_inch))
    }

    /// In its colours on white.
    pub fn seen(&self, number: u32, size: Size) -> Result<Seen> {
        let drawn = self.drawn(Drawing { number, size, ground: true, as_bmp: true })?;
        let (width, height, dots) = dots(&drawn.data, |dot| dot).ok_or(Error::Broken)?;
        Ok(Seen { width, height, dots, dots_an_inch: drawn.dots_an_inch })
    }

    fn drawn(&self, drawing: Drawing) -> Result<Drawn> {
        let drawn = match &self.hand {
            Hand::Own(sheets) => sheets.draw(drawing),
            Hand::Helper(helper) => helper.draw(drawing),
        };
        drawn.map(|(data, dots_an_inch)| Drawn { data, dots_an_inch }).map_err(fault)
    }
}

impl Sheets {
    pub fn open(path: &[u16]) -> windows::core::Result<Self> {
        if let Some((told, larger)) = fs::read(OsString::from_wide(path)).ok().and_then(pdf::for_windows) {
            let memory = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&memory)?;
            writer.WriteBytes(&told)?;
            writer.StoreAsync()?.join()?;
            writer.DetachStream()?;
            // What Windows cannot read this way it may read as it was.
            if let Ok(document) = PdfDocument::LoadFromStreamAsync(&memory)?.join() {
                return Ok(Self { document, larger });
            }
        }
        let file = FileRandomAccessStream::OpenAsync(&HSTRING::from_wide(path), FileAccessMode::Read)?.join()?;
        PdfDocument::LoadFromStreamAsync(&file)?.join().map(|document| Self { document, larger: 1.0 })
    }

    pub fn count(&self) -> windows::core::Result<u32> {
        self.document.PageCount()
    }

    /// The picture, and how many dots an inch it has.
    pub fn draw(&self, Drawing { number, size, ground, as_bmp }: Drawing) -> windows::core::Result<(Vec<u8>, f64)> {
        /// Windows measures a page in these.
        const PARTS_OF_AN_INCH: f64 = 96.0;
        /// WebP can hold no longer picture, and FFmpeg writes no JPG of more dots.
        const LONGEST: f64 = 16_000.0;
        const MOST: f64 = 160e6;
        let page = self.document.GetPage(number)?;
        let whole = page.Size()?;
        let [width, height] = [whole.Width, whole.Height].map(|side| f64::from(side) / self.larger);
        let scale = match size {
            Size::Longest(dots) => f64::from(dots) / width.max(height),
            Size::Within { longest, dots_an_inch } => {
                (f64::from(longest) / width.max(height)).min(f64::from(dots_an_inch) / PARTS_OF_AN_INCH)
            }
            Size::DotsAnInch(dots) => {
                (f64::from(dots) / PARTS_OF_AN_INCH).min(LONGEST / width.max(height)).min((MOST / (width * height)).sqrt())
            }
        };
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(((width * scale).round() as u32).max(1))?;
        options.SetDestinationHeight(((height * scale).round() as u32).max(1))?;
        // The colours of the page, not those somebody chose for the windows of other programs.
        options.SetIsIgnoringHighContrast(true)?;
        if as_bmp {
            options.SetBitmapEncoderId(BitmapEncoder::BmpEncoderId()?)?;
        }
        if !ground {
            options.SetBackgroundColor(Color::default())?;
        }

        let drawn = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&drawn, &options)?.join()?;
        let length = drawn.Size()? as u32;
        let reader = DataReader::CreateDataReader(&drawn.GetInputStreamAt(0)?)?;
        reader.LoadAsync(length)?.join()?;
        let mut data = vec![0; length as usize];
        reader.ReadBytes(&mut data)?;
        Ok((data, scale * PARTS_OF_AN_INCH))
    }
}

pub fn grey(bmp: &[u8]) -> Option<Grey> {
    let light = |[red, green, blue]: [u8; 3]| ((u32::from(blue) * 29 + u32::from(green) * 150 + u32::from(red) * 77) >> 8) as u8;
    let (width, height, dots) = dots(bmp, light)?;
    Some(Grey { width, height, dots })
}

/// Width, height and what `of` makes of each dot of a BMP, from the upper left one on. In the file they are blue, green,
/// red and, as Windows writes it, one byte more.
pub fn dots<T>(bmp: &[u8], of: impl Fn([u8; 3]) -> T) -> Option<(usize, usize, Vec<T>)> {
    let number = |at: usize| Some(i32::from_le_bytes(bmp.get(at..at + 4)?.try_into().ok()?));
    let (start, width, height) = (number(10)? as usize, number(18)? as usize, number(22)?);
    let bytes = usize::from(*bmp.get(28)?) / 8;
    let (rows, high) = (bmp.get(start..)?, height.unsigned_abs() as usize);
    // Each row fills whole groups of four bytes.
    let length = (width * bytes).next_multiple_of(4);
    if bytes < 3 || rows.len() < length * high {
        return None;
    }
    let mut dots = Vec::with_capacity(width * high);
    for row in 0..high {
        // The lowest row comes first, unless the height is below zero.
        let row = if height > 0 { high - 1 - row } else { row };
        dots.extend(rows[row * length..][..width * bytes].chunks_exact(bytes).map(|dot| of([dot[2], dot[1], dot[0]])));
    }
    Some((width, high, dots))
}

fn fault(error: windows::core::Error) -> Error {
    const NO_MEMORY: HRESULT = HRESULT::from_win32(14);
    if error.code() == NO_MEMORY {
        return Error::NoMemory;
    }
    aside::fault(&error).unwrap_or_else(|| Error::Damaged(format!("Windows cannot draw it ({})", error.code())))
}
