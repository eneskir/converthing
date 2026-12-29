//! Names suggested by the file itself. Nothing is reserved on disk.

use std::collections::HashSet;
use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use serde::Serialize;

use crate::error::{Error, Result, guarded};
use crate::kind::{Family, Kind};
use crate::traces::{self, Trace};
use crate::writing::{self, Block, Writing};
use crate::{layout, pdf, text};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Title,
    ArtistAndTitle,
    Taken,
    Heading,
    Largest,
    Bill,
    Date,
}

#[derive(Debug, Serialize)]
pub struct Proposal {
    pub name: String,
    pub source: Source,
    pub texts: Vec<String>,
}

type Evidence = (Source, Vec<String>);

/// Keep one of these for all files in a request.
#[derive(Default)]
pub struct Names {
    taken: HashSet<String>,
}

impl Names {
    pub fn propose(&mut self, file: &Path) -> Result<Option<Proposal>> {
        let Some((kind, (source, texts))) = guarded(|| read(file))? else { return Ok(None) };
        let parent = file.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let folder = fs::canonicalize(parent)?;
        let ending = if kind == Kind::Raw && Kind::named(file) == Some(kind) {
            file.extension().and_then(|s| s.to_str()).unwrap_or(kind.endings()[0])
        } else {
            kind.endings()[0]
        };
        let base = texts.join(" - ");
        for number in 1..=u32::MAX {
            let name = filename(&base, ending, number);
            let path = folder.join(&name);
            // The name it has is free for itself.
            let is_own = file.file_name().is_some_and(|own| own.to_string_lossy().to_lowercase() == name.to_lowercase());
            if (is_own || !path.try_exists()?) && self.taken.insert(path.to_string_lossy().to_lowercase()) {
                return Ok(Some(Proposal { name, source, texts }));
            }
        }
        Err(Error::OutputExists(base))
    }
}

pub(crate) fn base(file: &Path) -> Result<Option<String>> {
    guarded(|| Ok(read(file)?.map(|(_, (_, texts))| texts.join(" - "))))
}

pub(crate) fn filename(base: &str, ending: &str, number: u32) -> String {
    let suffix = if number == 1 { format!(".{ending}") } else { format!(" ({number}).{ending}") };
    let clean: String = base.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let mut stem = String::new();
    let limit = 120 - suffix.chars().count();
    for word in clean.split_whitespace() {
        if stem.chars().count() + usize::from(!stem.is_empty()) + word.chars().count() > limit {
            if stem.is_empty() {
                stem = word.chars().take(limit).collect();
            }
            break;
        }
        if !stem.is_empty() {
            stem.push(' ');
        }
        stem.push_str(word);
    }
    let stem = stem.trim_end_matches(['.', ' ']);
    let device = stem.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let port = device.strip_prefix("COM").or_else(|| device.strip_prefix("LPT"));
    let reserved = matches!(device.as_str(), "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$")
        || port.is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n));
    if reserved || stem.is_empty() {
        let short: String = stem.chars().take(limit - 1).collect();
        format!("_{}{suffix}", short.trim_end_matches(['.', ' ']))
    } else {
        format!("{stem}{suffix}")
    }
}

fn title(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    if !lower.contains(char::is_alphabetic)
        || lower.contains(['\\', '\u{fffd}'])
        || lower.contains("://")
        || lower.starts_with('/')
        || lower.starts_with("../")
        || lower.contains('/') && Path::new(&lower).extension().is_some()
        || lower.as_bytes().get(1) == Some(&b':') && lower.as_bytes().get(2) == Some(&b'/')
        || lower.starts_with("microsoft word -")
    {
        return false;
    }
    let stem = [".pdf", ".docx", ".doc"].into_iter().find_map(|s| lower.strip_suffix(s)).unwrap_or(&lower);
    let root = stem.trim_end_matches(|c: char| c.is_ascii_digit() || " _-()".contains(c));
    !matches!(root, "untitled" | "document" | "scan" | "untitled document" | "new document" | "img" | "dsc" | "unknown")
}

fn read(file: &Path) -> Result<Option<(Kind, Evidence)>> {
    let Some(kind) = Kind::of(file)? else { return Ok(None) };
    let found = match evidence(file, kind) {
        Err(Error::Lacks("text") | Error::NoReader) => None,
        other => other?,
    };
    Ok(found.map(|source| (kind, source)))
}

/// A name stands at the beginning, and reading a whole scanned book for it would take minutes.
const FIRST_PAGES: usize = 3;

fn evidence(file: &Path, kind: Kind) -> Result<Option<Evidence>> {
    if kind != Kind::Pdf && (traces::can(kind) || kind == Kind::Raw) {
        let (fields, taken) = traces::for_name(kind, file).unwrap_or_default();
        let value = |trace| fields.iter().find(|f| f.trace == trace && title(&f.value)).map(|f| f.value.clone());
        if let Some(day) = taken.and_then(|s| date(&s, "")) {
            return Ok(Some((Source::Taken, vec![day])));
        }
        if let Some(name) = value(Trace::Title) {
            if kind.family() == Family::Sound
                && let Some(artist) = value(Trace::Artist)
            {
                return Ok(Some((Source::ArtistAndTitle, vec![artist, name])));
            }
            return Ok(Some((Source::Title, vec![name])));
        }
    }
    let quiet = &|_: f32| ControlFlow::Continue(());
    if kind.family() == Family::Picture && text::can(kind, Kind::Txt) {
        let mut lines = Vec::new();
        for (_, page) in text::places(file, kind, &[0], quiet)? {
            for row in page {
                let height = row.iter().map(|w| w.area.bottom - w.area.top).fold(0.0, f64::max);
                lines.push((height, row.into_iter().map(|w| w.text).collect::<Vec<_>>().join(" ")));
            }
        }
        let words = lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n");
        return Ok(largest(lines).or_else(|| bill(&words, "")));
    }
    if kind != Kind::Txt && !writing::can(kind, Kind::Txt) && !matches!(kind, Kind::Ai | Kind::Pdf) {
        return Ok(None);
    }
    let source = if matches!(kind, Kind::Pdf | Kind::Ai) {
        let source = pdf::Source::open(fs::read(file)?)?;
        let [name, _, _] = pdf::about(&source);
        if title(&name) {
            return Ok(Some((Source::Title, vec![name])));
        }
        Some(source)
    } else {
        None
    };
    let document = match &source {
        Some(source) => writing::from_source(file, source, FIRST_PAGES, quiet)?,
        None => Writing::for_name(file, kind, quiet)?,
    };
    if title(&document.title) {
        return Ok(Some((Source::Title, vec![document.title])));
    }
    let mut first = None;
    writing::each(&document.blocks, &mut |block| {
        if first.is_none()
            && let Block::Heading { words, .. } = block
        {
            let line = writing::plain(words);
            if heading(&line) {
                first = Some((Source::Heading, vec![line]));
            }
        }
    });
    if first.is_some() {
        return Ok(first);
    }
    if let Some(source) = source {
        let page = pdf::written(&source, 0)?;
        let rows = page.ways.into_iter().flat_map(layout::blocks).flatten();
        let lines = rows.map(|row| {
            let height = row.iter().map(|w| w.bottom - w.top).fold(0.0, f64::max);
            (height, layout::text(row))
        });
        if let Some(found) = largest(lines.collect()) {
            return Ok(Some(found));
        }
    }
    Ok(bill(&writing::plain_text(&document), &document.language))
}

fn heading(line: &str) -> bool {
    title(line) && !is_field(&fold(line.trim())) && !line.contains('\n')
}

fn largest(mut lines: Vec<(f64, String)>) -> Option<Evidence> {
    if lines.len() < 2 {
        return None;
    }
    lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (size, line) = &lines[0];
    (*size > 1.25 * lines[1].0 && heading(line) && line.chars().count() <= 100).then(|| (Source::Largest, vec![line.clone()]))
}

const BILLS: &[&str] =
    &["invoice", "bill", "fatura", "rechnung", "factura", "facture", "nota fiscal", "发票", "账单", "發票", "帳單"];
const DATES: &[&str] = &["date", "tarih", "tarihi", "datum", "rechnungsdatum", "fecha", "data", "日期", "开票日期", "開票日期"];
const NUMBERS: &[&str] = &[
    "number",
    "no",
    "numarası",
    "numarasi",
    "nr",
    "nummer",
    "número",
    "numero",
    "numéro",
    "nº",
    "n°",
    "号码",
    "编号",
    "号",
    "號碼",
    "編號",
    "號",
];
const SENDERS: &[&str] = &[
    "from",
    "seller",
    "sender",
    "gönderen",
    "satıcı",
    "absender",
    "verkäufer",
    "emisor",
    "vendedor",
    "émetteur",
    "vendeur",
    "emitente",
    "销售方",
    "卖方",
    "銷售方",
    "賣方",
];

fn fold(line: &str) -> String {
    line.replace('İ', "i").to_lowercase()
}

fn after<'a>(line: &'a str, labels: &[&str]) -> Option<&'a str> {
    labels.iter().find_map(|label| {
        let rest = line.strip_prefix(label)?;
        let compound = *label == "rechnung" && (rest.starts_with("sdatum") || rest.starts_with("snummer"));
        if label.is_ascii() && rest.starts_with(char::is_alphabetic) && !compound {
            return None;
        }
        Some(rest.trim_start_matches(|c: char| c.is_whitespace() || ":：.#№-".contains(c)))
    })
}

/// Whether a line is a label and its value, not a title that begins with such a word, as in "No Time to Die".
fn is_field(line: &str) -> bool {
    let is_value = |labels: &&[&str]| {
        labels.iter().any(|label| {
            line.strip_prefix(label).is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.is_empty() || rest.starts_with([':', '：', '#', '№', '.']) || rest.starts_with(|c: char| c.is_ascii_digit())
            })
        })
    };
    [BILLS, DATES, SENDERS, NUMBERS].iter().any(is_value)
}

fn bill(text: &str, language: &str) -> Option<Evidence> {
    let mut sender = None;
    let mut number = None;
    let mut day = None;
    let mut label = None;
    let locale = language.to_lowercase();
    let mut day_first = false;
    let lines: Vec<_> = text.split(['\n', '\t', ';']).map(str::trim).filter(|line| !line.is_empty()).take(60).collect();
    for &line in &lines {
        let lower = fold(line);
        if let Some(rest) = after(&lower, BILLS) {
            let word = lower[..lower.len() - rest.len()].trim_end_matches(|c: char| !c.is_alphabetic());
            label.get_or_insert(word.to_owned());
            day_first |= matches!(word, "fatura" | "rechnung" | "factura" | "facture" | "nota fiscal");
        }
    }
    for line in lines {
        let lower = fold(line);
        let original = |rest: &str| line.get(line.len().saturating_sub(rest.len())..).unwrap_or("");
        if let Some(rest) = after(&lower, SENDERS) {
            let name = original(rest);
            if title(name) && name.chars().count() <= 70 && !name.contains('@') {
                sender.get_or_insert(name.to_owned());
            }
            continue;
        }
        let invoice = after(&lower, BILLS);
        let rest = lower.strip_prefix("rechnungs").unwrap_or_else(|| invoice.unwrap_or(&lower));
        let local = ["tarih", "fecha", "datum", "data", "rechnungsdatum"].iter().any(|s| lower.starts_with(*s));
        let order = if locale.is_empty() && (day_first || local) { "day-first" } else { &locale };
        if let Some(value) = after(rest, DATES) {
            day = day.or_else(|| date(value, order));
            continue;
        }
        if let Some(value) = after(rest, NUMBERS).or(invoice) {
            if let Some((_, tail)) = value.split_once(char::is_whitespace) {
                day = day.or_else(|| after(tail.trim_start(), DATES).and_then(|s| date(s, order)));
            }
            let Some(id) = original(value).split_whitespace().next() else { continue };
            let id = id.trim_end_matches([',', '.', ';']);
            if looks_like_date(id) {
                day = day.or_else(|| date(id, order));
            } else if (1..=40).contains(&id.len())
                && id.contains(|c: char| c.is_ascii_digit())
                && id.chars().all(|c| c.is_alphanumeric() || "-_./".contains(c))
            {
                number.get_or_insert(id.to_owned());
            }
        }
    }
    if let (Some(label), Some(number)) = (label, number) {
        let mut texts = vec![sender.unwrap_or(label), number];
        texts.extend(day);
        return Some((Source::Bill, texts));
    }
    day.map(|day| (Source::Date, vec![day]))
}

fn looks_like_date(value: &str) -> bool {
    let pieces: Vec<_> = value.split(['/', '-', '.']).collect();
    pieces.len() == 3 && pieces.iter().all(|s| s.parse::<u32>().is_ok()) && (pieces[0].len() == 4 || pieces[2].len() == 4)
}

fn date(text: &str, language: &str) -> Option<String> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    if start > 24 {
        return None;
    }
    let value = text[start..].split(|c: char| !c.is_ascii_digit() && !"/-.年月".contains(c)).next()?;
    let pieces: [&str; 3] = value.trim_end_matches('.').split(['/', '-', '.', '年', '月']).collect::<Vec<_>>().try_into().ok()?;
    let [a, b, c] = pieces.map(str::parse::<u32>);
    let (a, b, c) = (a.ok()?, b.ok()?, c.ok()?);
    let (year, month, day) = if pieces[0].len() == 4 {
        (a, b, c)
    } else if pieces[2].len() == 4 {
        let day_first = matches!(language.split('-').next(), Some("tr" | "de" | "fr" | "es" | "pt"))
            || matches!(language, "en-gb" | "day-first");
        if a > 12 || a == b || b <= 12 && day_first {
            (c, b, a)
        } else if b > 12 || language == "en-us" {
            (c, a, b)
        } else {
            return None;
        }
    } else {
        return None;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (year > 0 && (1..=days).contains(&day)).then(|| format!("{year:04}-{month:02}-{day:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_evidence_for_the_order() {
        assert_eq!(date("03/04/2026", "en"), None);
        assert_eq!(date("03/04/2026", "fr").unwrap(), "2026-04-03");
        assert_eq!(date("03/04/2026", "en-us").unwrap(), "2026-03-04");
        assert_eq!(date("02/29/2026", ""), None);
        assert_eq!(date("2024年2月29日", "").unwrap(), "2024-02-29");
    }

    #[test]
    fn fits_even_with_the_number() {
        assert_eq!(filename("con.txt. ", "pdf", 1), "_con.txt.pdf");
        assert_eq!(filename("Lpt²", "md", 1), "_Lpt².md");
        assert_eq!(filename("A: B?*", "md", 2), "A B (2).md");
        let long = "词 ".repeat(100);
        assert_eq!(filename(&long, "pdf", 2).chars().count(), 119);
        assert_eq!(filename(&"a".repeat(130), "txt", 1).len(), 120);
    }

    #[test]
    fn a_title_may_begin_like_a_label() {
        assert!(["No Time to Die", "Data Science", "From Here to Eternity", "Bill of Rights"].iter().all(|line| heading(line)));
        assert!(!["Invoice", "Invoice 2026-14", "Date: 3 May", "No. 12"].iter().any(|line| heading(line)));
    }

    #[test]
    fn rejects_placeholders() {
        for bad in ["Microsoft Word - Document1", "UNTITLED", "scan0001.pdf", "C:\\folder\\a.pdf", "/tmp/file"] {
            assert!(!title(bad));
        }
        assert_eq!(bill("Order 3345\nTotal 123.00", ""), None);
    }

    #[test]
    fn a_number_is_not_a_date() {
        assert_eq!(bill("Invoice 03/04/2026", ""), None);
        assert_eq!(bill("Invoice #AB-23 Date: 03/04/2026", "").unwrap().1, ["invoice", "AB-23"]);
        assert_eq!(bill("Facture n° AB-23 Date: 03/04/2026", "").unwrap().1, ["facture", "AB-23", "2026-04-03"]);
    }
}
