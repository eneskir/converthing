//! Letters, calendars and cards of people: as something to read, as lists, and with the files that came with them.

mod calendar;
mod cards;
mod compound;
mod contacts;
mod mime;
mod moment;
mod outlook;
mod tnef;

use std::fs::{self, File};
use std::io::BufReader;
use std::ops::ControlFlow;
use std::path::Path;
use std::rc::Rc;

use crate::charset;
use crate::error::{Error, Result};
use crate::html;
use crate::kind::Kind;
use crate::media::Progress;
use crate::parts;
use crate::place;
use crate::writing::{self, Block, Document, Item, Picture, Piece, Source, Style, Table, What};
use moment::Moment;
pub use tnef::MARK as WINMAIL;

const FILES: &str = "files attached to the e-mails are not in it";
const NO_PLACE: &str = "columns that have no place in such a file are not in it";
const MONTH_FIRST: &str = "dates such as 3/4 were read with the month first";

/// The label of a card, such as `Mobile`, or of a letter, such as `From`.
type Told<'a> = (&'a str, String);

#[derive(Debug, Default)]
pub struct Letter {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub copies: String,
    pub date: String,
    pub body: Body,
    pub files: Vec<Attached>,
    pub losses: Vec<String>,
}

#[derive(Debug, Default)]
pub enum Body {
    #[default]
    Nothing,
    Plain(String),
    /// A web page.
    Page(String),
    /// Rich text that no page was made into.
    Rich(Box<Document>),
}

/// A file that goes with a letter.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attached {
    pub name: String,
    /// By these the page of the letter shows it.
    pub id: String,
    pub address: String,
    /// Whether it is a picture in the text, and no file of its own.
    pub is_shown: bool,
    pub bytes: Vec<u8>,
}

impl Body {
    /// How much a way to write the same text can say.
    fn weight(&self) -> u8 {
        match self {
            Self::Nothing => 0,
            Self::Plain(_) => 1,
            Self::Page(_) | Self::Rich(_) => 2,
        }
    }

    /// Sets another part of the text behind.
    fn join(&mut self, more: Self) {
        *self = match (std::mem::take(self), more) {
            (Self::Nothing, more) => more,
            (own, Self::Nothing) => own,
            (Self::Plain(own), Self::Plain(more)) => Self::Plain(format!("{}\n\n{more}", own.trim_end())),
            (own, more) => Self::Page(own.page() + &more.page()),
        };
    }

    fn page(self) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::Plain(text) => format!("<div style=\"white-space: pre-wrap\">{}</div>", escaped(text.trim_end())),
            Self::Page(page) => page,
            Self::Rich(document) => writing::web::whole(&document, ""),
        }
    }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A name for a file that has none.
fn usual_name(kind: &str) -> String {
    let (family, own) = kind.split_once('/').unwrap_or(("", ""));
    let ending = match own {
        "jpeg" | "pjpeg" => "jpg",
        "svg+xml" => "svg",
        "plain" => "txt",
        "calendar" => "ics",
        "vcard" | "x-vcard" => "vcf",
        "rfc822" => "eml",
        "x-icon" | "vnd.microsoft.icon" => "ico",
        "mpeg" if family == "audio" => "mp3",
        own if (1..=5).contains(&own.len()) && own.bytes().all(|sign| sign.is_ascii_alphanumeric()) => own,
        _ => "bin",
    };
    let name = match family {
        "image" => "picture",
        "text" => "text",
        _ if ending == "eml" => "letter",
        _ => "file",
    };
    format!("{name}.{ending}")
}

pub fn is(kind: Kind) -> bool {
    is_mail(kind) || matches!(kind, Kind::Ics | Kind::Vcf)
}

fn is_mail(kind: Kind) -> bool {
    is_one(kind) || kind == Kind::Mbox
}

/// A single letter.
pub fn is_one(kind: Kind) -> bool {
    matches!(kind, Kind::Eml | Kind::Msg | Kind::Winmail)
}

fn is_list(kind: Kind) -> bool {
    matches!(kind, Kind::Csv | Kind::Tsv | Kind::Xlsx | Kind::Ods)
}

/// Whether what is in it can go into a folder: the files of a letter, or the letters of a box.
pub fn can_unpack(from: Kind) -> bool {
    is_mail(from)
}

/// Whether this very file has files in it.
pub fn has_files(input: &Path, from: Kind) -> bool {
    let mut has = from == Kind::Mbox;
    if is_one(from) {
        // One that cannot be read says so when it is converted.
        let _ = each_letter(input, from, &|_| ControlFlow::Continue(()), |_, letter| {
            has = !letter.files.is_empty();
            Ok(())
        });
    }
    has
}

/// What a text is, by its first lines.
pub fn kind_of(start: &str) -> Option<Kind> {
    let start = start.trim_start_matches('\u{FEFF}').trim_start();
    let begins = |mark: &str| start.get(..mark.len()).is_some_and(|here| here.eq_ignore_ascii_case(mark));
    match () {
        () if begins("BEGIN:VCALENDAR") => Some(Kind::Ics),
        () if begins("BEGIN:VCARD") => Some(Kind::Vcf),
        () if start.starts_with("From ") && start.split_once('\n').is_some_and(|(_, rest)| mime::is_letter(rest)) => {
            Some(Kind::Mbox)
        }
        () if mime::is_letter(mime::without_count(start)) => Some(Kind::Eml),
        () => None,
    }
}

/// Whether the entries of a file can be the rows of a table.
pub fn can_be_lists(from: Kind) -> bool {
    matches!(from, Kind::Mbox | Kind::Ics | Kind::Vcf)
}

/// What becomes a file of this family at once.
pub fn can(from: Kind, to: Kind) -> bool {
    matches!(from, Kind::Msg | Kind::Winmail) && to == Kind::Eml || is_list(from) && matches!(to, Kind::Ics | Kind::Vcf)
}

pub fn convert(input: &Path, (from, to): (Kind, Kind), output: &Path) -> Result<Vec<String>> {
    if is_one(from) {
        let mut losses = Vec::new();
        each_letter(input, from, &|_| ControlFlow::Continue(()), |_, mut letter| {
            losses = std::mem::take(&mut letter.losses);
            Ok(fs::write(output, write(&letter))?)
        })?;
        return Ok(losses);
    }
    let (lists, mut losses) = crate::tables::lists_of(input, from)?;
    let mut lose = |what: &str| {
        if !losses.iter().any(|known| known == what) {
            losses.push(what.to_owned());
        }
    };
    let (mut out, mut lacks) = (String::new(), true);
    for list in &lists {
        let (text, are_all_known, has_days) = match to {
            Kind::Vcf => {
                let Some(names) = contacts::columns_of(&list.columns) else { continue };
                let has_days = names.iter().any(|name| name.as_deref() == Some("Birthday"));
                (contacts::write(&names, &list.rows), names.iter().all(Option::is_some), has_days)
            }
            _ => {
                let Some(names) = calendar::columns_of(&list.columns) else { continue };
                (calendar::write(&names, &list.rows), names.iter().all(Option::is_some), true)
            }
        };
        if !are_all_known {
            lose(NO_PLACE);
        }
        if has_days && list.rows.iter().flatten().any(Value::is_doubtful) {
            lose(MONTH_FIRST);
        }
        lacks = false;
        // Several lists are one calendar.
        out = if to == Kind::Ics && !out.is_empty() { joined_calendars(&out, &text) } else { out + &text };
    }
    if lacks {
        return Err(Error::Lacks(if to == Kind::Vcf { "name and address" } else { "day" }));
    }
    fs::write(output, out)?;
    Ok(losses)
}

fn joined_calendars(first: &str, second: &str) -> String {
    const END: &str = "END:VCALENDAR\r\n";
    let entries = second.find("BEGIN:VEVENT").into_iter().chain(second.find("BEGIN:VTODO")).min();
    first.trim_end_matches(END).to_owned() + entries.map_or(END, |at| &second[at..])
}

/// Whether the columns of a list say that it is one of days, or one of people.
pub fn suits(input: &Path, from: Kind, to: Kind) -> bool {
    crate::tables::names_of(input, from).is_ok_and(|lists| {
        lists.iter().any(|names| {
            if to == Kind::Vcf { contacts::columns_of(names).is_some() } else { calendar::columns_of(names).is_some() }
        })
    })
}

/// Rows with a name for each column.
#[derive(Clone, Debug, PartialEq)]
pub struct List {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    Nothing,
    Words(String),
    /// As spreadsheets count: days since the end of 1899, with a part of a day where there is a time.
    Day(f64),
    /// A part of a day.
    Time(f64),
}

impl Value {
    fn words(text: &str) -> Self {
        if text.is_empty() { Self::Nothing } else { Self::Words(text.to_owned()) }
    }

    pub fn text(&self) -> String {
        match self {
            Self::Nothing => String::new(),
            Self::Words(text) => text.trim().to_owned(),
            Self::Day(day) => Moment::of_sheets(*day).map(Moment::iso).unwrap_or_default(),
            Self::Time(time) => Moment::of_sheets(*time).map(|time| Moment { is_day: false, ..time }.clock()).unwrap_or_default(),
        }
    }

    /// The three numbers of a day, as they stand in it, and the sign between them.
    fn numbers(&self) -> Option<([i64; 3], char, &str)> {
        let Self::Words(text) = self else { return None };
        let (day, rest) = text.trim().split_once([' ', 'T']).unwrap_or((text.trim(), ""));
        let sign = day.chars().find(|sign| !sign.is_ascii_digit()).filter(|sign| "-/.".contains(*sign))?;
        let mut parts = day.trim_end_matches('.').split(sign).map(|part| part.parse::<i64>().ok());
        let all = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some((all, sign, rest.trim()))
    }

    /// Whether it is a day that people of two countries read as two days.
    fn is_doubtful(&self) -> bool {
        self.numbers().is_some_and(|([first, second, _], sign, _)| sign == '/' && first <= 12 && second <= 12 && first != second)
    }

    fn moment(&self) -> Option<Moment> {
        if let Self::Day(day) = self {
            return Moment::of_sheets(*day);
        }
        let Some(([first, second, third], sign, time)) = self.numbers() else {
            let Self::Words(text) = self else { return None };
            return Moment::of_packed(text).map(|(moment, _)| moment);
        };
        let long = |year: i64| if year < 100 { year + if year < 70 { 2000 } else { 1900 } } else { year };
        let (year, month, day) = match () {
            () if first > 31 => (first, second, third),
            // With points the day comes first everywhere, and with strokes mostly the month.
            () if sign == '/' && first <= 12 => (long(third), first, second),
            () => (long(third), second, first),
        };
        let (moment, _) = Moment::of_packed(&format!("{year:04}{month:02}{day:02}"))?;
        Some(clock(time).map_or(moment, |time| moment.at(time)))
    }

    fn seconds_of_day(&self) -> Option<i64> {
        match self {
            Self::Nothing => None,
            Self::Time(time) | Self::Day(time) => Some((time.rem_euclid(1.0) * 86_400.0).round() as i64),
            Self::Words(text) => clock(text.trim()),
        }
    }
}

/// `14:30`, `14.30`, `2:30:00 PM`, in seconds since midnight.
fn clock(text: &str) -> Option<i64> {
    let small = text.to_lowercase().replace('.', ":");
    let (digits, half) = match small.find(|sign: char| !sign.is_ascii_digit() && sign != ':') {
        Some(at) => (small[..at].trim_end_matches(':'), small[at..].trim()),
        None => (small.trim_end_matches(':'), ""),
    };
    let mut parts = digits.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute) = (parts.next()??, parts.next().unwrap_or(Some(0))?);
    let second = parts.next().flatten().unwrap_or(0);
    let hour = match half {
        "pm" | "p:m:" | "p:m" => hour % 12 + 12,
        "am" | "a:m:" | "a:m" => hour % 12,
        _ if digits.contains(':') => hour,
        _ => return None,
    };
    ((0..24).contains(&hour) && (0..60).contains(&minute) && (0..60).contains(&second))
        .then_some(hour * 3600 + minute * 60 + second)
}

impl List {
    /// Without the columns that no row has a value in, apart from the first ones.
    fn of_used(name: &str, columns: &[&str], kept: usize, rows: Vec<Vec<Value>>) -> Self {
        let is_used = |at: usize| at < kept || rows.iter().any(|row| row.get(at).is_some_and(|value| *value != Value::Nothing));
        let used: Vec<usize> = (0..columns.len()).filter(|&at| is_used(at)).collect();
        let row = |mut row: Vec<Value>| used.iter().map(|&at| row.get_mut(at).map(std::mem::take).unwrap_or_default()).collect();
        Self {
            name: name.to_owned(),
            columns: used.iter().map(|&at| columns[at].to_owned()).collect(),
            rows: rows.into_iter().map(row).collect(),
        }
    }
}

/// Names that only differ in their capitals, in Turkish as well, are one name.
fn folded(name: &str) -> String {
    name.trim().to_lowercase().replace('ı', "i").replace('\u{307}', "")
}

/// Which of our columns the names of a list mean. The own names come first, and each column is there once.
fn known_columns(names: &[String], own: &[&'static str], others: &[(&'static str, &[&str])]) -> Vec<Option<&'static str>> {
    let mut found: Vec<Option<&'static str>> = vec![None; names.len()];
    let folded_names: Vec<String> = names.iter().map(|name| folded(name)).collect();
    let mut take = |matches: &dyn Fn(&str) -> Option<&'static str>| {
        for (at, name) in folded_names.iter().enumerate() {
            if let Some(known) = matches(name).filter(|known| found[at].is_none() && !found.contains(&Some(known))) {
                found[at] = Some(known);
            }
        }
    };
    take(&|name| own.iter().copied().find(|known| folded(known) == name));
    let most = others.iter().map(|(_, all)| all.len()).max().unwrap_or(0);
    // The likeliest word for each column first, whichever stands on the left.
    for nth in 0..most {
        take(&|name| {
            others.iter().find(|(_, all)| all.get(nth).is_some_and(|other| folded(other) == name)).map(|(known, _)| *known)
        });
    }
    found
}

/// What is known of an entry, a line for each.
fn told_line(lines: &[Told]) -> Option<Block> {
    let mut words = Vec::new();
    for (name, value) in lines.iter().filter(|(_, value)| !value.trim().is_empty()) {
        if !words.is_empty() {
            words.push(Piece { what: What::Break, style: Style::default(), link: None });
        }
        words.push(Piece::text(format!("{name}:"), Style::BOLD));
        words.push(Piece::text(" ", Style::default()));
        words.extend(linked(value.trim()));
    }
    (!words.is_empty()).then(|| Block::paragraph(words))
}

/// A value whose lines stand below each other, with an address as a link.
fn linked(value: &str) -> Vec<Piece> {
    let is_address =
        |line: &str| (line.starts_with("http://") || line.starts_with("https://")) && !line.contains(char::is_whitespace);
    let mut out = Vec::new();
    for (at, line) in value.lines().enumerate() {
        if at > 0 {
            out.push(Piece { what: What::Break, style: Style::default(), link: None });
        }
        out.push(Piece { link: is_address(line).then(|| line.into()), ..Piece::text(line, Style::default()) });
    }
    out
}

/// A note as people type it into a calendar. Some programs put a piece of a web page there.
fn plain_blocks(text: &str) -> Vec<Block> {
    let small = text.to_lowercase();
    if ["<br", "<p>", "<div", "<a href", "<ul>", "<b>", "<html"].iter().any(|mark| small.contains(mark)) {
        return writing::read_page(text, &|_| None).blocks;
    }
    if text.trim().is_empty() { Vec::new() } else { writing::read_text(text).blocks }
}

fn heading(level: u8, text: &str) -> Block {
    Block::Heading { level, words: vec![Piece::text(text, Style::default())], align: Default::default() }
}

/// The letters of a file, each with its number.
fn each_letter(input: &Path, from: Kind, progress: Progress, mut take: impl FnMut(usize, Letter) -> Result<()>) -> Result<()> {
    match from {
        Kind::Msg => take(0, outlook::read(&parts::whole(input)?)?),
        Kind::Winmail => take(0, tnef::read(&parts::whole(input)?)?),
        Kind::Mbox => each_packed(input, progress, |number, bytes| take(number, mime::read(&bytes))),
        _ => take(0, mime::read(&parts::whole(input)?)),
    }
}

/// Boxes can be larger than the memory, so a letter is taken at a time.
fn each_packed(input: &Path, progress: Progress, mut take: impl FnMut(usize, Vec<u8>) -> Result<()>) -> Result<()> {
    let length = fs::metadata(input)?.len().max(1);
    let mut done = 0;
    for (number, letter) in mime::Letters::of(BufReader::with_capacity(1 << 20, File::open(input)?)).enumerate() {
        let letter = letter?;
        done += letter.len() as u64;
        if progress((done as f32 / length as f32).min(1.0)) == ControlFlow::Break(()) {
            return Err(Error::Stopped);
        }
        take(number, letter)?;
    }
    Ok(())
}

/// The whole file as something to read.
pub fn document(input: &Path, from: Kind, progress: Progress) -> Result<Document> {
    if matches!(from, Kind::Ics | Kind::Vcf) {
        let cards = read_cards(input)?;
        return Ok(if from == Kind::Ics { calendar::document(&cards) } else { contacts::document(&cards) });
    }
    let mut document = Document::default();
    each_letter(input, from, progress, |number, letter| {
        // Each of many letters is a chapter of a box.
        if number > 0 {
            document.chapters.push(document.blocks.len());
        } else if from != Kind::Mbox {
            document.title.clone_from(&letter.subject);
        }
        document = add(std::mem::take(&mut document), &letter, number);
        Ok(())
    })?;
    document.settle();
    Ok(document)
}

fn read_cards(input: &Path) -> Result<Vec<cards::Card>> {
    Ok(cards::read(&charset::read(&parts::whole(input)?, None).text))
}

/// The letter as it is known in a list of letters.
fn title(letter: &Letter) -> &str {
    if letter.subject.is_empty() { "No subject" } else { &letter.subject }
}

fn head_of<'a>(letter: &Letter, files: &[&str]) -> [Told<'a>; 5] {
    [
        ("From", letter.from.clone()),
        ("To", letter.to.clone()),
        ("Cc", letter.copies.clone()),
        ("Date", letter.date.clone()),
        ("Files", files.join(", ")),
    ]
}

/// The picture of a letter that its page means by this address.
fn shown<'a>(letter: &'a Letter, address: &str) -> Option<&'a Attached> {
    let id =
        address.get(..4).filter(|start| start.eq_ignore_ascii_case("cid:")).map(|start| without_percent(&address[start.len()..]));
    letter.files.iter().find(|file| match &id {
        Some(id) => file.id == *id,
        None => !file.address.is_empty() && file.address == address,
    })
}

fn without_percent(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&first, more)) = rest.split_first() {
        let code =
            more.get(..2).filter(|_| first == b'%').and_then(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok());
        out.push(code.unwrap_or(first));
        rest = if code.is_some() { &more[2..] } else { more };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Sets a letter behind what the document has already.
fn add(mut document: Document, letter: &Letter, number: usize) -> Document {
    let before = std::mem::take(&mut document.blocks);
    let seen = std::cell::RefCell::new(Vec::new());
    match &letter.body {
        Body::Nothing => {}
        Body::Plain(text) => document.blocks = quoted(text),
        Body::Page(page) => {
            let find = |address: &str| {
                Picture::of_address(address).or_else(|| {
                    let file = shown(letter, address)?;
                    seen.borrow_mut().push(std::ptr::from_ref(file));
                    Picture::of(file.bytes.clone())
                })
            };
            let prefix = |address: &str| match address.strip_prefix('#') {
                Some(name) if number > 0 => format!("#{number}-{name}").into(),
                _ => Rc::from(address),
            };
            document = writing::add_page(document, page, &find, &prefix);
            let blocks = std::mem::take(&mut document.blocks);
            document.blocks = without_frames(blocks);
        }
        Body::Rich(own) => {
            let (pictures, notes) = (document.pictures.len(), document.notes.len());
            document.blocks.clone_from(&own.blocks);
            document.pictures.extend(own.pictures.iter().cloned());
            document.notes.extend(own.notes.iter().cloned());
            moved(&mut document, pictures, notes);
        }
    }
    let files: Vec<&str> = letter
        .files
        .iter()
        .filter(|file| !file.is_shown && !seen.borrow().contains(&std::ptr::from_ref(*file)))
        .map(|file| file.name.as_str())
        .collect();
    let mut blocks = before;
    blocks.push(heading(1, title(letter)));
    blocks.extend(told_line(&head_of(letter, &files)));
    blocks.push(Block::Rule);
    blocks.append(&mut document.blocks);
    document.blocks = blocks;
    letter.losses.iter().for_each(|loss| document.lose(loss));
    if !files.is_empty() {
        document.lose(FILES);
    }
    document
}

/// Gives the pictures and notes that were set behind others their new numbers.
fn moved(document: &mut Document, pictures: usize, notes: usize) {
    if pictures + notes == 0 {
        return;
    }
    document.change_pieces(&mut |piece| match &mut piece.what {
        What::Picture(shown) => {
            if let Source::Inside(at) = &mut shown.source {
                *at += pictures;
            }
        }
        What::Note(at) => *at += notes,
        _ => {}
    });
}

/// Plain text, in which `>` begins every line of what somebody else wrote before.
fn quoted(text: &str) -> Vec<Block> {
    let is_quoted = |line: &&str| line.trim_start().starts_with('>');
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for lines in lines.chunk_by(|one, other| is_quoted(one) == is_quoted(other)) {
        if is_quoted(&lines[0]) {
            let inner = lines.iter().map(|line| {
                let line = line.trim_start().strip_prefix('>').unwrap_or(line);
                line.strip_prefix(' ').unwrap_or(line)
            });
            let inner = inner.collect::<Vec<_>>().join("\n");
            // Signs without end are a drawing or a trap.
            let is_deep = inner.trim_start().bytes().take_while(|sign| matches!(sign, b'>' | b' ')).count() > 60;
            out.push(Block::Quote(if is_deep { writing::read_text(&inner).blocks } else { quoted(&inner) }));
        } else {
            out.extend(writing::read_text(&lines.join("\n")).blocks);
        }
    }
    out
}

/// Letters of shops are set in tables that only hold things in their places. What is in those stands for itself.
fn without_frames(blocks: Vec<Block>) -> Vec<Block> {
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Table(mut table) => {
                table
                    .rows
                    .iter_mut()
                    .flatten()
                    .for_each(|field| field.blocks = without_frames(std::mem::take(&mut field.blocks)));
                if is_frame(&table) {
                    out.extend(table.rows.into_iter().flatten().flat_map(|field| field.blocks));
                } else {
                    out.push(Block::Table(table));
                }
            }
            Block::Quote(blocks) => {
                let blocks = without_frames(blocks);
                if !blocks.is_empty() {
                    out.push(Block::Quote(blocks));
                }
            }
            Block::List(mut list) => {
                list.items.iter_mut().for_each(|item: &mut Item| item.blocks = without_frames(std::mem::take(&mut item.blocks)));
                out.push(Block::List(list));
            }
            Block::Paragraph { mut words, align } => {
                words.retain(|piece| !is_spy(piece));
                let is_seen = |piece: &Piece| match &piece.what {
                    What::Text(text) => !text.trim_matches(|sign: char| sign.is_whitespace() || is_unseen(sign)).is_empty(),
                    What::Break | What::Name(_) => false,
                    _ => true,
                };
                if words.iter().any(is_seen) {
                    out.push(Block::Paragraph { words, align });
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// With these, letters fill the line that a list of letters shows of them.
fn is_unseen(sign: char) -> bool {
    matches!(sign, '\u{200B}'..='\u{200F}' | '\u{34F}' | '\u{AD}' | '\u{2060}' | '\u{FEFF}' | '\u{2007}')
}

/// A picture of one dot in the internet tells its sender when a letter is read.
fn is_spy(piece: &Piece) -> bool {
    let What::Picture(shown) = &piece.what else { return false };
    let is_small = |side: Option<f64>| side.is_some_and(|side| side <= 2.0);
    is_small(shown.size.0) && is_small(shown.size.1)
}

fn is_frame(table: &Table) -> bool {
    let fields = || table.rows.iter().flatten().filter(|field| !field.blocks.is_empty());
    let most = table.rows.iter().map(|row| row.iter().filter(|field| !field.blocks.is_empty()).count()).max().unwrap_or(0);
    let is_plain = |block: &Block| match block {
        Block::Paragraph { words, .. } => !words.iter().any(|piece| matches!(piece.what, What::Picture(_))),
        Block::List(_) => true,
        _ => false,
    };
    if table.heads > 0 {
        return false;
    }
    most < 2
        || table.rows.iter().filter(|row| row.iter().any(|field| !field.blocks.is_empty())).count() < 2
        || fields().any(|field| field.blocks.len() > 3 || !field.blocks.iter().all(is_plain))
}

/// The page of a letter as it was sent, with its pictures in it and what is known of it above, and what that lacks.
pub fn own_page(input: &Path, from: Kind) -> Result<Option<(String, Vec<String>)>> {
    let mut found = None;
    if !is_one(from) {
        return Ok(None);
    }
    each_letter(input, from, &|_| ControlFlow::Continue(()), |_, letter| {
        if let Body::Page(page) = &letter.body {
            found = Some(whole_page(&letter, page));
        }
        Ok(())
    })?;
    Ok(found)
}

fn whole_page(letter: &Letter, page: &str) -> (String, Vec<String>) {
    // Nothing of a letter runs, and nothing asks for more than pictures.
    const RULES: &str = "default-src 'none'; img-src data: http: https:; style-src 'unsafe-inline' https:; font-src data: https:; form-action 'none'";
    let mut page = without_jumps(page);
    let mut files = Vec::new();
    for file in &letter.files {
        let marked = file.id.replace('%', "%25").replace(' ', "%20");
        let addresses = [format!("cid:{}", file.id), format!("cid:{marked}"), file.address.clone()];
        let is_named = [!file.id.is_empty(), !file.id.is_empty(), file.address.contains('.')];
        let used: Vec<&String> = addresses
            .iter()
            .zip(is_named)
            .filter(|(address, is_named)| *is_named && page.contains(*address))
            .map(|(address, _)| address)
            .collect();
        match Picture::of(file.bytes.clone()).filter(|_| !used.is_empty()) {
            Some(picture) => used.into_iter().for_each(|address| page = page.replace(address.as_str(), &picture.address())),
            None if !file.is_shown => files.push(file.name.as_str()),
            None => {}
        }
    }
    let lines = head_of(letter, &files);
    let lines = lines.iter().filter(|(_, value)| !value.is_empty());
    let lines: String = lines.map(|(name, value)| format!("<b>{name}:</b> {}<br>\n", escaped(value))).collect();
    let above = format!(
        "<div style=\"font: 14px/1.5 system-ui, sans-serif; color: #222; background: #fff; text-align: left; padding: 16px; border-bottom: 1px solid #ccc\">\n\
         <div style=\"font-size: 20px; margin-bottom: 8px\">{}</div>\n{lines}</div>\n",
        escaped(title(letter))
    );
    let head = format!(
        "<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{RULES}\">\n<meta name=\"referrer\" content=\"no-referrer\">\n<title>{}</title>\n",
        escaped(title(letter))
    );
    let page = set_behind(&page, "body", &above).unwrap_or_else(|| above.clone() + &page);
    let page = set_behind(&page, "head", &head).unwrap_or_else(|| format!("<!DOCTYPE html>\n{head}{page}"));
    let mut losses = letter.losses.clone();
    if !files.is_empty() {
        losses.push(FILES.to_owned());
    }
    // This mark holds, whatever the page says of its letters.
    (format!("\u{FEFF}{}", page.trim_start()), losses)
}

/// A page can send whoever opens it to another one, which no rule for its parts forbids.
fn without_jumps(page: &str) -> String {
    let mut out = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        let (before, from) = rest.split_at(at);
        out += before;
        let mark = html::tag(&from[1..]).filter(|(tag, _)| tag.name == "meta");
        let is_jump = mark.as_ref().is_some_and(|(tag, _)| {
            tag.attributes.iter().any(|(name, value)| name == "http-equiv" && value.trim().eq_ignore_ascii_case("refresh"))
        });
        let length = mark.map_or(1, |(_, length)| length + 1);
        if !is_jump {
            out += &from[..length];
        }
        rest = &from[length..];
    }
    out + rest
}

/// Sets a text behind the mark with which an element begins.
fn set_behind(page: &str, name: &str, more: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = page[from..].find('<').map(|at| from + at) {
        from = at + 1;
        let is_it = page.get(from..from + name.len()).is_some_and(|here| here.eq_ignore_ascii_case(name))
            && page[from + name.len()..].starts_with(|sign: char| sign == '>' || sign.is_ascii_whitespace());
        if is_it {
            let end = from + html::tag(&page[from..])?.1;
            return Some(format!("{}\n{more}{}", &page[..end], &page[end..]));
        }
    }
    None
}

/// The entries of a file as rows, and what they lack.
pub fn lists(input: &Path, from: Kind, progress: Progress) -> Result<(Vec<List>, Vec<String>)> {
    match from {
        Kind::Ics => Ok((calendar::lists(&read_cards(input)?), Vec::new())),
        Kind::Vcf => {
            let (list, lost) = contacts::list(&read_cards(input)?);
            Ok((vec![list], lost.into_iter().map(str::to_owned).collect()))
        }
        _ => {
            const COLUMNS: [&str; 7] = ["Date", "From", "To", "Cc", "Subject", "Text", "Files"];
            let (mut rows, mut losses) = (Vec::new(), Vec::<String>::new());
            each_letter(input, from, progress, |number, letter| {
                let files: Vec<&str> = letter.files.iter().filter(|file| !file.is_shown).map(|file| file.name.as_str()).collect();
                let day = Moment::of_letter(&letter.date);
                rows.push(vec![
                    day.map_or_else(
                        || Value::words(&letter.date),
                        |day| Value::Day(day.there(None).map_or(day, |(day, _)| day).in_sheets()),
                    ),
                    Value::words(&letter.from),
                    Value::words(&letter.to),
                    Value::words(&letter.copies),
                    Value::words(&letter.subject),
                    Value::words(&words_of(&letter, number)),
                    Value::words(&files.join(", ")),
                ]);
                if !files.is_empty() && losses.is_empty() {
                    losses.push(FILES.to_owned());
                }
                Ok(())
            })?;
            Ok((vec![List::of_used("Letters", &COLUMNS, 3, rows)], losses))
        }
    }
}

/// The text of a letter without its looks, as long as a cell can be.
fn words_of(letter: &Letter, number: usize) -> String {
    const LONGEST: usize = 32_000;
    let mut text = match &letter.body {
        Body::Plain(text) => text.trim().to_owned(),
        _ => {
            let bare = Letter { body: Body::Nothing, ..Letter::default() };
            let above = add(Document::default(), &bare, number).blocks.len();
            let mut document = add(Document::default(), &Letter { files: Vec::new(), ..shallow(letter) }, number);
            document.blocks.drain(..above.min(document.blocks.len()));
            writing::plain_text(&document).trim().to_owned()
        }
    };
    if let Some((at, _)) = text.char_indices().nth(LONGEST) {
        text.truncate(at);
        text.push('…');
    }
    text
}

/// Only the body of a letter.
fn shallow(letter: &Letter) -> Letter {
    let body = match &letter.body {
        Body::Nothing => Body::Nothing,
        Body::Plain(text) => Body::Plain(text.clone()),
        Body::Page(page) => Body::Page(page.clone()),
        Body::Rich(document) => Body::Rich(document.clone()),
    };
    Letter { body, ..Letter::default() }
}

/// Puts what is in a letter or a box into a folder: the files that came with it, or a file for each of its letters.
pub fn unpack(input: &Path, from: Kind, folder: &Path, progress: Progress) -> Result<Vec<String>> {
    let note = place::origin_of(input);
    let mut taken = Vec::new();
    let mut put = |name: &str, bytes: &[u8]| -> Result<()> {
        let (stem, ending) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).unwrap_or((name, ""));
        // Windows takes 255 letters, and the folder needs some as well.
        let stem: String = stem.chars().take(120).collect();
        let name = crate::tables::file_name(&stem, ending, &mut taken);
        let path = folder.join(name);
        fs::write(&path, bytes)?;
        if let Some(note) = &note {
            place::write_origin(&path, note);
        }
        Ok(())
    };
    if from == Kind::Mbox {
        each_packed(input, progress, |number, bytes| {
            let letter = mime::Head::of(&bytes);
            let day = Moment::of_letter(&letter.get("date")).map(|day| day.day().iso() + " ").unwrap_or_default();
            let subject = letter.get("subject");
            let subject = if subject.is_empty() { format!("{}", number + 1) } else { subject };
            put(&format!("{day}{subject}.eml"), &bytes)
        })?;
    } else {
        each_letter(input, from, progress, |_, letter| letter.files.iter().try_for_each(|file| put(&file.name, &file.bytes)))?;
    }
    if taken.is_empty() { Err(Error::Lacks("file")) } else { Ok(Vec::new()) }
}

/// A letter as every mail program reads it.
fn write(letter: &Letter) -> Vec<u8> {
    let mut out = String::new();
    for (name, value) in [("From", &letter.from), ("To", &letter.to), ("Cc", &letter.copies)] {
        if !value.is_empty() {
            out += &format!("{name}: {}\r\n", mime::people(value));
        }
    }
    out += &format!("Subject: {}\r\n", mime::packed(&letter.subject));
    if !letter.date.is_empty() {
        out += &format!("Date: {}\r\n", letter.date);
    }
    out += "MIME-Version: 1.0\r\n";
    let (page, plain) = match &letter.body {
        Body::Nothing => (None, String::new()),
        Body::Plain(text) => (None, text.clone()),
        Body::Page(page) => (Some(page.clone()), words_of(letter, 0)),
        Body::Rich(document) => (Some(writing::web::whole(document, "")), words_of(letter, 0)),
    };
    let mut body = mime::text_part("plain", &plain);
    if let Some(page) = page {
        let page = mime::text_part("html", &page);
        let shown: Vec<&Attached> = letter.files.iter().filter(|file| file.is_shown).collect();
        let page = if shown.is_empty() {
            page
        } else {
            let parts = std::iter::once(page).chain(shown.into_iter().map(mime::file_part));
            mime::joined("related", parts)
        };
        body = mime::joined("alternative", [body, page].into_iter());
    }
    let files: Vec<&Attached> = letter.files.iter().filter(|file| !file.is_shown).collect();
    if !files.is_empty() {
        body = mime::joined("mixed", std::iter::once(body).chain(files.into_iter().map(mime::file_part)));
    }
    (out + &body).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(text: &str) -> Letter {
        Letter {
            subject: "Güneş & more".into(),
            from: "Ş <s@example.com>".into(),
            body: Body::Page(text.into()),
            ..Letter::default()
        }
    }

    fn shown_text(letter: &Letter) -> String {
        writing::in_markdown(&add(Document::default(), letter, 0))
    }

    #[test]
    fn answers_are_quotations() {
        let letter = Letter {
            subject: "Hi".into(),
            body: Body::Plain("Yes.\n\n> one\n>> two\n> three\n\nBye".into()),
            ..Letter::default()
        };
        let text = shown_text(&letter);
        assert!(text.contains("Yes.\n\n> one\n>\n> > two\n>\n> three\n\nBye"), "{text}");
    }

    #[test]
    fn the_tables_that_hold_a_letter_are_gone_and_its_own_stay() {
        let text = shown_text(&page(
            "<table><tr><td><table><tr><td><h2>Order</h2></td></tr><tr><td>Thanks<img src='https://x.example/a.gif' width=1 height=1></td></tr>\
             </table></td></tr><tr><td><table><tr><td>Pen</td><td>2</td></tr><tr><td>Ink</td><td>1</td></tr></table></td></tr></table>",
        ));
        assert!(text.contains("## Order\n\nThanks\n\n|"), "{text}");
        assert!(text.contains("| Pen | 2   |"), "{text}");
        assert!(!text.contains("x.example"), "{text}");
    }

    #[test]
    fn a_letter_that_is_written_is_read_the_same() {
        let mut letter = page("<p>Merhaba dünya <img src=\"cid:a@b\"></p>");
        letter.to = "A B <a@example.com>, \"Doe, J\" <j@example.com>".into();
        letter.files.push(Attached {
            name: "özet çok uzun bir adla.txt".into(),
            bytes: b"1\r\n2".to_vec(),
            ..Attached::default()
        });
        letter.files.push(Attached {
            name: "a.png".into(),
            id: "a@b".into(),
            is_shown: true,
            bytes: vec![1, 2, 3],
            ..Attached::default()
        });
        let written = write(&letter);
        assert!(written.is_ascii());
        let again = mime::read(&written);
        assert_eq!((&again.subject, &again.from, &again.to), (&letter.subject, &letter.from, &letter.to));
        assert!(
            matches!(&again.body, Body::Page(page) if page.contains("Merhaba dünya <img src=\"cid:a@b\">")),
            "{:?}",
            again.body
        );
        let mut files = again.files;
        files.sort_by_key(|file| file.is_shown);
        assert_eq!(files, letter.files);
    }

    #[test]
    fn a_letter_as_a_page_runs_nothing_and_has_its_pictures() {
        let dot = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xFF\xFF\xFF,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
        let mut letter = page(
            "<html><head><meta charset=iso-8859-9><META content='0;url=https://x.example' http-equiv=Refresh></head><body class='a>b'><img src='cid:dot'></body></html>",
        );
        letter.files.push(Attached {
            name: "dot.gif".into(),
            id: "dot".into(),
            is_shown: true,
            bytes: dot.to_vec(),
            ..Attached::default()
        });
        let (text, losses) = whole_page(&letter, if let Body::Page(page) = &letter.body { page } else { "" });
        assert!(text.contains("<body class='a>b'>\n<div") && text.contains("src='data:image/gif;base64,"), "{text}");
        assert!(!text.contains("x.example") && text.contains("<html><head>\n<meta charset=\"utf-8\">"), "{text}");
        assert!(text.contains("default-src 'none'") && losses.is_empty(), "{text}");
    }

    #[test]
    fn days_and_times_of_other_programs_are_read() {
        let day = |text: &str| Value::words(text).moment().map(Moment::iso).unwrap_or_default();
        assert_eq!(
            ["05/30/2026", "30/05/2026", "30.05.2026", "2026-05-30 14:30", "5/6/26"].map(day),
            ["2026-05-30", "2026-05-30", "2026-05-30", "2026-05-30 14:30", "2026-05-06"]
        );
        assert_eq!(
            ["2:30 PM", "12:05 am", "14.30", "09:15:30", "noon"].map(clock),
            [Some(52_200), Some(300), Some(52_200), Some(33_330), None]
        );
        assert!(Value::words("5/6/26").is_doubtful() && !Value::words("05/30/2026").is_doubtful());
    }
}
