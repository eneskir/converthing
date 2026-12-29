//! Finds names, addresses and numbers of people in the words of pages. It would rather find too much: what it marks is looked
//! at before anything is covered, and what it misses is not.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::pdf::Area;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    Name,
    Address,
    Email,
    Phone,
    Account,
    Date,
    /// What the user asked for.
    Own,
}

/// A word of a page and the box it fills. Down is more.
#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub area: Area,
}

/// The words beside each other, from left to right.
pub type Line = Vec<Word>;

/// Words of one line.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub page: usize,
    pub line: usize,
    pub words: Range<usize>,
}

/// One thing that was found. An address can have several lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Find {
    pub what: What,
    pub spots: Vec<Spot>,
}

const FIRST_NAMES: &str = include_str!("first-names.txt");

/// Before the name of a person.
const TITLES: &str = "mr mrs ms miss mx dr prof professor doctor bay bayan sn sayın av avukat doç uzm op müh herr herrn frau \
sr sra srta señor señora señorita don doña d monsieur madame mademoiselle mme mlle me maître senhor senhora sr. sra. dona dom dr. dra dra.";
const GREETINGS: &str = "dear hello hi sayın sevgili merhaba liebe lieber geehrte geehrter guten hallo estimado estimada \
querido querida hola cher chère bonjour prezado prezada caro cara olá";
/// Behind a greeting, but nobody's name.
const NOBODY: &str = "sir madam sirs customer customers team all colleague colleagues friend friends yetkili yetkililer müşterimiz \
müşterilerimiz arkadaşlar ekip damen herren kunde kunden kollegen team cliente clientes equipo amigo amigos señores todos tous \
client cliente clientes equipe équipe senhores tag morgen abend there everyone";
const CLOSINGS: &[&str] = &[
    "kind regards",
    "best regards",
    "warm regards",
    "regards",
    "sincerely",
    "yours sincerely",
    "yours faithfully",
    "yours truly",
    "best wishes",
    "many thanks",
    "saygılarımla",
    "saygılarımızla",
    "sevgiler",
    "sevgilerimle",
    "iyi çalışmalar",
    "mit freundlichen grüßen",
    "mit freundlichem gruß",
    "freundliche grüße",
    "viele grüße",
    "beste grüße",
    "hochachtungsvoll",
    "atentamente",
    "saludos",
    "un saludo",
    "saludos cordiales",
    "cordialement",
    "bien cordialement",
    "sincères salutations",
    "atenciosamente",
    "cumprimentos",
    "melhores cumprimentos",
    "com os melhores cumprimentos",
    "cordialmente",
    "with kind regards",
    "with best regards",
    "此致",
    "敬上",
];
const NAME_LABELS: &[&str] = &[
    "name",
    "full name",
    "first name",
    "last name",
    "surname",
    "customer name",
    "patient",
    "patient name",
    "ad",
    "adı",
    "ad soyad",
    "adı soyadı",
    "adı ve soyadı",
    "soyadı",
    "soyad",
    "müşteri adı",
    "hasta",
    "vorname",
    "nachname",
    "familienname",
    "nombre",
    "apellido",
    "apellidos",
    "nombre y apellidos",
    "nom",
    "prénom",
    "nom et prénom",
    "nome",
    "sobrenome",
    "apelido",
    "nome completo",
    "姓名",
    "名字",
    "attn",
    "attention",
    "z.hd",
    "dikkatine",
    "signed by",
    "imza",
];
/// Parts of a name that are written small.
const BETWEEN: &str = "van von der den de da do dos das del della di la le el al bin ibn ben ter zu und y e";
const PHONE_LABELS: &str = "tel telefon telefonu phone mobile cell call fax faks gsm cep whatsapp handy mobil fon téléphone tél \
portable teléfono móvil celular telefone telemóvel telf t f m p ph 电话 手机 传真";
const ACCOUNT_LABELS: &str = "account acct iban konto kontonummer hesap hesabı hesaba cuenta compte conta 账号 账户 card karte kart \
kredi tarjeta carte cartão id identity kimlik tc tckn vkn vergi tax steuer steuernummer ssn social passport pasaport pass \
reisepass pasaporte passeport passaporte dni nie nif cpf cnpj siret siren tva vat ust-idnr insurance sigorta versicherung \
customer müşteri kunde kundennummer cliente client policy poliçe licence license ehliyet führerschein 身份证 护照";
const STREETS: &str = "street st road rd avenue ave lane ln drive dr boulevard blvd square sq court ct close crescent terrace \
way place pl parkway highway hwy cadde caddesi cad cd sokak sokağı sok sk mahalle mahallesi mah bulvar bulvarı blv bulv apt \
apartmanı sitesi blok kat daire strasse str weg allee platz gasse ring ufer damm calle avenida avda av plaza paseo carrer camino \
carretera ronda rue chemin quai impasse place route allée cours rua travessa praça largo alameda estrada rodovia";
/// Of these a word can also be only the end.
const STREET_ENDS: &[&str] = &["strasse", "straße", "str", "weg", "allee", "platz", "gasse", "damm", "ufer", "ring"];
/// Words with a number behind them that say that no street is meant.
const MONTHS: &str = "january february march april may june july august september october november december jan feb mar apr jun jul \
aug sep sept oct nov dec ocak şubat mart nisan mayıs haziran temmuz ağustos eylül ekim kasım aralık januar jänner februar märz \
mai juni juli oktober dezember enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre janvier \
février mars avril juin juillet août septembre octobre novembre décembre janeiro fevereiro março maio junho julho setembro \
outubro novembro dezembro";
const MONEY: &[&str] = &["€", "$", "£", "₺", "¥", "tl", "try", "eur", "usd", "gbp", "euro", "lira", "元"];
/// First parts of addresses that belong to nobody.
const OFFICES: &str = "info sales contact hello office support mail admin service team name bilgi iletisim satis destek kontakt \
vertrieb contacto ventas contato vendas noreply no-reply billing accounts help jobs press";

/// Small, without the marks on letters, so that what was read a little wrong is still the same.
pub fn plain(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).filter_map(bare).collect()
}

fn bare(letter: char) -> Option<char> {
    Some(match letter {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ī' => 'i',
        'ğ' => 'g',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ő' => 'o',
        'ř' => 'r',
        'ş' | 'ś' | 'š' | 'ș' => 's',
        'ț' | 'ţ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        '\u{300}'..='\u{36f}' => return None,
        other => other,
    })
}

fn set(words: &str) -> HashSet<String> {
    words.split_whitespace().map(plain).collect()
}

/// The word without the marks around it, and without the ending behind an apostrophe.
fn core(text: &str) -> &str {
    let text = text.trim_matches(|sign: char| !sign.is_alphanumeric());
    text.split(['\'', '’', '`']).next().unwrap_or(text)
}

fn is_name_like(text: &str) -> bool {
    let word = core(text);
    let is_letters = word.chars().all(|sign| sign.is_alphabetic() || sign == '-' || sign == '.');
    is_letters && word.chars().next().is_some_and(char::is_uppercase)
}

fn digits(text: &str) -> usize {
    text.chars().filter(char::is_ascii_digit).count()
}

fn is_number(text: &str) -> bool {
    digits(text) > 0 && text.chars().all(|sign| sign.is_ascii_digit() || "+()-./–:#,;".contains(sign))
}

fn ends_a_part(text: &str) -> bool {
    text.ends_with([',', ';', ':', '.', '!', '?', ')'])
}

struct Finder<'a> {
    pages: &'a [Vec<Line>],
    titles: HashSet<String>,
    greetings: HashSet<String>,
    nobody: HashSet<String>,
    between: HashSet<String>,
    phones: HashSet<String>,
    accounts: HashSet<String>,
    streets: HashSet<String>,
    months: HashSet<String>,
    /// Whether each is no other word.
    first: HashMap<String, bool>,
    finds: Vec<Find>,
    /// Words that belong to something already.
    taken: HashSet<(usize, usize, usize)>,
}

/// All that looks like it belongs to a person, and `wanted` wherever it stands.
pub fn find(pages: &[Vec<Line>], wanted: &[String]) -> Vec<Find> {
    let mut first = HashMap::new();
    for name in FIRST_NAMES.lines().filter(|line| !line.starts_with('#')).flat_map(str::split_whitespace) {
        let is_sure = !name.ends_with('?');
        *first.entry(plain(name.trim_end_matches('?'))).or_insert(true) &= is_sure;
    }
    let mut finder = Finder {
        pages,
        titles: set(TITLES),
        greetings: set(GREETINGS),
        nobody: set(NOBODY),
        between: set(BETWEEN),
        phones: set(PHONE_LABELS),
        accounts: set(ACCOUNT_LABELS),
        streets: set(STREETS),
        months: set(MONTHS),
        first,
        finds: Vec::new(),
        taken: HashSet::new(),
    };
    finder.each_line(Finder::emails);
    finder.each_line(Finder::accounts_with_letters);
    finder.each_line(Finder::dates);
    finder.each_line(Finder::addresses);
    finder.each_line(Finder::numbers);
    finder.each_line(Finder::names);
    finder.spread();
    let mut finds = finder.finds;
    finds.extend(own(pages, wanted));
    finds.sort_by_key(|find| find.spots.first().map(|spot| (spot.page, spot.line, spot.words.start)));
    finds
}

impl<'a> Finder<'a> {
    fn each_line(&mut self, find: fn(&mut Self, usize, usize)) {
        for page in 0..self.pages.len() {
            for line in 0..self.pages[page].len() {
                find(self, page, line);
            }
        }
    }

    fn line(&self, page: usize, line: usize) -> &'a [Word] {
        let pages: &'a [Vec<Line>] = self.pages;
        pages.get(page).and_then(|page| page.get(line)).map_or(&[], Vec::as_slice)
    }

    fn is_free(&self, page: usize, line: usize, word: usize) -> bool {
        !self.taken.contains(&(page, line, word))
    }

    fn take(&mut self, what: What, spots: Vec<Spot>) {
        for spot in &spots {
            self.taken.extend(spot.words.clone().map(|word| (spot.page, spot.line, word)));
        }
        self.finds.push(Find { what, spots });
    }

    fn emails(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        for (at, word) in words.iter().enumerate().filter(|(_, word)| word.text.contains('@')) {
            // Read from a picture, it can fall apart around its sign.
            let from = if word.text.starts_with('@') { at.saturating_sub(1) } else { at };
            let to = if word.text.trim_end_matches(['.', ',']).ends_with('@') { (at + 2).min(words.len()) } else { at + 1 };
            let has_place = words[from..to].iter().map(|word| word.text.as_str()).collect::<String>();
            if has_place.split('@').next_back().is_some_and(|place| place.trim_end_matches('.').contains('.')) {
                self.take(What::Email, vec![Spot { page, line, words: from..to }]);
            }
        }
    }

    /// Numbers of accounts begin with the two letters of a country.
    fn accounts_with_letters(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        for from in 0..words.len() {
            let first: String = core(&words[from].text).to_uppercase();
            let signs: Vec<char> = first.chars().collect();
            let is_start = signs.len() >= 4
                && signs[..2].iter().all(char::is_ascii_uppercase)
                && signs[2..4].iter().all(|sign| sign.is_ascii_digit() || matches!(sign, 'O' | 'I'))
                && signs.iter().all(char::is_ascii_alphanumeric);
            if !is_start || !self.is_free(page, line, from) {
                continue;
            }
            let (mut to, mut length) = (from + 1, signs.len());
            while let Some(word) = words.get(to).map(|word| core(&word.text)) {
                // Many countries put the short name of the bank behind the first four signs.
                let is_bank =
                    to == from + 1 && signs.len() == 4 && word.len() == 4 && word.chars().all(|sign| sign.is_ascii_uppercase());
                let is_part =
                    word.len() <= 6 && digits(word) * 2 >= word.len() && word.chars().all(|sign| sign.is_ascii_alphanumeric());
                if !(is_part || is_bank) || length + word.len() > 34 {
                    break;
                }
                (to, length) = (to + 1, length + word.len());
            }
            if (15..=34).contains(&length) {
                self.take(What::Account, vec![Spot { page, line, words: from..to }]);
            }
        }
    }

    fn dates(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        let is_day = |at: usize| {
            words.get(at).is_some_and(|word| {
                let number: String = core(&word.text).chars().take_while(char::is_ascii_digit).collect();
                let rest = core(&word.text)[number.len()..].to_lowercase();
                let is_ending = matches!(rest.as_str(), "" | "st" | "nd" | "rd" | "th" | "er" | "º" | "o");
                is_ending && number.parse::<u32>().is_ok_and(|day| (1..=31).contains(&day))
            })
        };
        let is_year = |at: usize| {
            words.get(at).is_some_and(|word| {
                core(&word.text).len() == 4 && core(&word.text).parse::<u32>().is_ok_and(|year| (1800..2200).contains(&year))
            })
        };
        let is_of = |at: usize| words.get(at).is_some_and(|word| matches!(word.text.as_str(), "de" | "del" | "of"));
        for (at, word) in words.iter().enumerate() {
            if !self.is_free(page, line, at) {
                continue;
            }
            let text = word.text.trim_matches(|sign: char| !sign.is_alphanumeric());
            if is_date(text) {
                self.take(What::Date, vec![Spot { page, line, words: at..at + 1 }]);
                continue;
            }
            if !self.months.contains(&plain(core(text))) {
                continue;
            }
            let mut from = at;
            if at > 0 && is_day(at - 1) {
                from = at - 1;
            } else if at > 1 && is_of(at - 1) && is_day(at - 2) {
                from = at - 2;
            }
            let mut to = at + 1;
            if from == at && is_day(to) {
                to += 1;
            }
            if is_year(to) {
                to += 1;
            } else if is_of(to) && is_year(to + 1) {
                to += 2;
            }
            if to - from > 1 {
                self.take(What::Date, vec![Spot { page, line, words: from..to }]);
            }
        }
    }

    /// The words around one that are not far from each other, as the cell of a table.
    fn cell(&self, page: usize, line: usize, at: usize) -> Range<usize> {
        const FAR: f64 = 1.3;
        let words = self.line(page, line);
        let is_near = |at: usize| {
            let [one, next] = [&words[at], &words[at + 1]].map(|word| word.area);
            next.left - one.right < FAR * one.height().max(next.height())
        };
        let mut cell = at..at + 1;
        while cell.start > 0 && is_near(cell.start - 1) {
            cell.start -= 1;
        }
        while cell.end < words.len() && is_near(cell.end - 1) {
            cell.end += 1;
        }
        cell
    }

    /// The cell below this one, if it follows as the next line of the same text does.
    fn below(&self, page: usize, line: usize, cell: &Range<usize>) -> Option<(usize, Range<usize>)> {
        const NEAR: f64 = 1.4;
        let first = self.line(page, line).get(cell.start)?.area;
        for next in line + 1..(line + 4).min(self.pages[page].len()) {
            let words = self.line(page, next);
            let start = words.iter().position(|word| (word.area.left - first.left).abs() < first.height() * 1.5);
            if let Some(start) = start.filter(|&start| self.cell(page, next, start).start == start) {
                let gap = words[start].area.top - first.bottom;
                return (-0.5 * first.height() < gap && gap < NEAR * first.height())
                    .then(|| (next, self.cell(page, next, start)));
            }
        }
        None
    }

    fn addresses(&mut self, page: usize, line: usize) {
        /// Longer ones are sentences.
        const LONGEST: usize = 12;
        let words = self.line(page, line);
        let mut at = 0;
        while at < words.len() {
            let cell = self.cell(page, line, at);
            at += 1;
            if !self.is_free(page, line, at - 1) {
                continue;
            }
            let word = plain(core(&words[at - 1].text));
            let is_named = is_name_like(&words[at - 1].text) || cell.len() < 6;
            let ends_as_street = STREET_ENDS.iter().any(|end| word.len() > end.len() + 2 && word.ends_with(&plain(end)));
            let near = at.saturating_sub(5).max(cell.start)..(at + 4).min(cell.end);
            let has_number = near.clone().any(|at| (1..=5).contains(&digits(&words[at].text)) && !words[at].text.contains('%'));
            let is_street = is_named && has_number && (self.streets.contains(&word) || ends_as_street);
            let is_chinese = word.chars().any(|sign| "路街号室".contains(sign)) && digits(&word) > 0;
            let is_town = is_postcode(words, at - 1, &cell) && cell.len() < 7;
            if !(is_street || is_chinese || is_town) {
                continue;
            }
            let own = if cell.len() <= LONGEST {
                cell.clone()
            } else {
                let is_part = |at: usize| {
                    let text = &words[at].text;
                    is_name_like(text) || digits(text) > 0 || self.between.contains(&plain(core(text)))
                };
                let (mut from, mut to) = (at - 1, at);
                while from > cell.start && is_part(from - 1) && at - from < 7 {
                    from -= 1;
                }
                while to < cell.end && is_part(to) && to - at < 8 {
                    to += 1;
                }
                from..to
            };
            let mut spots = vec![Spot { page, line, words: own.clone() }];
            let (mut last, mut cell) = (line, own.clone());
            // The town stands below the street.
            while spots.len() < 4
                && let Some((next, below)) = self.below(page, last, &cell)
            {
                let words = self.line(page, next);
                let has_code = below.clone().any(|at| is_postcode(words, at, &below));
                let is_place =
                    below.len() < 6 && below.clone().all(|at| is_name_like(&words[at].text) || digits(&words[at].text) > 0);
                let is_more =
                    has_code || is_place && !below.clone().any(|at| words[at].text.contains('@') || digits(&words[at].text) > 5);
                if !is_more || below.len() > LONGEST || below.clone().any(|at| !self.is_free(page, next, at)) {
                    break;
                }
                spots.push(Spot { page, line: next, words: below.clone() });
                (last, cell) = (next, below);
                if has_code {
                    break;
                }
            }
            at = own.end.max(at);
            self.take(What::Address, spots);
        }
    }

    fn has_label(&self, page: usize, line: usize, from: usize, labels: &HashSet<String>) -> bool {
        let words = self.line(page, line);
        words[from.saturating_sub(4)..from].iter().any(|word| {
            word.text.split(['.', '/', '-', ':']).any(|part| labels.contains(&plain(core(part))))
                || labels.contains(&plain(core(&word.text)))
        })
    }

    fn numbers(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        let mut from = 0;
        while from < words.len() {
            let is_part = |at: usize| words.get(at).is_some_and(|word| is_number(&word.text)) && self.is_free(page, line, at);
            if !is_part(from) {
                from += 1;
                continue;
            }
            let cell = self.cell(page, line, from);
            let mut to = from + 1;
            while to < cell.end && is_part(to) && !words[to - 1].text.ends_with([',', ';']) {
                to += 1;
            }
            let texts: Vec<&str> = words[from..to].iter().map(|word| word.text.trim_end_matches([',', ';', '.', ':'])).collect();
            let is_money = [from.checked_sub(1), Some(to)].into_iter().flatten().filter_map(|at| words.get(at)).any(|word| {
                let word = plain(&word.text);
                MONEY.contains(&word.trim_matches(['.', ',', ')', '(']))
            });
            let is_phone = self.has_label(page, line, from, &self.phones);
            let is_account = self.has_label(page, line, from, &self.accounts);
            if let Some(what) = number_kind(&texts.join(" "), is_phone, is_account, is_money) {
                self.take(what, vec![Spot { page, line, words: from..to }]);
            }
            from = to;
        }
    }

    /// Words from here on that can be the name of a person.
    fn person(&self, page: usize, line: usize, from: usize, most: usize) -> Range<usize> {
        let words = self.line(page, line);
        let cell = if from < words.len() { self.cell(page, line, from) } else { from..from };
        let (mut to, mut end) = (from, from);
        while to < cell.end && to - from < most && self.is_free(page, line, to) {
            let text = &words[to].text;
            if is_name_like(text) {
                end = to + 1;
            } else if !self.between.contains(&plain(text)) {
                break;
            }
            to += 1;
            let is_initial = text.chars().filter(|sign| sign.is_alphabetic()).count() < 3;
            if ends_a_part(text) && !is_initial {
                break;
            }
        }
        from..end
    }

    fn take_person(&mut self, page: usize, line: usize, words: Range<usize>) {
        if !words.is_empty() {
            self.take(What::Name, vec![Spot { page, line, words }]);
        }
    }

    fn names(&mut self, page: usize, line: usize) {
        const MOST: usize = 5;
        let words = self.line(page, line);
        let text = |at: usize| words.get(at).map(|word| plain(core(&word.text))).unwrap_or_default();
        let mut at = 0;
        while at < words.len() {
            if !self.is_free(page, line, at) {
                at += 1;
                continue;
            }
            let word = text(at);
            let is_title = self.titles.contains(&word) && is_name_like(&words[at].text);
            if is_title || self.greetings.contains(&word) && at < 4 {
                let mut from = at + 1;
                while self.titles.contains(&text(from))
                    || self.greetings.contains(&text(from))
                    || self.between.contains(&text(from)) && from < 6
                {
                    from += 1;
                }
                let person = self.person(page, line, from, MOST);
                if !person.is_empty() && !self.nobody.contains(&text(person.start)) && (from <= at + 4) {
                    at = person.end;
                    self.take_person(page, line, person);
                    continue;
                }
            }
            if let Some(is_sure) = self.first.get(&word).copied().filter(|_| is_name_like(&words[at].text)) {
                let person = self.person(page, line, at, MOST);
                let has_second = person.len() > 1 && !self.months.contains(&text(at + 1));
                if is_sure || has_second && digits(&text(at + 1)) == 0 {
                    at = person.end.max(at + 1);
                    self.take_person(page, line, person);
                    continue;
                }
            }
            at += 1;
        }
        self.named(page, line);
        self.signed(page, line);
        self.above_an_address(page, line);
    }

    /// The words behind a label, as in a form.
    fn named(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        for at in 0..words.len() {
            let cell = self.cell(page, line, at);
            for length in 1..=4 {
                let Some(label) = words.get(at..at + length) else { break };
                let is_end = label[length - 1].text.ends_with(':') || at + length == cell.end && at == cell.start;
                let label = label
                    .iter()
                    .map(|word| plain(word.text.trim_matches(|sign: char| !sign.is_alphanumeric())))
                    .collect::<Vec<_>>();
                let label = label.join(" ");
                if is_end && NAME_LABELS.iter().any(|known| plain(known) == label) {
                    let person = self.person(page, line, at + length, 6);
                    self.take_person(page, line, person);
                }
            }
        }
    }

    /// Below the greetings at the end of a letter.
    fn signed(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        if words.is_empty() || words.len() > 6 {
            return;
        }
        let said = words.iter().map(|word| plain(core(&word.text))).collect::<Vec<_>>().join(" ");
        if !CLOSINGS.iter().any(|closing| plain(closing) == said) {
            return;
        }
        let mut found = 0;
        for next in line + 1..line + 5 {
            let words = self.line(page, next);
            if words.is_empty() || words.len() > 5 {
                continue;
            }
            let person = self.person(page, next, 0, 5);
            if person.len() == words.len() {
                self.take_person(page, next, person);
                found += 1;
            }
            if found == 1 {
                break;
            }
        }
    }

    /// A line of a few names right above an address or a number to call.
    fn above_an_address(&mut self, page: usize, line: usize) {
        let words = self.line(page, line);
        let mut at = 0;
        while at < words.len() {
            let cell = self.cell(page, line, at);
            at = cell.end;
            let person = self.person(page, line, cell.start, 5);
            if person != cell || !(2..=5).contains(&cell.len()) {
                continue;
            }
            let Some((next, below)) = self.below(page, line, &cell) else { continue };
            let is_reach = |find: &Find| {
                matches!(find.what, What::Address | What::Email | What::Phone)
                    && find.spots.iter().any(|spot| {
                        spot.page == page && spot.line == next && spot.words.start <= below.start && spot.words.end > below.start
                    })
            };
            if self.finds.iter().any(is_reach) {
                self.take_person(page, line, person);
            }
        }
    }

    /// Names that were found once are found wherever they stand.
    fn spread(&mut self) {
        const SHORTEST: usize = 3;
        let offices = set(OFFICES);
        let mut names = HashSet::new();
        for find in &self.finds {
            for spot in &find.spots {
                let words = &self.line(spot.page, spot.line)[spot.words.clone()];
                match find.what {
                    What::Name => names.extend(words.iter().map(|word| plain(core(&word.text)))),
                    What::Email => {
                        let all: String = words.iter().map(|word| word.text.as_str()).collect();
                        let own = all.split('@').next().unwrap_or_default();
                        let parts: Vec<String> = own.split(['.', '_', '-']).map(plain).collect();
                        if parts.len() > 1 && !parts.iter().any(|part| offices.contains(part)) {
                            names.extend(parts);
                        }
                    }
                    _ => {}
                }
            }
        }
        names.retain(|name| {
            let is_letters = name.chars().all(|sign| sign.is_alphabetic() || sign == '-');
            let is_word = self.between.contains(name) || self.titles.contains(name) || self.first.get(name) == Some(&false);
            name.chars().count() >= SHORTEST
                && is_letters
                && !is_word
                && !self.months.contains(name)
                && !self.nobody.contains(name)
        });
        for page in 0..self.pages.len() {
            for line in 0..self.pages[page].len() {
                let words = self.line(page, line);
                let mut at = 0;
                while at < words.len() {
                    let is_known = |at: usize| {
                        words.get(at).is_some_and(|word| {
                            self.is_free(page, line, at) && is_name_like(&word.text) && names.contains(&plain(core(&word.text)))
                        })
                    };
                    let from = at;
                    while is_known(at) {
                        at += 1;
                    }
                    self.take_person(page, line, from..at);
                    at = at.max(from + 1);
                }
            }
        }
    }
}

/// 14.03.2026, 14/3/26, 2026-03-14, 2026年3月14日.
fn is_date(text: &str) -> bool {
    if text.contains('年') || text.contains('月') {
        return digits(text) > 0;
    }
    let parts: Vec<&str> = text.split(['.', '/', '-']).collect();
    let [one, two, three] = parts[..] else { return false };
    let is_all = parts.iter().all(|part| !part.is_empty() && part.chars().all(|sign| sign.is_ascii_digit()));
    let within = |part: &str, most: u32| part.len() < 3 && part.parse::<u32>().is_ok_and(|number| (1..=most).contains(&number));
    let is_day_first = within(one, 31) && within(two, 31) && (within(one, 12) || within(two, 12)) && matches!(three.len(), 2 | 4);
    is_all && (is_day_first || one.len() == 4 && within(two, 12) && within(three, 31))
}

/// Whether a town stands behind this number, or this and the next word are such a code of Great Britain.
fn is_postcode(words: &[Word], at: usize, cell: &Range<usize>) -> bool {
    let text = core(&words[at].text);
    let next = Some(at + 1).filter(|next| cell.contains(next)).map(|next| core(&words[next].text)).unwrap_or_default();
    let before =
        at.checked_sub(1).filter(|before| cell.contains(before)).map(|before| words[before].text.as_str()).unwrap_or_default();
    let is_plain = text.len() == 5 && digits(text) == 5;
    let is_brazilian = text.len() == 9 && digits(text) == 8 && text.as_bytes()[5] == b'-';
    let is_portuguese = text.len() == 8 && digits(text) == 7 && text.as_bytes()[4] == b'-';
    let has_town = is_name_like(next) && next.chars().count() > 2 || is_name_like(before) && before.chars().count() > 1;
    let is_upper = |text: &str| text.chars().all(|sign| sign.is_ascii_uppercase() || sign.is_ascii_digit());
    let is_british = (2..=4).contains(&text.len())
        && next.len() == 3
        && is_upper(text)
        && is_upper(next)
        && text.starts_with(|sign: char| sign.is_ascii_uppercase())
        && digits(text) > 0
        && next.starts_with(|sign: char| sign.is_ascii_digit())
        && digits(next) == 1;
    (is_plain || is_brazilian || is_portuguese) && has_town || is_british
}

fn number_kind(text: &str, is_phone: bool, is_account: bool, is_money: bool) -> Option<What> {
    let count = digits(text);
    let groups: Vec<&str> = text.split(|sign: char| !sign.is_ascii_digit()).filter(|group| !group.is_empty()).collect();
    let is_open = text.starts_with(['+', '(', '0']);
    // 1.240,00 or 12 500 000: parts of three behind the first, and perhaps a share of two.
    let whole = if groups.len() > 1 && groups[groups.len() - 1].len() == 2 && !text.contains([' ', '-', '/']) {
        &groups[..groups.len() - 1]
    } else {
        &groups[..]
    };
    let is_amount = !is_open
        && !text.contains(['-', '/'])
        && whole.first().is_some_and(|first| first.len() <= 3)
        && whole[1..].iter().all(|group| group.len() == 3)
        && groups.len() > 1;
    if is_phone && count >= 5 && !is_money {
        return Some(What::Phone);
    }
    if is_account && count >= 5 && !is_money && !(is_amount && text.contains(',')) {
        return Some(What::Account);
    }
    if is_money || is_amount {
        return None;
    }
    let are_years =
        groups.len() == 2 && groups.iter().all(|group| group.len() == 4 && (group.starts_with("19") || group.starts_with("20")));
    if are_years || count < 7 {
        return None;
    }
    let widths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
    let is_card = widths.len() > 2
        && (12..=19).contains(&count)
        && widths[1..widths.len() - 1].iter().all(|&width| width == 4)
        && !text.starts_with('+');
    let is_insured = widths == [3, 2, 4];
    if is_card || is_insured {
        return Some(What::Account);
    }
    if is_open && count <= 15 {
        return Some(What::Phone);
    }
    if widths.len() == 1 {
        return (count >= 9).then_some(What::Account);
    }
    let is_parted = widths.iter().all(|width| (1..=5).contains(width)) && !text.contains([',', ':']);
    if is_parted && count <= 15 {
        return Some(What::Phone);
    }
    (count >= 9).then_some(What::Account)
}

/// Every place where what the user wrote stands, also over several words, and whatever signs stand between.
pub fn own(pages: &[Vec<Line>], wanted: &[String]) -> Vec<Find> {
    /// Shorter ones are only looked for where a word begins.
    const SHORT: usize = 4;
    let bare = |text: &str| plain(text).chars().filter(|sign| sign.is_alphanumeric()).collect::<Vec<char>>();
    let mut finds = Vec::new();
    for wanted in wanted.iter().map(|wanted| bare(wanted)).filter(|wanted| !wanted.is_empty()) {
        for (page, lines) in pages.iter().enumerate() {
            for (line, words) in lines.iter().enumerate() {
                let signs: Vec<(char, usize)> = words
                    .iter()
                    .enumerate()
                    .flat_map(|(at, word)| bare(&word.text).into_iter().map(move |sign| (sign, at)))
                    .collect();
                let mut at = 0;
                while at + wanted.len() <= signs.len() {
                    let is_start = at == 0 || signs[at - 1].1 != signs[at].1;
                    let is_same = signs[at..at + wanted.len()].iter().zip(&wanted).all(|((sign, _), wanted)| sign == wanted);
                    if is_same && (is_start || wanted.len() >= SHORT) {
                        let words = signs[at].1..signs[at + wanted.len() - 1].1 + 1;
                        finds.push(Find { what: What::Own, spots: vec![Spot { page, line, words }] });
                        at += wanted.len();
                    } else {
                        at += 1;
                    }
                }
            }
        }
    }
    finds
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of text as a page would have them. Two spaces are a wide gap, an empty line is room.
    fn page(text: &str) -> Vec<Line> {
        let mut lines = Vec::new();
        for (row, line) in text.lines().enumerate().filter(|(_, line)| !line.is_empty()) {
            let (mut left, top) = (0.0, row as f64 * 14.0);
            let mut words = Vec::new();
            for word in line.split(' ') {
                let right = left + word.chars().count() as f64 * 5.0;
                if !word.is_empty() {
                    words.push(Word { text: word.into(), area: Area { left, top, right, bottom: top + 10.0 } });
                }
                left = right + if word.is_empty() { 30.0 } else { 3.0 };
            }
            lines.push(words);
        }
        lines
    }

    fn told(text: &str, wanted: &[&str]) -> Vec<(What, String)> {
        let pages = [page(text)];
        let wanted: Vec<String> = wanted.iter().map(|&wanted| wanted.into()).collect();
        let said = |spot: &Spot| {
            let words = &pages[spot.page][spot.line][spot.words.clone()];
            words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ")
        };
        find(&pages, &wanted)
            .iter()
            .map(|find| (find.what, find.spots.iter().map(said).collect::<Vec<_>>().join(" | ")))
            .collect()
    }

    const LETTER: &str = "Name Surname  14 March 2026
12 Example Street
name@example.com
555 0100

Repair of the front window

Dear Name Surname,
Thank you for your visit on 9 March. The sash on the left side has to be
replaced, the glass can stay. The work takes two days.
New larch frame  640.00
Total  925.50
Please pay the first half to the account 00 0000 0000 0000 before the
work begins.

With kind regards,
Name Surname";

    #[test]
    fn a_letter_tells_who_wrote_it_and_where_they_live() {
        let mut found = told(LETTER, &[]);
        found.sort();
        let expected = [
            (What::Name, "Name Surname"),
            (What::Name, "Name Surname"),
            (What::Name, "Name Surname,"),
            (What::Address, "12 Example Street"),
            (What::Email, "name@example.com"),
            (What::Phone, "555 0100"),
            (What::Account, "00 0000 0000 0000"),
            (What::Date, "14 March 2026"),
            (What::Date, "9 March."),
        ];
        assert_eq!(found, expected.map(|(what, text)| (what, text.to_owned())));
    }

    #[test]
    fn numbers_are_told_apart() {
        let kind = |text: &str| number_kind(text, false, false, false);
        for text in ["+90 555 000 00 00", "0555 000 00 00", "(0212) 000 00 00", "+49 30 0000000", "555-0100", "030/0000000"] {
            assert_eq!(kind(text), Some(What::Phone), "{text}");
        }
        for text in ["0000 0000 0000 0000", "000-00-0000", "12345678901", "1000000000"] {
            assert_eq!(kind(text), Some(What::Account), "{text}");
        }
        for text in ["1.240,00", "12 500 000", "1,000,000", "2024-2026", "640.00", "300", "12.500"] {
            assert_eq!(kind(text), None, "{text}");
        }
    }

    #[test]
    fn accounts_and_addresses_of_other_countries() {
        let first = |text: &str| told(text, &[]).into_iter().next();
        let is = |what: What, text: &str| Some((what, text.to_owned()));
        assert_eq!(first("IBAN: TR00 0000 0000 0000 0000 0000 00"), is(What::Account, "TR00 0000 0000 0000 0000 0000 00"));
        assert_eq!(first("IBAN GB00 BANK 0000 0000 0000 00"), is(What::Account, "GB00 BANK 0000 0000 0000 00"));
        assert_eq!(first("Örnek Mah. Deneme Cad. No: 12"), is(What::Address, "Örnek Mah. Deneme Cad. No: 12"));
        assert_eq!(first("Musterstraße 12\n00000 Musterstadt"), is(What::Address, "Musterstraße 12 | 00000 Musterstadt"));
        assert_eq!(first("Calle de Ejemplo, 12"), is(What::Address, "Calle de Ejemplo, 12"));
        assert_eq!(first("Ort am 14.03.2026"), is(What::Date, "14.03.2026"));
        assert_eq!(first("12 rue de l'Exemple\n00000 Ville"), is(What::Address, "12 rue de l'Exemple | 00000 Ville"));
    }

    #[test]
    fn names_are_known_by_what_stands_before_them_and_come_back() {
        let names = |text: &str| {
            let found = told(text, &[]).into_iter().filter(|(what, _)| *what == What::Name);
            found.map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(names("Sayın Ad Soyad,\nbu mektup Soyad'ın evine gelir."), ["Ad Soyad,", "Soyad'ın"]);
        assert_eq!(names("Ad Soyad: Örnek Kişi"), ["Örnek Kişi"]);
        assert_eq!(names("Sehr geehrte Damen und Herren,"), [""; 0]);
        assert_eq!(names("Dear Sir or Madam,"), [""; 0]);
        assert_eq!(names("We may see the mark in May."), [""; 0]);
        assert_eq!(names("The report was written by Maria Example."), ["Maria Example."]);
    }

    #[test]
    fn what_the_user_writes_is_found_in_every_form() {
        let own = |wanted: &str| {
            let found = told("The code AB-12 34 stands twice: ab1234. İzmir and IZMIR.", &[wanted]);
            found.into_iter().filter(|(what, _)| *what == What::Own).map(|(_, text)| text).collect::<Vec<_>>()
        };
        assert_eq!(own("ab1234"), ["AB-12 34", "ab1234."]);
        assert_eq!(own("izmir"), ["İzmir", "IZMIR."]);
        assert_eq!(own("he"), [""; 0]);
    }
}
