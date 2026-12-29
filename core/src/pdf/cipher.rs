//! PDF files that are encrypted and still open without a password: their owner keeps others from changing them, not from
//! reading them. What is made of them stays as protected as they are.

use crate::pdf::digest::{md5, sha_256, sha_384, sha_512};
use crate::pdf::file::File;
use crate::pdf::object::{Dict, Object, Parser};
use crate::pdf::write::put_string;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Plain,
    Rc4,
    Aes128,
    Aes256,
}

#[derive(Clone)]
pub struct Cipher {
    key: Vec<u8>,
    strings: Way,
    streams: Way,
    /// Whether the notes about the file are encrypted like everything else.
    hides_notes: bool,
    pub lock: Lock,
}

/// What a file says of its protection.
#[derive(Clone, Debug)]
pub struct Lock {
    version: i32,
    revision: i32,
    /// Bytes of the key.
    length: usize,
    owner: Vec<u8>,
    user: Vec<u8>,
    /// In new files the key, as the owner's password opens it and as none does.
    wrapped: [Vec<u8>; 2],
    /// What everybody may do, bit by bit.
    rights: i32,
    id: Vec<u8>,
    hides_notes: bool,
    way: Way,
}

impl Lock {
    const PRINTS: i32 = 1 << 2;
    const CHANGES: i32 = 1 << 3;
    const COPIES: i32 = 1 << 4;
    const NOTES: i32 = 1 << 5;
    /// Told apart since the third revision: filling in and taking pages apart, and fine prints.
    const SOME_CHANGES: i32 = 1 << 8 | 1 << 10;
    const FINE_PRINTS: i32 = 1 << 11;
    const ALL: i32 = Self::PRINTS | Self::CHANGES | Self::COPIES | Self::NOTES | Self::SOME_CHANGES | Self::FINE_PRINTS;

    /// The rights as the third revision tells them.
    fn allows(&self) -> i32 {
        if self.revision > 2 {
            return self.rights;
        }
        let also = |right: i32, others: i32| if self.rights & right == 0 { 0 } else { others };
        let told = self.rights & !Self::SOME_CHANGES & !Self::FINE_PRINTS;
        told | also(Self::CHANGES, Self::SOME_CHANGES) | also(Self::PRINTS, Self::FINE_PRINTS)
    }

    pub fn lets_copy(&self) -> bool {
        self.rights & Self::COPIES != 0
    }

    pub fn lets_everything(&self) -> bool {
        self.allows() & Self::ALL == Self::ALL
    }

    /// Whether nothing is allowed here that the other forbids.
    pub fn is_as_strict_as(&self, other: &Self) -> bool {
        self.allows() & !other.allows() & Self::ALL == 0
    }

    /// Allows only what all of them allow.
    fn joined<'a>(self, others: impl Iterator<Item = &'a Self>) -> Self {
        Self { rights: others.fold(self.rights, |rights, other| rights & other.allows()), ..self }
    }
}

/// What takes the place of a password, or fills one up.
const NO_PASSWORD: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08, 0x2e, 0x2e, 0x00, 0xb6, 0xd0,
    0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

impl Cipher {
    /// `None` when the file asks for a password, or is protected in a way of its own.
    pub fn read(file: &File) -> Option<Self> {
        let dict = file.dict(file.trailer().get("Encrypt"));
        let number = |key: &str| file.entry(&dict, key).number();
        let bytes = |key: &str| file.entry(&dict, key).string().map(<[u8]>::to_vec);
        if file.entry(&dict, "Filter").name() != Some("Standard") {
            return None;
        }
        let (version, revision) = (number("V").unwrap_or(0.0) as i32, number("R")? as i32);
        let (owner, user, rights) = (bytes("O")?, bytes("U")?, number("P")? as i64 as i32);
        let hides_notes = file.entry(&dict, "EncryptMetadata") != Object::Bool(false);
        let [strings, streams] = match version {
            1 | 2 => [Way::Rc4; 2],
            4 | 5 => ["StrF", "StmF"].map(|key| way(file, &dict, key)),
            _ => return None,
        };
        let length = match (version, number("Length")) {
            (1, _) => 5,
            (4, _) => 16,
            (5, _) => 32,
            (_, Some(bits)) => (bits / 8.0).clamp(5.0, 16.0) as usize,
            _ => 5,
        };
        let ids = file.entry(file.trailer(), "ID");
        let id = ids.array().and_then(|ids| ids.first()).map(|id| file.resolve(id));
        let id = id.as_ref().and_then(Object::string).unwrap_or_default().to_vec();
        let wrapped = ["OE", "UE"].map(|key| bytes(key).unwrap_or_default());
        let way = if streams == Way::Plain { strings } else { streams };
        let lock = Lock { version, revision, length, owner, user, wrapped, rights, id, hides_notes, way };
        let key = match revision {
            2..=4 => lock.old_key().filter(|key| lock.old_sum(key).get(..16) == lock.user.get(..16))?,
            5 | 6 => new_key(revision, &lock.user, &lock.wrapped[1])?,
            _ => return None,
        };
        Some(Self { key, strings, streams, hides_notes, lock })
    }

    /// An object as it reads without encryption.
    pub fn open(&self, object: Object, number: u32, generation: u32) -> Object {
        let inner = |object: &Object| self.open(object.clone(), number, generation);
        match object {
            Object::String(bytes) => Object::String(self.undo(self.strings, &bytes, number, generation).into()),
            Object::Array(items) => Object::Array(items.iter().map(inner).collect()),
            Object::Dict(dict) => Object::Dict(Dict::new(dict.iter().map(|(key, value)| (key.clone(), inner(value))).collect())),
            other => other,
        }
    }

    pub fn open_stream(&self, dict: &Dict, bytes: &[u8], number: u32, generation: u32) -> Vec<u8> {
        let kind = dict.get("Type").and_then(Object::name);
        let filter = dict.get("Filter").and_then(|filter| filter.name().or_else(|| filter.array()?.first()?.name()));
        // A filter of its own says that it is not encrypted; no program writes another one there.
        let is_plain = kind == Some("XRef") || filter == Some("Crypt") || kind == Some("Metadata") && !self.hides_notes;
        self.undo(if is_plain { Way::Plain } else { self.streams }, bytes, number, generation)
    }

    fn undo(&self, way: Way, bytes: &[u8], number: u32, generation: u32) -> Vec<u8> {
        let of_object = |salt: &[u8]| of_object(&self.key, number, generation, salt);
        match way {
            Way::Plain => bytes.to_vec(),
            Way::Rc4 => rc4(&of_object(&[]), bytes),
            Way::Aes128 => unchained(&of_object(b"sAlT"), bytes),
            Way::Aes256 => unchained(&self.key, bytes),
        }
    }
}

/// How the crypt filter that `key` names encrypts.
fn way(file: &File, dict: &Dict, key: &str) -> Way {
    let filters = file.dict(dict.get("CF"));
    let name = file.entry(dict, key);
    let filter = file.dict(name.name().and_then(|name| filters.get(name)));
    match file.entry(&filter, "CFM").name() {
        Some("V2") => Way::Rc4,
        Some("AESV2") => Way::Aes128,
        Some("AESV3") => Way::Aes256,
        _ => Way::Plain,
    }
}

/// How files before PDF 2.0 do it.
impl Lock {
    /// The key when nobody gives a password.
    fn old_key(&self) -> Option<Vec<u8>> {
        let notes: &[u8] = if self.revision == 4 && !self.hides_notes { &[0xff; 4] } else { &[] };
        let start = [&NO_PASSWORD[..], self.owner.get(..32)?, &self.rights.to_le_bytes(), &self.id, notes].concat();
        let mut key = md5(&start)[..self.length].to_vec();
        for _ in 0..if self.revision == 2 { 0 } else { 50 } {
            key = md5(&key)[..self.length].to_vec();
        }
        Some(key)
    }

    /// By which programs see that the key is the right one.
    fn old_sum(&self, key: &[u8]) -> Vec<u8> {
        if self.revision == 2 {
            return rc4(key, &NO_PASSWORD);
        }
        let mut sum = md5(&[&NO_PASSWORD[..], &self.id].concat()).to_vec();
        for round in 0..20 {
            sum = rc4(&key.iter().map(|byte| byte ^ round).collect::<Vec<_>>(), &sum);
        }
        // The rest may be anything.
        sum.resize(32, 0);
        sum
    }
}

/// Encrypts a new file as the lock says. The owner's password opens it as it opened the old one.
pub struct Guard {
    key: Vec<u8>,
    pub lock: Lock,
}

impl Guard {
    /// As strict as all of these together; none when there are none.
    pub fn of(all: &[Cipher]) -> Option<Self> {
        // The later ones can forbid more.
        let first = all.iter().max_by_key(|cipher| cipher.lock.revision)?;
        Some(Self::new(first, first.lock.clone().joined(all.iter().map(|cipher| &cipher.lock))))
    }

    fn new(cipher: &Cipher, mut lock: Lock) -> Self {
        let mut key = cipher.key.clone();
        if lock.revision < 5
            && let Some(own) = lock.old_key()
        {
            lock.user = lock.old_sum(&own);
            key = own;
        }
        Self { key, lock }
    }

    /// The first half of the name of the file, which the key was made of.
    pub fn id(&self) -> &[u8] {
        &self.lock.id
    }

    /// The dictionary that tells programs how to open the file.
    pub fn told(&self) -> Vec<u8> {
        let Lock { version, revision, length, ref owner, ref user, ref wrapped, rights, hides_notes, way, .. } = self.lock;
        let head = format!("<</Filter/Standard/V {version}/R {revision}/P {rights}/Length {}/O", length * 8);
        let mut told = head.into_bytes();
        put_string(owner, &mut told);
        told.extend(b"/U");
        put_string(user, &mut told);
        if version >= 4 {
            let method = match way {
                Way::Rc4 => "V2",
                Way::Aes256 => "AESV3",
                Way::Plain | Way::Aes128 => "AESV2",
            };
            let filter = format!("/CF<</StdCF<</AuthEvent/DocOpen/CFM/{method}/Length {length}>>>>/StmF/StdCF/StrF/StdCF");
            told.extend(filter.as_bytes());
            told.extend(format!("/EncryptMetadata {hides_notes}").as_bytes());
        }
        if version >= 5 {
            for (key, bytes) in ["/OE", "/UE"].iter().zip(wrapped) {
                told.extend(key.as_bytes());
                put_string(bytes, &mut told);
            }
            let mut sum = [0xff; 16];
            sum[..4].copy_from_slice(&rights.to_le_bytes());
            sum[8..12].copy_from_slice(if hides_notes { b"Tadb" } else { b"Fadb" });
            Aes::new(&self.key).encrypt(&mut sum);
            told.extend(b"/Perms");
            put_string(&sum, &mut told);
        }
        told.extend(b">>");
        told
    }

    /// The entries of a stream and its data as they stand in the file.
    pub fn close(&self, entries: &[u8], data: &[u8], number: u32) -> (Vec<u8>, Vec<u8>) {
        let has = |entry: &[u8]| entries.windows(entry.len()).any(|part| part == entry);
        let is_plain = has(b"/Crypt") || !self.lock.hides_notes && has(b"/Type/Metadata");
        let data = if is_plain { data.to_vec() } else { self.hide(data, number) };
        let (mut closed, mut from) = (Vec::with_capacity(entries.len()), 0);
        while let Some(at) = entries[from..].iter().position(|byte| matches!(byte, b'(' | b'<')).map(|at| from + at) {
            closed.extend(&entries[from..at]);
            let mut parser = Parser::file(entries, at);
            if entries[at..].starts_with(b"<<") {
                parser.at = at + 2;
                closed.extend(b"<<");
            } else if let Some(Object::String(bytes)) = parser.object() {
                put_string(&self.hide(&bytes, number), &mut closed);
            }
            from = parser.at;
        }
        closed.extend(&entries[from..]);
        (closed, data)
    }

    fn hide(&self, bytes: &[u8], number: u32) -> Vec<u8> {
        // Another start for all that differs, or equal beginnings would show.
        let start = || md5(&[&self.key[..], &number.to_le_bytes(), &md5(bytes)].concat());
        match self.lock.way {
            Way::Rc4 => rc4(&of_object(&self.key, number, 0, &[]), bytes),
            Way::Aes256 => chained(&self.key, start(), bytes),
            Way::Plain | Way::Aes128 => chained(&of_object(&self.key, number, 0, b"sAlT"), start(), bytes),
        }
    }
}

/// The key for one object.
fn of_object(key: &[u8], number: u32, generation: u32, salt: &[u8]) -> Vec<u8> {
    let place = [&number.to_le_bytes()[..3], &generation.to_le_bytes()[..2], salt].concat();
    md5(&[key, &place].concat())[..(key.len() + 5).min(16)].to_vec()
}

fn new_key(revision: i32, user: &[u8], wrapped: &[u8]) -> Option<Vec<u8>> {
    let (wanted, salts) = (user.get(..32)?, user.get(32..48)?);
    let sum = |salt: &[u8]| if revision == 5 { sha_256(salt) } else { long_sum(salt) };
    if sum(&salts[..8]) != wanted {
        return None;
    }
    let aes = Aes::new(&sum(&salts[8..]));
    Some(aes.unchain([0; 16], wrapped.get(..32)?))
}

/// The slow sum of PDF 2.0 for a password without letters.
fn long_sum(salt: &[u8]) -> Vec<u8> {
    let mut key = sha_256(salt);
    let mut round = 0;
    loop {
        let start = <[u8; 16]>::try_from(&key[16..32]).unwrap_or_default();
        let mixed = Aes::new(&key[..16]).chain(start, &key.repeat(64));
        key = match mixed[..16].iter().map(|byte| u32::from(*byte)).sum::<u32>() % 3 {
            0 => sha_256(&mixed),
            1 => sha_384(&mixed),
            _ => sha_512(&mixed),
        };
        round += 1;
        if round >= 64 && mixed.last().is_none_or(|last| i32::from(*last) <= round - 32) {
            key.truncate(32);
            return key;
        }
    }
}

fn rc4(key: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut state: [u8; 256] = std::array::from_fn(|at| at as u8);
    let mut other = 0_u8;
    for at in 0..256 {
        other = other.wrapping_add(state[at]).wrapping_add(key[at % key.len()]);
        state.swap(at, other.into());
    }
    let (mut at, mut other) = (0_u8, 0_u8);
    let undo = |byte: &u8| {
        at = at.wrapping_add(1);
        other = other.wrapping_add(state[usize::from(at)]);
        state.swap(at.into(), other.into());
        byte ^ state[usize::from(state[usize::from(at)].wrapping_add(state[usize::from(other)]))]
    };
    bytes.iter().map(undo).collect()
}

/// Undoes AES as PDF files use it: a start of 16 bytes in front, and filled up at the end.
fn unchained(key: &[u8], bytes: &[u8]) -> Vec<u8> {
    let Some((start, rest)) = bytes.split_first_chunk::<16>() else { return Vec::new() };
    let mut plain = Aes::new(key).unchain(*start, rest);
    let filling = plain.last().map_or(0, |last| usize::from(*last));
    if (1..=16).contains(&filling) {
        plain.truncate(plain.len().saturating_sub(filling));
    }
    plain
}

fn chained(key: &[u8], start: [u8; 16], bytes: &[u8]) -> Vec<u8> {
    let filling = 16 - bytes.len() % 16;
    let filled = [bytes, &vec![filling as u8; filling]].concat();
    [&start[..], &Aes::new(key).chain(start, &filled)].concat()
}

/// The table of AES and the way back.
const fn boxes() -> ([u8; 256], [u8; 256]) {
    let (mut there, mut back) = ([0; 256], [0; 256]);
    let (mut up, mut down) = (1_u8, 1_u8);
    loop {
        // Times three, and divided by three.
        up = up ^ doubled(up);
        down ^= down << 1;
        down ^= down << 2;
        down ^= down << 4;
        if down & 0x80 != 0 {
            down ^= 0x09;
        }
        let value = down ^ down.rotate_left(1) ^ down.rotate_left(2) ^ down.rotate_left(3) ^ down.rotate_left(4) ^ 0x63;
        there[up as usize] = value;
        back[value as usize] = up;
        if up == 1 {
            break;
        }
    }
    there[0] = 0x63;
    back[0x63] = 0;
    (there, back)
}

const fn doubled(byte: u8) -> u8 {
    (byte << 1) ^ if byte & 0x80 != 0 { 0x1b } else { 0 }
}

/// What a byte adds to its column when columns are mixed, there and back.
const fn mixes() -> ([u32; 256], [u32; 256]) {
    let (mut there, mut back) = ([0; 256], [0; 256]);
    let mut at = 0;
    while at < 256 {
        let one = at as u8;
        let two = doubled(one);
        let four = doubled(two);
        let eight = doubled(four);
        there[at] = u32::from_le_bytes([two, one, one, two ^ one]);
        back[at] = u32::from_le_bytes([eight ^ four ^ two, eight ^ one, eight ^ four ^ one, eight ^ two ^ one]);
        at += 1;
    }
    (there, back)
}

static BOXES: ([u8; 256], [u8; 256]) = boxes();
static MIXES: ([u32; 256], [u32; 256]) = mixes();

struct Aes {
    rounds: Vec<[u8; 16]>,
}

fn add(block: &mut [u8; 16], other: &[u8; 16]) {
    block.iter_mut().zip(other).for_each(|(byte, other)| *byte ^= other);
}

fn mix(block: &mut [u8; 16], table: &[u32; 256]) {
    for column in block.chunks_exact_mut(4) {
        let of_byte = |(row, byte): (u32, &u8)| table[usize::from(*byte)].rotate_left(8 * row);
        let mixed = (0..).zip(column.iter()).map(of_byte).fold(0, |sum, part| sum ^ part);
        column.copy_from_slice(&mixed.to_le_bytes());
    }
}

impl Aes {
    /// The key has 16 or 32 bytes.
    fn new(key: &[u8]) -> Self {
        let length = key.len() / 4;
        let mut words: Vec<[u8; 4]> = key.chunks_exact(4).map(|word| [word[0], word[1], word[2], word[3]]).collect();
        let mut constant = 1;
        for at in length..4 * (length + 7) {
            let mut word = words[at - 1];
            if at % length == 0 {
                word.rotate_left(1);
                word = word.map(|byte| BOXES.0[usize::from(byte)]);
                word[0] ^= constant;
                constant = doubled(constant);
            } else if length > 6 && at % length == 4 {
                word = word.map(|byte| BOXES.0[usize::from(byte)]);
            }
            let before = words[at - length];
            words.push(std::array::from_fn(|row| before[row] ^ word[row]));
        }
        Self { rounds: words.chunks_exact(4).map(|four| std::array::from_fn(|at| four[at / 4][at % 4])).collect() }
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        let last = self.rounds.len() - 1;
        add(block, &self.rounds[0]);
        for (at, key) in self.rounds.iter().enumerate().skip(1) {
            // Each row moves by its number.
            *block = std::array::from_fn(|place| BOXES.0[usize::from(block[(place + 4 * (place % 4)) % 16])]);
            if at < last {
                mix(block, &MIXES.0);
            }
            add(block, key);
        }
    }

    fn decrypt(&self, block: &mut [u8; 16]) {
        let last = self.rounds.len() - 1;
        for (at, key) in self.rounds.iter().enumerate().skip(1).rev() {
            add(block, key);
            if at < last {
                mix(block, &MIXES.1);
            }
            *block = std::array::from_fn(|place| BOXES.1[usize::from(block[(place + 12 * (place % 4)) % 16])]);
        }
        add(block, &self.rounds[0]);
    }

    /// Whole blocks only, each mixed with the one before it.
    fn chain(&self, mut before: [u8; 16], bytes: &[u8]) -> Vec<u8> {
        let mut made = Vec::with_capacity(bytes.len());
        for block in bytes.as_chunks().0 {
            add(&mut before, block);
            self.encrypt(&mut before);
            made.extend(before);
        }
        made
    }

    fn unchain(&self, mut before: [u8; 16], bytes: &[u8]) -> Vec<u8> {
        let mut made = Vec::with_capacity(bytes.len());
        for block in bytes.as_chunks().0 {
            let mut plain = *block;
            self.decrypt(&mut plain);
            add(&mut plain, &before);
            before = *block;
            made.extend(plain);
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gives_what_its_standard_says() {
        let plain: [u8; 16] = std::array::from_fn(|at| at as u8 * 0x11);
        for (length, sum) in [
            (16, [0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a]),
            (32, [0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49, 0x60, 0x89]),
        ] {
            let aes = Aes::new(&(0..length).collect::<Vec<_>>());
            let mut block = plain;
            aes.encrypt(&mut block);
            assert_eq!(block, sum);
            aes.decrypt(&mut block);
            assert_eq!(block, plain);
        }
    }

    #[test]
    fn rc4_gives_what_is_known_of_it() {
        assert_eq!(rc4(b"Key", b"Plaintext"), [0xbb, 0xf3, 0x16, 0xe8, 0xd9, 0x40, 0xaf, 0x0a, 0xd3]);
    }

    fn lock(version: i32, revision: i32, length: usize, way: Way, rights: i32) -> Cipher {
        let lock = Lock {
            version,
            revision,
            length,
            owner: vec![7; 48],
            user: vec![9; 48],
            wrapped: [vec![1; 32], vec![2; 32]],
            rights,
            id: b"name".to_vec(),
            hides_notes: true,
            way,
        };
        Cipher { key: vec![3; length], strings: way, streams: way, hides_notes: true, lock }
    }

    #[test]
    fn what_a_guard_hides_reads_the_same() {
        for (version, revision, length, way) in
            [(1, 2, 5, Way::Rc4), (2, 3, 16, Way::Rc4), (4, 4, 16, Way::Aes128), (5, 6, 32, Way::Aes256)]
        {
            let cipher = lock(version, revision, length, way, 0);
            let guard = Guard::of(std::slice::from_ref(&cipher)).unwrap();
            let (entries, data) = guard.close(br"/Kind<</Of(a\(b)>>/Id<4142>/Size 3", b"some data", 12);
            assert_ne!(data, b"some data");
            let cipher = Cipher { key: guard.key.clone(), ..cipher };
            assert_eq!(cipher.undo(way, &data, 12, 0), b"some data");
            let entries = [b"<<", &entries[..], b">>"].concat();
            let told = cipher.open(Parser::file(&entries, 0).object().unwrap(), 12, 0);
            let told = told.dict().unwrap();
            assert_eq!(told["Id"].string(), Some(&b"AB"[..]));
            assert_eq!(told["Kind"].dict().unwrap()["Of"].string(), Some(&b"a(b"[..]));
            assert_eq!(told["Size"].number(), Some(3.0));
        }
    }

    #[test]
    fn files_together_allow_what_each_of_them_allows() {
        let no_prints = lock(4, 4, 16, Way::Aes128, !Lock::PRINTS & !Lock::FINE_PRINTS);
        let old = lock(1, 2, 5, Way::Rc4, !Lock::CHANGES);
        assert!(!no_prints.lock.lets_everything() && !old.lock.lets_everything());
        let both = Guard::of(&[old.clone(), no_prints.clone()]).unwrap().lock;
        assert_eq!(both.revision, 4);
        assert!(both.is_as_strict_as(&old.lock) && both.is_as_strict_as(&no_prints.lock));
        assert!(!old.lock.is_as_strict_as(&no_prints.lock));
        assert!(both.lets_copy());
        assert!(Guard::of(&[]).is_none());
    }

    #[test]
    fn broken_bytes_do_no_harm() {
        assert!(unchained(&[0; 16], &[1; 15]).is_empty());
        assert!(unchained(&[0; 16], &[1; 40]).len() <= 16);
    }
}
