//! Cards of people (VCF): as a list, as something to read, and made of a list.

use super::cards::{Card, Line, folded, marked, parts};
use super::moment::Moment;
use super::{List, Value, told_line};
use crate::writing::{Block, Document, Picture, Piece, Shown, Source, Style, What};

const PHOTOS: &str = "photos of the contacts are not in it";

/// By these names Google takes a list as contacts; those of Outlook are read as well.
const FIRST: [&str; 13] = [
    "First Name",
    "Middle Name",
    "Last Name",
    "Name Prefix",
    "Name Suffix",
    "Nickname",
    "File As",
    "Organization Name",
    "Organization Title",
    "Organization Department",
    "Birthday",
    "Notes",
    "Labels",
];

/// The same in other words: of other programs and languages, in small letters.
const OTHERS: [(&str, &[&str]); 21] = [
    ("First Name", &["given name", "firstname", "ad", "adı", "vorname", "nombre", "prénom", "nome", "名字", "名"]),
    ("Middle Name", &["additional name", "ikinci ad", "weitere vornamen", "segundo nombre", "deuxième prénom", "segundo nome"]),
    (
        "Last Name",
        &[
            "family name",
            "surname",
            "lastname",
            "soyadı",
            "soyad",
            "nachname",
            "apellidos",
            "apellido",
            "nom",
            "sobrenome",
            "姓氏",
            "姓",
        ],
    ),
    ("Name Prefix", &["title", "prefix", "unvan", "anrede"]),
    ("Name Suffix", &["suffix"]),
    ("Nickname", &["takma ad", "spitzname", "apodo", "surnom", "apelido", "昵称"]),
    (
        "File As",
        &[
            "name",
            "full name",
            "display name",
            "ad soyad",
            "adı soyadı",
            "isim",
            "vollständiger name",
            "nombre completo",
            "nom complet",
            "nome completo",
            "姓名",
        ],
    ),
    (
        "Organization Name",
        &[
            "company",
            "organization",
            "organization 1 - name",
            "organisation",
            "şirket",
            "firma",
            "empresa",
            "société",
            "entreprise",
            "公司",
        ],
    ),
    (
        "Organization Title",
        &[
            "job title",
            "position",
            "organization 1 - title",
            "görev",
            "iş unvanı",
            "stelle",
            "cargo",
            "puesto",
            "fonction",
            "职务",
        ],
    ),
    (
        "Organization Department",
        &["department", "organization 1 - department", "departman", "abteilung", "departamento", "service", "部门"],
    ),
    (
        "Birthday",
        &[
            "birthdate",
            "date of birth",
            "doğum günü",
            "doğum tarihi",
            "geburtstag",
            "cumpleaños",
            "anniversaire",
            "aniversário",
            "生日",
        ],
    ),
    ("Notes", &["note", "notlar", "not", "notizen", "notas", "notes", "备注"]),
    (
        "Labels",
        &["categories", "group membership", "groups", "kategoriler", "kategorien", "categorías", "catégories", "categorias"],
    ),
    (
        "E-mail 1 - Value",
        &[
            "e-mail address",
            "email address",
            "e-mail",
            "email",
            "mail",
            "eposta",
            "e-posta",
            "e-posta adresi",
            "e-mail-adresse",
            "correo electrónico",
            "correo",
            "adresse e-mail",
            "courriel",
            "电子邮件",
        ],
    ),
    ("E-mail 2 - Value", &["e-mail 2 address", "email 2", "e-posta 2", "e-mail 2"]),
    (
        "Phone 1 - Value",
        &[
            "mobile phone",
            "phone",
            "mobile",
            "cell",
            "cell phone",
            "telephone",
            "tel",
            "telefon",
            "cep telefonu",
            "cep",
            "telefon numarası",
            "mobiltelefon",
            "handy",
            "teléfono",
            "móvil",
            "téléphone",
            "tél",
            "portable",
            "telefone",
            "celular",
            "手机",
            "电话",
        ],
    ),
    ("Phone 2 - Value", &["business phone", "work phone", "primary phone", "phone 2", "iş telefonu"]),
    ("Phone 3 - Value", &["home phone", "phone 3", "ev telefonu"]),
    ("Phone 4 - Value", &["other phone", "phone 4", "business phone 2"]),
    (
        "Website 1 - Value",
        &["web page", "website", "url", "web", "web sitesi", "webseite", "sitio web", "site web", "site", "网站"],
    ),
    ("Address 1 - Formatted", &["address", "adres", "adresse", "dirección", "endereço", "地址"]),
];

/// The parts of an address, in the order in which a card has them.
const PLACES: [&str; 7] = ["PO Box", "Extended Address", "Street", "City", "Region", "Postal Code", "Country"];

/// What Outlook calls them, for each of its addresses.
const OF_OUTLOOK: [(&str, &str); 5] =
    [("street", "Street"), ("city", "City"), ("state", "Region"), ("postal code", "Postal Code"), ("country/region", "Country")];

/// More of one thing than this stands in no list.
const MOST: usize = 20;

struct Person {
    values: Vec<(String, String)>,
    birthday: Option<Moment>,
    photo: Option<Vec<u8>>,
}

/// What a line is for, as lists say it.
fn label(line: &Line, card: &Card) -> String {
    // Phones of Apple tell it in a line of its own, for the same group.
    let own = card.all("X-ABLABEL").find(|label| !label.group.is_empty() && label.group == line.group);
    if let Some(own) = own {
        return own.text().trim_start_matches("_$!<").trim_end_matches(">!$_").to_owned();
    }
    let kinds = line.kinds();
    let has = |kind: &str| kinds.iter().any(|known| known == kind);
    let place = if has("work") {
        "Work"
    } else if has("home") {
        "Home"
    } else {
        ""
    };
    match () {
        () if has("fax") => format!("{place} Fax").trim().to_owned(),
        () if has("cell") || has("mobile") => "Mobile".to_owned(),
        () if has("pager") => "Pager".to_owned(),
        () if has("main") => "Main".to_owned(),
        () => place.to_owned(),
    }
}

impl Person {
    fn of(card: &Card) -> Self {
        let mut values: Vec<(String, String)> = Vec::new();
        let mut add = |name: &str, value: String| {
            let value = value.trim().to_owned();
            if !value.is_empty() {
                values.push((name.to_owned(), value));
            }
        };
        let name = card.line("N").map(|line| parts(&line.value, ';')).unwrap_or_default();
        let part = |at: usize| name.get(at).cloned().unwrap_or_default();
        let whole = card.text("FN");
        let own = [part(3), part(1), part(2), part(0), part(4)];
        if own.iter().all(|part| part.trim().is_empty()) {
            // Some programs write only the whole name.
            match whole.rsplit_once(' ').filter(|_| card.text("ORG") != whole) {
                Some((first, last)) => {
                    add("First Name", first.to_owned());
                    add("Last Name", last.to_owned());
                }
                None => add("File As", whole.clone()),
            }
        } else {
            for (name, value) in
                ["Name Prefix", "First Name", "Middle Name", "Last Name", "Name Suffix"].into_iter().zip(own.clone())
            {
                add(name, value);
            }
            let usual = own.iter().map(|part| part.trim()).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
            let same = |text: &str| text.chars().filter(|sign| sign.is_alphanumeric()).collect::<String>();
            if same(&usual) != same(&whole) {
                add("File As", whole.clone());
            }
        }
        add("Nickname", card.text("NICKNAME"));
        let company = card.line("ORG").map(|line| parts(&line.value, ';')).unwrap_or_default();
        add("Organization Name", company.first().cloned().unwrap_or_default());
        add("Organization Department", company.get(1..).unwrap_or_default().join(", "));
        add("Organization Title", card.text("TITLE"));
        add("Notes", card.all("NOTE").map(Line::text).collect::<Vec<_>>().join("\n"));
        add("Labels", card.all("CATEGORIES").flat_map(|line| parts(&line.value, ',')).collect::<Vec<_>>().join(" ::: "));
        for (kind, of) in [("EMAIL", "E-mail"), ("TEL", "Phone"), ("URL", "Website")] {
            for (at, line) in card.all(kind).take(MOST).enumerate() {
                add(&format!("{of} {} - Label", at + 1), label(line, card));
                add(&format!("{of} {} - Value", at + 1), line.text().trim_start_matches("tel:").to_owned());
            }
        }
        for (at, line) in card.all("ADR").take(MOST).enumerate() {
            add(&format!("Address {} - Label", at + 1), label(line, card));
            for (name, value) in PLACES.iter().zip(parts(&line.value, ';')) {
                add(&format!("Address {} - {name}", at + 1), value);
            }
        }
        let born = card.line("BDAY").map(|line| line.value.trim().to_owned()).unwrap_or_default();
        let birthday = Moment::of_packed(&born).map(|(day, _)| day.day());
        if birthday.is_none() {
            // Without a year: `--0514`.
            add("Birthday", born);
        }
        Self { values, birthday, photo: card.line("PHOTO").and_then(Line::packed) }
    }

    fn get(&self, name: &str) -> &str {
        self.values.iter().find(|(known, _)| known == name).map_or("", |(_, value)| value)
    }

    fn name(&self) -> String {
        let whole = ["Name Prefix", "First Name", "Middle Name", "Last Name", "Name Suffix"].map(|part| self.get(part));
        let whole = whole.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
        let others =
            [self.get("File As"), self.get("Nickname"), self.get("Organization Name"), self.get("E-mail 1 - Value"), "Contact"];
        [&whole[..]].into_iter().chain(others).find(|name| !name.is_empty()).unwrap_or_default().to_owned()
    }
}

fn people(cards: &[Card]) -> Vec<Person> {
    cards.iter().filter(|card| card.name == "VCARD").map(Person::of).collect()
}

/// The names of the columns that these people need, those of one thing beside each other.
fn columns(people: &[Person]) -> Vec<String> {
    let most = |of: &str| {
        (1..=MOST)
            .rev()
            .find(|at| people.iter().any(|one| one.values.iter().any(|(name, _)| name.starts_with(&format!("{of} {at} - ")))))
            .unwrap_or(0)
    };
    let mut out: Vec<String> = FIRST.iter().map(|name| (*name).to_owned()).collect();
    for of in ["E-mail", "Phone"] {
        out.extend((1..=most(of)).flat_map(|at| [format!("{of} {at} - Label"), format!("{of} {at} - Value")]));
    }
    for at in 1..=most("Address") {
        out.push(format!("Address {at} - Label"));
        out.extend(
            ["Street", "Extended Address", "City", "Region", "Postal Code", "Country", "PO Box"]
                .map(|name| format!("Address {at} - {name}")),
        );
    }
    out.extend((1..=most("Website")).flat_map(|at| [format!("Website {at} - Label"), format!("Website {at} - Value")]));
    out
}

/// The list, and what is lost in it.
pub fn list(cards: &[Card]) -> (List, Option<&'static str>) {
    let people = people(cards);
    let columns = columns(&people);
    let value = |one: &Person, column: &String| match one.birthday.filter(|_| column == "Birthday") {
        Some(day) => Value::Day(day.in_sheets()),
        None => Value::words(one.get(column)),
    };
    let rows = people.iter().map(|one| columns.iter().map(|column| value(one, column)).collect()).collect();
    let names: Vec<&str> = columns.iter().map(String::as_str).collect();
    (List::of_used("Contacts", &names, 0, rows), people.iter().any(|one| one.photo.is_some()).then_some(PHOTOS))
}

pub fn document(cards: &[Card]) -> Document {
    let mut document = Document::default();
    for one in people(cards) {
        let words = vec![Piece::text(one.name(), Style::default())];
        document.blocks.push(Block::Heading { level: 2, words, align: Default::default() });
        if let Some(photo) = one.photo.clone().and_then(Picture::of) {
            const WIDEST: f64 = 120.0;
            let size = (Some(WIDEST.min(photo.size.0.into())), None);
            document.pictures.push(photo);
            let shown = Shown { source: Source::Inside(document.pictures.len() - 1), words: one.name(), size };
            document.blocks.push(Block::paragraph(vec![Piece {
                what: What::Picture(shown),
                style: Style::default(),
                link: None,
            }]));
        }
        let mut lines: Vec<(String, String)> = Vec::new();
        let company = [one.get("Organization Title"), one.get("Organization Department"), one.get("Organization Name")];
        lines.push(("Company".into(), company.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")));
        for (of, shown) in [("Phone", "Phone"), ("E-mail", "E-mail"), ("Website", "Website")] {
            for at in 1..=MOST {
                let label = one.get(&format!("{of} {at} - Label")).to_lowercase();
                let name = if label.is_empty() { shown.to_owned() } else { format!("{shown} ({label})") };
                lines.push((name, one.get(&format!("{of} {at} - Value")).to_owned()));
            }
        }
        for at in 1..=MOST {
            let label = one.get(&format!("Address {at} - Label")).to_lowercase();
            let part = |name: &str| one.get(&format!("Address {at} - {name}")).replace('\n', ", ");
            let town =
                [part("Postal Code"), part("City")].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
            let whole = [part("PO Box"), part("Street"), part("Extended Address"), town, part("Region"), part("Country")];
            let name = if label.is_empty() { "Address".to_owned() } else { format!("Address ({label})") };
            lines.push((name, whole.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")));
        }
        lines.push(("Birthday".into(), one.birthday.map_or_else(|| one.get("Birthday").to_owned(), Moment::iso)));
        lines.push(("Groups".into(), one.get("Labels").replace(" ::: ", ", ")));
        let lines: Vec<(&str, String)> = lines.iter().map(|(name, value)| (name.as_str(), value.clone())).collect();
        document.blocks.extend(told_line(&lines));
        document.blocks.extend(super::plain_blocks(one.get("Notes")));
    }
    document
}

/// Which column of a list is meant by each of its names.
pub fn columns_of(names: &[String]) -> Option<Vec<Option<String>>> {
    let known = super::known_columns(names, &FIRST, &OTHERS);
    let own = |(name, known): (&String, Option<&'static str>)| {
        let small = name.trim().to_lowercase();
        // `Phone 2 - Value`, however many there are.
        let is_numbered = ["e-mail ", "phone ", "address ", "website "].iter().any(|of| {
            small
                .strip_prefix(of)
                .and_then(|rest| rest.split_once(" - "))
                .is_some_and(|(number, _)| number.parse::<usize>().is_ok_and(|at| (1..=MOST).contains(&at)))
        });
        if is_numbered {
            return Some(name.trim().replace(" - Type", " - Label"));
        }
        let of_outlook = [("business ", 1), ("home ", 2), ("other ", 3)].iter().find_map(|(place, at)| {
            let (_, part) = OF_OUTLOOK.iter().find(|(known, _)| small.strip_prefix(place) == Some(known))?;
            Some(format!("Address {at} - {part}"))
        });
        of_outlook.or(known.map(str::to_owned))
    };
    let found: Vec<Option<String>> = names.iter().zip(known).map(own).collect();
    let has = |of: &[&str]| found.iter().flatten().any(|name| of.iter().any(|start| name.starts_with(start)));
    (has(&["First Name", "Last Name", "File As", "Organization Name"]) && has(&["E-mail", "Phone", "Address"])).then_some(found)
}

/// What a card says for a label of a list.
fn kinds(label: &str, is_phone: bool) -> String {
    let small = label.trim().trim_start_matches("* ").to_lowercase();
    let known: &[&str] = match small.as_str() {
        "" => &[],
        "mobile" | "cell" | "cep" | "handy" | "móvil" | "portable" | "celular" => &["CELL"],
        "work" | "business" | "iş" => {
            if is_phone {
                &["WORK", "VOICE"]
            } else {
                &["WORK"]
            }
        }
        "home" | "ev" => {
            if is_phone {
                &["HOME", "VOICE"]
            } else {
                &["HOME"]
            }
        }
        "work fax" => &["WORK", "FAX"],
        "home fax" => &["HOME", "FAX"],
        "fax" => &["FAX"],
        "pager" => &["PAGER"],
        "main" => &["MAIN"],
        _ => return String::new(),
    };
    known.iter().map(|kind| format!(";TYPE={kind}")).collect()
}

/// Cards of a list whose columns have these names.
pub fn write(names: &[Option<String>], rows: &[Vec<Value>]) -> String {
    let mut out = String::new();
    for row in rows {
        let at = |name: &str| names.iter().position(|known| known.as_deref() == Some(name));
        let text = |name: &str| at(name).and_then(|at| row.get(at)).map(Value::text).unwrap_or_default();
        let own = ["Last Name", "First Name", "Middle Name", "Name Prefix", "Name Suffix"].map(text);
        let usual = [3, 1, 2, 0, 4]
            .map(|at: usize| own[at].as_str())
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let company = [text("Organization Name"), text("Organization Department")];
        let whole =
            [text("File As"), usual, company[0].clone(), text("Nickname"), text("E-mail 1 - Value"), text("Phone 1 - Value")];
        let Some(whole) = whole.into_iter().find(|name| !name.is_empty()) else { continue };
        let mut lines = vec!["BEGIN:VCARD".to_owned(), "VERSION:3.0".to_owned()];
        let is_named = own.iter().any(|part| !part.is_empty());
        let parts = if is_named { own } else { split(&whole, &company[0]) };
        lines.push(format!("N:{}", parts.map(|part| marked(&part)).join(";")));
        lines.push(format!("FN:{}", marked(&whole)));
        if company.iter().any(|part| !part.is_empty()) {
            lines.push(format!("ORG:{}", company.map(|part| marked(&part)).join(";").trim_end_matches(';')));
        }
        for (column, name) in [("Organization Title", "TITLE"), ("Nickname", "NICKNAME"), ("Notes", "NOTE")] {
            let value = text(column);
            if !value.is_empty() {
                lines.push(format!("{name}:{}", marked(&value)));
            }
        }
        let born = at("Birthday").and_then(|at| row.get(at)).unwrap_or(&Value::Nothing);
        match born.moment() {
            Some(day) => lines.push(format!("BDAY:{}", day.day().iso())),
            None if !born.text().is_empty() => lines.push(format!("BDAY:{}", born.text())),
            None => {}
        }
        let labels: Vec<String> = text("Labels")
            .split(" ::: ")
            .flat_map(|part| part.split([',', ';']))
            .map(|one| marked(one.trim()))
            .filter(|one| !one.is_empty() && !one.starts_with("* "))
            .collect();
        if !labels.is_empty() {
            lines.push(format!("CATEGORIES:{}", labels.join(",")));
        }
        // Labels of its own stand in a line for the same group.
        let mut group = 0;
        let mut add = |name: &str, label: &str, value: String, is_phone: bool| {
            let known = kinds(label, is_phone);
            if known.is_empty() && !label.trim().is_empty() {
                group += 1;
                lines.extend([format!("item{group}.{name}:{value}"), format!("item{group}.X-ABLabel:{}", marked(label.trim()))]);
            } else {
                lines.push(format!("{name}{known}:{value}"));
            }
        };
        for at in 1..=MOST {
            let of_outlook = ["", "Mobile", "Work", "Home", ""];
            for (of, name) in [("Phone", "TEL"), ("E-mail", "EMAIL"), ("Website", "URL")] {
                let value = text(&format!("{of} {at} - Value"));
                let label = format!("{of} {at} - Label");
                // Without a column for it the names of Outlook tell what each number is.
                let label = if of == "Phone" && !names.iter().flatten().any(|name| *name == label) {
                    of_outlook.get(at).copied().unwrap_or("").to_owned()
                } else {
                    text(&label)
                };
                for one in value.split(" ::: ").filter(|one| !one.trim().is_empty()) {
                    add(name, &label, if name == "URL" { one.trim().to_owned() } else { marked(one.trim()) }, name == "TEL");
                }
            }
            let place = PLACES.map(|part| marked(&text(&format!("Address {at} - {part}"))));
            let formatted = text(&format!("Address {at} - Formatted"));
            let label = text(&format!("Address {at} - Label"));
            let label = if label.is_empty() {
                ["", "Work", "Home"]
                    .get(at)
                    .filter(|_| names.iter().flatten().all(|name| !name.ends_with("Label")))
                    .copied()
                    .unwrap_or("")
                    .to_owned()
            } else {
                label
            };
            if place.iter().any(|part| !part.is_empty()) {
                add("ADR", &label, place.join(";"), false);
            } else if !formatted.is_empty() {
                add("ADR", &label, format!(";;{};;;;", marked(&formatted)), false);
            }
        }
        lines.push("END:VCARD".to_owned());
        lines.iter().for_each(|line| out += &folded(line));
    }
    out
}

/// The parts of a whole name, as a card has them. That of a company has none.
fn split(whole: &str, company: &str) -> [String; 5] {
    let (first, last) = whole.rsplit_once(' ').filter(|_| whole != company).unwrap_or(("", ""));
    [last.to_owned(), first.to_owned(), String::new(), String::new(), String::new()]
}

#[cfg(test)]
mod tests {
    use super::super::cards;
    use super::*;

    const TEXT: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Şen;İrem;;Dr.;\r\nFN:Dr. İrem Şen\r\nORG:Mill\\, Inc.;Paper\r\nTITLE:Lead\r\nNOTE:a\\nb\r\n\
        BDAY:1990-05-14\r\nCATEGORIES:Work,Friends\r\nTEL;TYPE=CELL:+90 555 000 11 22\r\nEMAIL;TYPE=WORK:i@example.com\r\nitem1.URL:https://example.com\r\n\
        item1.X-ABLabel:Shop\r\nADR;TYPE=HOME:;;Long Street 1;Town;;34000;Land\r\nEND:VCARD\r\n";

    #[test]
    fn cards_go_into_a_list_and_back() {
        let (first, lost) = list(&cards::read(TEXT));
        assert!(lost.is_none());
        assert!(
            first.columns.iter().any(|name| name == "Phone 1 - Value") && !first.columns.iter().any(|name| name == "Nickname")
        );
        let written = write(&columns_of(&first.columns).unwrap(), &first.rows);
        assert_eq!(list(&cards::read(&written)).0, first);
        assert!(
            written.contains("TEL;TYPE=CELL:+90 555 000 11 22\r\n") && written.contains("item1.X-ABLabel:Shop\r\n"),
            "{written}"
        );
    }

    #[test]
    fn a_list_of_any_program_becomes_cards() {
        let names = ["Ad Soyad", "Cep Telefonu", "E-posta", "Fiyat"].map(str::to_owned);
        let known = columns_of(&names).unwrap();
        assert_eq!(known[3], None);
        let written = write(&known, &[["Ali Veli Can", "0555", "a@example.com", "3"].map(Value::words).to_vec()]);
        assert!(
            written.contains("N:Can;Ali Veli;;;\r\nFN:Ali Veli Can\r\n") && written.contains("TEL;TYPE=CELL:0555\r\n"),
            "{written}"
        );
        assert!(columns_of(&["Name".into(), "Price".into()]).is_none());
        let outlook = ["First Name", "Last Name", "Business Street", "Home City", "Home Phone"].map(str::to_owned);
        let written = write(&columns_of(&outlook).unwrap(), &[["A", "B", "Road 1", "Town", "1"].map(Value::words).to_vec()]);
        assert!(
            written.contains("ADR;TYPE=WORK:;;Road 1;;;;\r\n") && written.contains("TEL;TYPE=HOME;TYPE=VOICE:1\r\n"),
            "{written}"
        );
    }

    #[test]
    fn cards_can_be_read() {
        let text = crate::writing::in_markdown(&document(&cards::read(TEXT)));
        assert!(text.starts_with("## Dr. İrem Şen\n\n**Company:** Lead, Paper, Mill, Inc."), "{text}");
        assert!(text.contains("**Address (home):** Long Street 1, 34000 Town, Land"), "{text}");
    }
}
