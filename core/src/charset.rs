//! How the letters of a text file are written, found out by looking: few files say it, and older programs each had their own way.

use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

use flate2::read::ZlibDecoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    Utf16Le,
    Utf16Be,
    /// The number of its table.
    OneByte(usize),
    TwoBytes(usize),
    /// Has the letters of Shift JIS in other places.
    EucJp,
}

/// The tables in `charsets.bin`, one after the other, by the name that is written in web pages.
const ONE_BYTE: [&str; 22] = [
    "windows-1252",
    "windows-1254",
    "windows-1250",
    "windows-1251",
    "windows-1253",
    "windows-1255",
    "windows-1256",
    "windows-1257",
    "windows-1258",
    "windows-874",
    "iso-8859-2",
    "iso-8859-5",
    "iso-8859-7",
    "iso-8859-15",
    "koi8-r",
    "koi8-u",
    "ibm866",
    "cp857",
    "cp850",
    "cp852",
    "cp437",
    "macintosh",
];
const TWO_BYTES: [&str; 4] = ["gbk", "big5", "shift_jis", "euc-kr"];
const SHIFT_JIS: usize = 2;
const TRAILS: usize = 0xFF - 0x40;
const PAIRS: usize = (0xFF - 0x81) * TRAILS;

static TABLES: LazyLock<Vec<u16>> = LazyLock::new(|| {
    let mut bytes = Vec::new();
    ZlibDecoder::new(&include_bytes!("charsets.bin")[..]).read_to_end(&mut bytes).expect("it is part of the program");
    bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect()
});

fn letter(number: u16) -> Option<char> {
    char::from_u32(u32::from(number)).filter(|&letter| letter != '\0')
}

fn one(table: usize, byte: u8) -> Option<char> {
    if byte < 0x80 { Some(char::from(byte)) } else { letter(TABLES[table * 128 + usize::from(byte) - 0x80]) }
}

fn two(table: usize, lead: u8, trail: u8) -> Option<char> {
    let place = (usize::from(lead).checked_sub(0x81)?, usize::from(trail).checked_sub(0x40)?);
    let is_in = lead < 0xFF && trail < 0xFF;
    is_in.then(|| TABLES[ONE_BYTE.len() * 128 + table * PAIRS + place.0 * TRAILS + place.1]).and_then(letter)
}

/// Where Shift JIS has the letter that two bytes of EUC mean.
fn in_shift_jis(lead: u8, trail: u8) -> Option<(u8, u8)> {
    let (row, cell) = (lead.checked_sub(0xA1).filter(|&row| row < 94)?, trail.checked_sub(0xA1).filter(|&cell| cell < 94)?);
    let first = row / 2 + if row < 62 { 0x81 } else { 0xC1 };
    let second = if row % 2 == 1 { cell + 0x9F } else { cell + 0x40 + u8::from(cell >= 63) };
    Some((first, second))
}

impl Charset {
    pub const JAPANESE: Self = Self::TwoBytes(SHIFT_JIS);

    pub fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::OneByte(table) => ONE_BYTE[table],
            Self::TwoBytes(table) => TWO_BYTES[table],
            Self::EucJp => "euc-jp",
        }
    }

    /// By a name that a file gives it. Files that say Latin 1 mean the larger set of Windows.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim().trim_matches(['"', '\'']).to_ascii_lowercase().replace('_', "-");
        let name = match name.as_str() {
            "utf8" | "utf-8" | "us-ascii" | "ascii" => return Some(Self::Utf8),
            "utf-16" | "utf-16le" | "unicode" => return Some(Self::Utf16Le),
            "utf-16be" => return Some(Self::Utf16Be),
            "euc-jp" | "x-euc-jp" => return Some(Self::EucJp),
            "iso-8859-1" | "latin1" | "latin-1" | "l1" | "x-cp1252" | "ansi" => "windows-1252",
            "iso-8859-9" | "latin5" | "latin-5" => "windows-1254",
            "iso-8859-8" | "iso-8859-8-i" | "logical" => "windows-1255",
            "iso-8859-6" => "windows-1256",
            "iso-8859-13" => "windows-1257",
            "tis-620" | "iso-8859-11" => "windows-874",
            "cp866" | "866" => "ibm866",
            "gb2312" | "gb18030" | "x-gbk" | "chinese" | "cp936" => "gbk",
            "big5-hkscs" | "cp950" => "big5",
            "shift-jis" | "sjis" | "x-sjis" | "windows-31j" | "cp932" | "ms932" => "shift_jis",
            "ks-c-5601-1987" | "cp949" | "windows-949" | "korean" => "euc-kr",
            "mac" | "x-mac-roman" | "macroman" => "macintosh",
            other => other.strip_prefix("cp").filter(|number| number.starts_with("125")).map_or(other, |number| {
                ONE_BYTE.iter().find(|name| name.strip_prefix("windows-") == Some(number)).copied().unwrap_or(other)
            }),
        };
        let one = ONE_BYTE.iter().position(|&known| known == name).map(Self::OneByte);
        one.or_else(|| TWO_BYTES.iter().position(|&known| known == name).map(Self::TwoBytes))
    }

    /// The text, and how many bytes in it mean nothing.
    pub fn read(self, bytes: &[u8]) -> (String, usize) {
        match self {
            Self::Utf8 => match std::str::from_utf8(bytes) {
                Ok(text) => (text.to_owned(), 0),
                Err(_) => {
                    (String::from_utf8_lossy(bytes).into_owned(), bytes.utf8_chunks().map(|part| part.invalid().len()).sum())
                }
            },
            Self::Utf16Le | Self::Utf16Be => {
                let number = |pair: &[u8]| {
                    let pair = [pair[0], pair[1]];
                    if self == Self::Utf16Le { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
                };
                let mut broken = bytes.len() % 2;
                let letters = char::decode_utf16(bytes.chunks_exact(2).map(number));
                let text =
                    letters.map(|letter| letter.inspect_err(|_| broken += 1).unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
                (text, broken)
            }
            Self::OneByte(_) | Self::TwoBytes(_) | Self::EucJp => {
                let (mut text, mut broken) = (String::with_capacity(bytes.len() + bytes.len() / 4), 0);
                for (letter, _) in self.letters(bytes) {
                    broken += usize::from(letter.is_none());
                    text.push(letter.unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                (text, broken)
            }
        }
    }

    /// Each letter, and whether it took two bytes.
    fn letters(self, bytes: &[u8]) -> impl Iterator<Item = (Option<char>, bool)> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let lead = *bytes.get(at)?;
            at += 1;
            if lead < 0x80 {
                return Some((Some(char::from(lead)), false));
            }
            let pair = |table: usize, pair: Option<(u8, u8)>| pair.and_then(|(lead, trail)| two(table, lead, trail));
            let next = bytes.get(at).map(|&trail| (lead, trail));
            let found = match self {
                Self::OneByte(table) => return Some((one(table, lead), false)),
                Self::TwoBytes(SHIFT_JIS) if (0xA1..=0xDF).contains(&lead) => {
                    return Some((char::from_u32(0xFF61 + u32::from(lead) - 0xA1), false));
                }
                Self::TwoBytes(table) => pair(table, next),
                _ if lead == 0x8E => next.and_then(|(_, kana)| char::from_u32(0xFF61 + u32::from(kana.checked_sub(0xA1)?))),
                _ => pair(SHIFT_JIS, next.and_then(|(lead, trail)| in_shift_jis(lead, trail))),
            };
            at += usize::from(found.is_some());
            Some((found, true))
        })
    }

    /// The bytes of a text, or nothing when a letter in it cannot be written this way.
    pub fn write(self, text: &str) -> Option<Vec<u8>> {
        let pairs = |table: usize| {
            let pairs = (0x81..0xFF).flat_map(|lead| (0x40..0xFF).map(move |trail| (lead, trail)));
            pairs.filter_map(move |(lead, trail)| Some((two(table, lead, trail)?, vec![lead, trail])))
        };
        let known: HashMap<char, Vec<u8>> = match self {
            Self::Utf8 => return Some(text.as_bytes().to_vec()),
            Self::Utf16Le => return Some(text.encode_utf16().flat_map(u16::to_le_bytes).collect()),
            Self::Utf16Be => return Some(text.encode_utf16().flat_map(u16::to_be_bytes).collect()),
            Self::OneByte(table) => (0x80..=0xFF).filter_map(|byte| Some((one(table, byte)?, vec![byte]))).collect(),
            // The first of two places for one letter is the usual one, except in Shift JIS.
            Self::TwoBytes(table) if table != SHIFT_JIS => pairs(table).collect::<Vec<_>>().into_iter().rev().collect(),
            Self::TwoBytes(_) => {
                let kana = (0xA1..=0xDF_u8)
                    .map(|byte| (char::from_u32(0xFF61 + u32::from(byte) - 0xA1).unwrap_or_default(), vec![byte]));
                pairs(SHIFT_JIS).collect::<Vec<_>>().into_iter().rev().chain(kana).collect()
            }
            Self::EucJp => {
                let places = (0xA1..0xFF).flat_map(|lead| (0xA1..0xFF).map(move |trail| (lead, trail)));
                let letter = |(lead, trail)| in_shift_jis(lead, trail).and_then(|(lead, trail)| two(SHIFT_JIS, lead, trail));
                places.filter_map(|place| Some((letter(place)?, vec![place.0, place.1]))).collect()
            }
        };
        let mut bytes = Vec::with_capacity(text.len());
        for letter in text.chars() {
            if letter.is_ascii() { bytes.push(letter as u8) } else { bytes.extend(known.get(&letter)?) }
        }
        Some(bytes)
    }
}

pub const BROKEN_LETTERS: &str = "letters that were broken in the file became a sign of their own";
const GUESSED_LETTERS: &str = "the file does not say how its letters are written, so some may be wrong";

/// A text file, read.
#[derive(Debug)]
pub struct Letters {
    pub text: String,
    pub charset: Charset,
    /// Whether it begins with the mark by which programs know how it is written.
    pub has_mark: bool,
    /// How many letters could not be read.
    pub broken: usize,
    /// Whether the file could as well mean other letters.
    pub is_guess: bool,
}

impl Letters {
    /// What is lost of the letters, or may be.
    pub fn losses(&self) -> impl Iterator<Item = &'static str> {
        [(self.broken > 0, BROKEN_LETTERS), (self.is_guess, GUESSED_LETTERS)]
            .into_iter()
            .filter(|(is_so, _)| *is_so)
            .map(|(_, what)| what)
    }
}

/// Reads the bytes of a text file. `told` is what the file says itself of how it is written, if it does.
pub fn read(bytes: &[u8], told: Option<Charset>) -> Letters {
    let marks: [(&[u8], Charset); 3] =
        [(b"\xEF\xBB\xBF", Charset::Utf8), (b"\xFF\xFE", Charset::Utf16Le), (b"\xFE\xFF", Charset::Utf16Be)];
    let is_utf8 = std::str::from_utf8(bytes).is_ok();
    let marked = marks.into_iter().find(|(mark, _)| bytes.starts_with(mark));
    let (charset, is_guess) = match (marked, unmarked_utf16(bytes), told) {
        (Some((_, charset)), ..) => (charset, false),
        (_, Some(charset), _) => (charset, false),
        _ if is_utf8 => (Charset::Utf8, false),
        (.., Some(charset)) if charset != Charset::Utf8 && charset.read(bytes).1 == 0 => (charset, false),
        _ if is_mostly_utf8(bytes) => (Charset::Utf8, false),
        _ => guess(bytes),
    };
    let rest = &bytes[marked.map_or(0, |(mark, _)| mark.len())..];
    let (text, broken) = charset.read(rest);
    Letters { text, charset, has_mark: marked.is_some(), broken, is_guess }
}

/// The beginning of a text, when only its plain letters matter.
pub fn opened(head: &[u8]) -> String {
    let marked =
        [(b"\xFF\xFE", Charset::Utf16Le), (b"\xFE\xFF", Charset::Utf16Be)].into_iter().find(|(mark, _)| head.starts_with(*mark));
    match marked.map(|(_, charset)| charset).or_else(|| unmarked_utf16(&head[..head.len() / 2 * 2])) {
        Some(charset) => charset.read(head).0.trim_start_matches('\u{FEFF}').to_owned(),
        None => String::from_utf8_lossy(head).trim_start_matches('\u{FEFF}').to_owned(),
    }
}

/// Whether these are letters of two bytes each, though no mark says it.
pub fn is_in_pairs(bytes: &[u8]) -> bool {
    let whole = &bytes[..bytes.len() / 2 * 2];
    unmarked_utf16(whole).is_some_and(|charset| {
        let (text, broken) = charset.read(whole);
        // A last letter can be cut in the middle.
        broken < 2 && !text.contains(|sign: char| sign.is_control() && !"\t\n\r\u{C}".contains(sign))
    })
}

/// In most languages every other byte of such a file is nothing.
fn unmarked_utf16(bytes: &[u8]) -> Option<Charset> {
    let head = &bytes[..bytes.len().min(4096)];
    let empty = |from: usize| head.iter().skip(from).step_by(2).filter(|&&byte| byte == 0).count() * 2;
    let (first, second) = (empty(0), empty(1));
    let is_many = |one: usize, other: usize| one * 10 > head.len() * 3 && other * 20 < head.len();
    match () {
        () if head.len() < 8 || bytes.len() % 2 == 1 => None,
        () if is_many(second, first) => Some(Charset::Utf16Le),
        () if is_many(first, second) => Some(Charset::Utf16Be),
        () => None,
    }
}

/// Such a file was cut, or two files in different letters were joined.
fn is_mostly_utf8(bytes: &[u8]) -> bool {
    let (mut whole, mut broken) = (0, 0);
    for part in bytes.utf8_chunks() {
        whole += part.valid().chars().filter(|letter| !letter.is_ascii()).count();
        broken += usize::from(!part.invalid().is_empty());
    }
    whole >= broken * 4
}

/// Letters beside the plain ones, the most used first, the tables that languages with them were written in, and how much rarer
/// their files are than others.
const LANGUAGES: [(&str, &[usize], f32); 26] = [
    ("ıüşğİçöâîû", &[1, 17], 0.0),
    ("üäöß", &[0, 13, 18, 20, 21], 0.0),
    ("éèàêçùâîôûëïœ", &[0, 13, 18, 20, 21], 0.0),
    ("óíáéñúü¿¡", &[0, 13, 18, 20, 21], 0.0),
    ("ãçáéíõêóúàâôü", &[0, 13, 18, 21], 0.0),
    ("àèìòùé", &[0, 13, 18, 20, 21], 0.0),
    ("äåöéøæ", &[0, 13, 18, 21], 0.0),
    ("íáðéóþöæúý", &[0, 18], 1.0),
    ("ëéïüàèíòóçú·", &[0, 13, 18], 0.5),
    ("łęąóżśćńź", &[2, 10, 19], 0.3),
    ("íáéěžýřčšůúťňďó", &[2, 10, 19], 0.3),
    ("áíéčýžšľťúňôďäóŕĺ", &[2, 10, 19], 0.7),
    ("áéöóőüíúű", &[2, 10, 19], 0.3),
    ("ăîâşţ", &[2, 10], 1.0),
    ("čšžćđ", &[2, 10, 19], 1.0),
    ("оеаинтсрвлкмдпуяыьгзбчйхжшюцщэфъё", &[3, 14, 16, 11], 0.0),
    ("оаинвіетрслкдпмуязьбгчйхцїжєюшщґф", &[3, 15], 0.0),
    ("аоиенртсјвкдулпмзгбњцшћчжхљђфџ", &[3, 11], 0.0),
    ("ατοιενσρκυπμλςηγάέόίδωχήύθφβώξζψϊϋΐΰ", &[4, 12], 0.0),
    ("יוהלאתרבםמשנעדחקפגצטכזןסךץף", &[5], 0.0),
    ("اليةنمروتعبدسفهقكحأجشطصخإزضذثآغئىءظؤیکپچژگ", &[6], 0.0),
    ("ėšųįžūčąę", &[7], 1.0),
    ("āīēšūņļķģžč", &[7], 1.0),
    ("äõüöšž", &[7, 0], 1.5),
    ("đưăơâêôàáèéìíòóùúýãõ", &[8], 3.0),
    ("านรอกเ่้งมยลิวดีทสัตะุปบคห็ืแจพชขใไโผธ์ูำศซภษณถึฐฟฉฮ", &[9], 0.0),
];

/// Signs that texts of every language have.
const SIGNS: &str = "\u{A0}’‘“”„«»–—…•·°€£©®™§±½²³µ×№%";

/// What the texts of a language are made of mostly.
const COMMON: [&str; 4] = [
    "的一是不了在人有我他这中大来上国个到说们为子和你地出道也时年得就那要下以生会自着去之过家学对可她里后小么心多天而能好都然没日于起还发成事只作当想看文无开手十用主行方又如前所本见经头面公同三已老从动两长电业务市产品名价格号期数量北京",
    "的一是不了在人有我他這中大來上國個到說們為子和你地出道也時年得就那要下以生會自著去之過家學對可她里後小麼心多天而能好都然沒日於起還發成事只作當想看文無開手十用主行方又如前所本見經頭面公同三已老從動兩長電業務市產品名價格號期數量臺灣",
    "日一人年大十二本中長出三時行見月後前生五間上東四今金九入学高円子外八六下来気小七山話女北午百書先名川千水半男西電校語土木聞食車何南万毎白天母火右読友左休父雨田会社員番号価格数量商品",
    "이다는을가에의고지하한도은를로서기사리자어나대인시아정수있그스라보일들으부장해원제전상과만주구교여관공조국성신위화비유동경물연중세계적명번호가격량품",
];

/// The logarithm of how likely it is that somebody wrote the letters that `charset` makes of the bytes.
fn likelihood(bytes: &[u8], charset: Charset) -> Option<f32> {
    let letters = charset.letters(bytes).map(|(letter, _)| letter).collect::<Option<Vec<_>>>()?;
    let table = match charset {
        Charset::OneByte(table) => {
            // Windows took the place of the systems before it.
            let is_older = ONE_BYTE[table] == "macintosh";
            let rare = if ONE_BYTE[table].starts_with("windows") { 0.0 } else { 1.5 + 1.5 * f32::from(u8::from(is_older)) };
            let languages = LANGUAGES.iter().filter(|(_, tables, _)| tables.contains(&table));
            return languages.map(|(known, _, rarer)| likelihood_in(&letters, known) - rarer - rare).max_by(f32::total_cmp);
        }
        Charset::TwoBytes(table) => table,
        _ => SHIFT_JIS,
    };
    let one_of = |share: f32, count: usize| (share / count as f32).ln();
    let of = |letter: &char| match *letter {
        letter if letter.is_ascii() => 0.0,
        letter if COMMON[table].contains(letter) => one_of(0.5, COMMON[table].chars().count()),
        '\u{3041}'..='\u{30FF}' if table == SHIFT_JIS => one_of(0.5, 100),
        '、' | '。' | '，' | '：' | '（' | '）' | '「' | '」' | '！' | '？' | '・' | '\u{FF61}'..='\u{FF9F}' => -6.0,
        '\u{AC00}'..='\u{D7A3}' if table == 3 => one_of(0.4, 2000),
        '\u{4E00}'..='\u{9FFF}' if table != 3 => one_of(0.5, 6000),
        _ => -14.0,
    };
    Some(letters.iter().map(of).sum())
}

/// In every language the letters get rarer in about the same way from the most used one to the last.
fn likelihood_in(letters: &[char], known: &str) -> f32 {
    const FALL: f32 = 3.5;
    const SIGN: f32 = -4.5;
    const FOREIGN: f32 = -8.0;
    let known: Vec<char> = known.chars().collect();
    let count = known.len() as f32;
    let first = (FALL / count / (1.0 - (-FALL).exp())).ln();
    let is_latin = known.iter().all(|&letter| letter < '\u{250}');
    let is_known = |letter: char| known.contains(&letter);
    let mut sum = 0.0;
    for word in letters.split(|letter| letter.is_ascii() && !letter.is_alphabetic()) {
        let foreign = word.iter().filter(|letter| !letter.is_ascii()).count();
        if foreign == 0 {
            continue;
        }
        let is_small = |at: usize| word.get(at).is_some_and(|letter| letter.is_lowercase());
        for (at, &letter) in word.iter().enumerate().filter(|(_, letter)| !letter.is_ascii()) {
            let small = letter.to_lowercase().next().unwrap_or(letter);
            let rank = known.iter().position(|&other| other == letter || other == small);
            let is_edge = at == 0 || at + 1 == word.len();
            sum += match rank {
                Some(rank) => first - FALL * rank as f32 / count,
                None if SIGNS.contains(letter) && (is_edge || letter == '’') => SIGN,
                None => FOREIGN,
            };
            // Inside a word no capital letter stands beside a small one.
            if at > 0 && letter.is_uppercase() && (is_small(at - 1) || is_small(at + 1)) {
                sum -= 4.0;
            }
        }
        let plain = word.len() - foreign;
        let is_mixed = if is_latin { foreign > plain + 2 } else { plain > 0 && word.iter().any(|&letter| is_known(letter)) };
        sum -= if is_mixed { 2.0 * foreign as f32 } else { 0.0 };
    }
    sum
}

/// The charset whose letters make the most sense, and whether another one would make almost as much.
fn guess(bytes: &[u8]) -> (Charset, bool) {
    const ENOUGH: usize = 1 << 15;
    /// Twenty times as likely.
    const SURE: f32 = 3.0;
    let mut sample = Vec::new();
    for line in bytes.split_inclusive(|&byte| byte == b'\n').filter(|line| !line.is_ascii()) {
        sample.extend(&line[..line.len().min(ENOUGH + 1)]);
        if sample.len() > ENOUGH {
            break;
        }
    }
    if sample.len() > ENOUGH {
        // A letter of two bytes must not be cut.
        sample.truncate(sample.iter().take(ENOUGH).rposition(u8::is_ascii).map_or(ENOUGH, |at| at + 1));
    }
    let all = (0..ONE_BYTE.len()).map(Charset::OneByte).chain((0..TWO_BYTES.len()).map(Charset::TwoBytes));
    let all = all.chain([Charset::EucJp]);
    let mut found: Vec<_> = all.filter_map(|charset| Some((charset, likelihood(&sample, charset)?))).collect();
    found.sort_by(|one, other| other.1.total_cmp(&one.1));
    let Some(&(best, most)) = found.first() else { return (Charset::OneByte(0), true) };
    let text = best.read(&sample).0;
    let mut others = found[1..].iter().take_while(|(_, other)| most - other < SURE);
    (best, others.any(|(other, _)| other.read(&sample).0 != text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXTS: [(&str, &[&str]); 23] = [
        ("Işıklı tabela, ölçü ve çağrı: ŞİŞLİ Ğ", &["windows-1254", "cp857"]),
        ("Kaş;Çiçekçi;İzmir\r\n", &["windows-1254", "cp857"]),
        ("Şehir\r\nMuğla\r\nİstanbul", &["windows-1254", "cp857"]),
        ("Grüße aus Köln, schöne Straße", &["windows-1252", "cp850", "cp437", "macintosh"]),
        ("L’été à la forêt, garçon et cœur", &["windows-1252", "macintosh"]),
        ("El niño comió jamón, ¿qué más?", &["windows-1252", "cp850"]),
        ("São Paulo, informações e ações", &["windows-1252"]),
        ("Zażółć gęślą jaźń, Łódź", &["windows-1250", "iso-8859-2", "cp852"]),
        ("Příliš žluťoučký kůň úpěl ďábelské ódy", &["windows-1250", "iso-8859-2", "cp852"]),
        ("Árvíztűrő tükörfúrógép", &["windows-1250", "iso-8859-2"]),
        ("Съешь ещё этих мягких французских булок", &["windows-1251", "koi8-r", "ibm866"]),
        ("Їжак і ґанок у Києві", &["windows-1251", "koi8-u"]),
        ("Καλημέρα κόσμε, τι κάνεις", &["windows-1253", "iso-8859-7"]),
        ("שלום עולם, מה שלומך", &["windows-1255"]),
        ("مرحبا بالعالم كيف حالك", &["windows-1256"]),
        ("Įlinkdama fechtuotojo špaga sublykčiojusi pragręžė", &["windows-1257"]),
        ("สวัสดีชาวโลก", &["windows-874"]),
        ("产品名称,价格,数量\n北京的电话号码", &["gbk"]),
        ("產品名稱,價格,數量\n這個電話號碼是臺灣的", &["big5"]),
        ("商品名、価格、数量。これは日本語です", &["shift_jis", "euc-jp"]),
        ("상품명, 가격, 수량 안녕하세요 이것은 한국어입니다", &["euc-kr"]),
        ("Þetta er íslenska með ð og þ", &["windows-1252"]),
        ("Mājas ēka šķūnis ģimene", &["windows-1257"]),
    ];

    #[test]
    fn older_letters_are_known_by_looking() {
        for (text, charsets) in TEXTS {
            for name in charsets {
                let charset = Charset::named(name).unwrap();
                let bytes = charset.write(text).unwrap_or_else(|| panic!("{name} cannot write {text}"));
                let read = read(&bytes, None);
                assert_eq!(read.text, text, "{name} was taken for {}", read.charset.name());
                assert_eq!(charset.write(&read.text).unwrap(), bytes);
            }
        }
    }

    #[test]
    fn marks_and_utf16_are_known() {
        let text = "Ağaç;Дом;樹\n";
        for charset in [Charset::Utf8, Charset::Utf16Le, Charset::Utf16Be] {
            let bytes = charset.write(&format!("\u{FEFF}{text}")).unwrap();
            let found = read(&bytes, None);
            assert_eq!((found.text.as_str(), found.charset, found.has_mark), (text, charset, true));
        }
        for charset in [Charset::Utf16Le, Charset::Utf16Be] {
            let found = read(&charset.write("Ad;Soyad\nIşık;Çelik\n").unwrap(), None);
            assert_eq!((found.text.as_str(), found.has_mark), ("Ad;Soyad\nIşık;Çelik\n", false));
        }
    }

    #[test]
    fn a_broken_letter_does_not_change_the_others() {
        let mut bytes = "Işık, ağaç, çiçek ve öğün".as_bytes().to_vec();
        bytes.push(0xC4);
        let found = read(&bytes, None);
        assert_eq!((found.charset, found.broken), (Charset::Utf8, 1));
        assert!(found.text.starts_with("Işık, ağaç"));
        assert_eq!(read(b"", None).text, "");
        assert_eq!(read(&[0xFF, 0xFE, 0x41], None).broken, 1);
    }

    #[test]
    fn what_a_file_says_of_itself_counts() {
        let bytes = Charset::named("iso-8859-9").unwrap().write("ışık").unwrap();
        assert_eq!(read(&bytes, Charset::named("ISO-8859-9")).text, "ışık");
        assert_eq!(Charset::named("cp1251").map(Charset::name), Some("windows-1251"));
        assert_eq!(Charset::named("klingon"), None);
    }
}
