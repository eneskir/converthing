//! Finds out what the values of a plain table are. A value becomes a number or a day only when it is shown again exactly as it
//! was written; whatever could mean two things, or is a name made of digits, stays text.

use std::borrow::Cow;

use super::look::{self, Decimal, Marks};
use super::{Book, Case, Cell};

/// A value as it stands in a file.
#[derive(Clone, Debug)]
pub struct Field<'a> {
    pub text: Cow<'a, str>,
    pub is_quoted: bool,
}

impl<'a> Field<'a> {
    pub fn plain(text: impl Into<Cow<'a, str>>) -> Self {
        Self { text: text.into(), is_quoted: false }
    }
}

#[derive(Clone, Copy)]
pub struct Rules {
    pub separator: Option<char>,
    /// Whether quotation marks say that a value is text, whatever it looks like.
    pub are_quotes_told: bool,
    /// How many rows are known to name the columns.
    pub names: Option<usize>,
}

pub struct Guessed {
    pub rows: Vec<Vec<Cell>>,
    pub has_header: bool,
    pub marks: Marks,
    /// Whether something stayed text because it could mean two things.
    pub is_unsure: bool,
}

/// More digits than programs can count with.
const MOST_DIGITS: usize = 15;

const fn marks(decimal: char, group: char) -> Marks {
    Marks { decimal, group }
}

/// The ways to write a number, the most usual ones first.
const WAYS: [Marks; 8] = [
    Marks::POINT,
    Marks::COMMA,
    marks(',', '\u{A0}'),
    marks(',', '\u{202F}'),
    marks(',', ' '),
    marks('.', '\''),
    marks('.', '\u{A0}'),
    marks('.', ' '),
];

const UNITS: [&str; 17] = ["$", "€", "£", "¥", "₺", "₽", "₹", "₩", "₴", "₸", "₼", "TL", "TRY", "USD", "EUR", "GBP", "CHF"];

/// The number a text means when it is written this way, with a point for the decimals, and the code that shows it as it was.
fn number(text: &str, marks: Marks) -> Option<(Cow<'_, str>, String)> {
    let (is_negative, rest) = text.strip_prefix('-').map_or((false, text), |rest| (true, rest));
    let unit = UNITS.iter().find_map(|unit| rest.strip_prefix(unit).map(|rest| (*unit, rest)));
    let (before, rest) = unit.map_or((None, rest), |(unit, rest)| (Some(unit), rest));
    let room = |text: &str| {
        if text.starts_with(' ') {
            " "
        } else if text.starts_with('\u{A0}') {
            "\u{A0}"
        } else {
            ""
        }
    };
    let gap = if before.is_some() { room(rest) } else { "" };
    let rest = &rest[gap.len()..];
    let end = rest.rfind(|sign: char| sign.is_ascii_digit())? + 1;
    let (body, tail) = rest.split_at(end);
    let tail_gap = room(tail);
    let after = &tail[tail_gap.len()..];
    let is_percent = after == "%";
    if !after.is_empty() && !is_percent && (before.is_some() || !UNITS.contains(&after))
        || after.is_empty() && !tail_gap.is_empty()
    {
        return None;
    }
    let (body, power) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at..])),
        None => (body, None),
    };
    let (whole, part) = body.split_once(marks.decimal).map_or((body, None), |(whole, part)| (whole, Some(part)));
    let is_right = |digits: &str| !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    let is_grouped = whole.contains(marks.group);
    let mut groups = whole.split(marks.group);
    let first = groups.next()?;
    let are_whole = if is_grouped {
        is_right(first) && first.len() <= 3 && groups.all(|group| is_right(group) && group.len() == 3)
    } else {
        whole.is_empty() && part.is_some() || is_right(whole)
    };
    if !are_whole
        || part.is_some_and(|part| !is_right(part))
        || first.len() + usize::from(is_grouped) > 1 && first.starts_with('0')
    {
        return None;
    }
    let digits =
        whole.bytes().chain(part.unwrap_or_default().bytes()).filter(u8::is_ascii_digit).skip_while(|&digit| digit == b'0');
    let count = digits.count();
    let is_plain = before.is_none() && tail.is_empty() && !is_grouped && !whole.is_empty();
    let places = part.map_or(0, str::len);
    if count > MOST_DIGITS && !(is_plain && part.is_some() && is_exact(text, marks)) {
        return None;
    }
    if is_plain && power.is_none() && marks.decimal == '.' && (part.is_none() || !text.ends_with('0')) {
        // More digits than that would be shown as a power of ten.
        let code = if places == 0 && whole.len() > 11 { "0" } else { "" };
        return Some((Cow::Borrowed(text), code.to_owned()));
    }
    let sign = if is_negative { "-" } else { "" };
    let whole_digits: String = if whole.is_empty() { "0".into() } else { whole.split(marks.group).collect() };
    let mut value = part.map_or_else(|| format!("{sign}{whole_digits}"), |part| format!("{sign}{whole_digits}.{part}"));
    let mut code = if is_grouped {
        "#,##0"
    } else if whole.is_empty() {
        ""
    } else {
        "0"
    }
    .to_owned();
    if places > 0 {
        code += &format!(".{}", "0".repeat(places));
    }
    if let Some(power) = power {
        let sign = power[1..].chars().next().filter(|sign| ['+', '-'].contains(sign));
        let digits = power[1..].trim_start_matches(['+', '-']);
        // Without a point and a sign it is rather a name: 2E10.
        if !is_plain || sign.is_none() || !is_right(digits) || whole.len() != 1 {
            return None;
        }
        code += &format!("{}+{}", &power[..1], "0".repeat(digits.len()));
        value += power;
        Decimal::read(&value)?;
    }
    let quoted = |unit: &str| format!("\"{unit}\"");
    if is_percent {
        value = look::shifted(&value, -2)?;
        code += if tail_gap.is_empty() { "%" } else { "\" \"%" };
    } else if let Some(unit) = before {
        code = quoted(&format!("{unit}{gap}")) + &code;
    } else if !after.is_empty() {
        code += &quoted(&format!("{tail_gap}{after}"));
    }
    Some((Cow::Owned(value), code))
}

/// Whether a program that counts with 53 bits gives the same digits back.
fn is_exact(text: &str, marks: Marks) -> bool {
    marks.decimal == '.' && text.parse::<f64>().is_ok_and(|value| value.to_string() == text)
}

pub fn is_number(text: &str) -> bool {
    has_digits_first(text) && (is_code(text) || WAYS.iter().any(|&marks| number(text, marks).is_some()))
}

/// Most values are no numbers, and this tells it fast.
fn has_digits_first(text: &str) -> bool {
    text.len() < 64
        && text.bytes().any(|byte| byte.is_ascii_digit())
        && !text.starts_with(|sign: char| sign.is_alphabetic() && !"TUEGC".contains(sign))
}

/// A name made of digits: a postal code, a telephone, a card.
fn is_code(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let is_all_digits = !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    let is_long = digits.len() > 1 && digits.starts_with('0') || digits.len() > MOST_DIGITS;
    is_all_digits && (is_long || text.starts_with('+'))
        || text.starts_with('+') && digits.starts_with(|sign: char| sign.is_ascii_digit())
}

pub fn truth(text: &str) -> Option<Cell> {
    Some(match text {
        "TRUE" => Cell::Truth(true, Case::Large),
        "FALSE" => Cell::Truth(false, Case::Large),
        "true" => Cell::Truth(true, Case::Small),
        "false" => Cell::Truth(false, Case::Small),
        "True" => Cell::Truth(true, Case::Title),
        "False" => Cell::Truth(false, Case::Title),
        _ => return None,
    })
}

/// Whether a text that stands there bare could be taken for something else.
pub fn is_like_a_value(text: &str) -> bool {
    text.is_empty() || is_number(text) || truth(text).is_some() || Date::read(text).is_some() || text.starts_with(['[', '{', '"'])
}

/// What a day begins with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Year,
    Day,
    Month,
}

/// A day as three numbers, and the time after it.
struct Date<'a> {
    parts: [&'a str; 3],
    sign: char,
    time: &'a str,
}

impl<'a> Date<'a> {
    fn read(text: &'a str) -> Option<Self> {
        if text.len() < 8 || !text.starts_with(|sign: char| sign.is_ascii_digit()) {
            return None;
        }
        let (date, time) = text.split_at(text.find(['T', ' ']).unwrap_or(text.len()));
        let sign = date.chars().find(|sign| !sign.is_ascii_digit()).filter(|sign| ['-', '/', '.'].contains(sign))?;
        let mut parts = date.split(sign);
        let parts = [parts.next()?, parts.next()?, parts.next().filter(|_| parts.next().is_none())?];
        let are_digits = parts.iter().all(|part| !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit()));
        let is_date = are_digits && matches!(parts.map(str::len), [4, 1 | 2, 1 | 2] | [1 | 2, 1 | 2, 4]);
        is_date.then_some(Self { parts, sign, time })
    }

    /// What is known of the order from this day alone.
    fn order(&self) -> Option<Order> {
        let [first, second] = [self.parts[0], self.parts[1]].map(|part| part.parse().unwrap_or(0));
        match () {
            () if first > 31 => Some(Order::Year),
            // Nobody writes the month first with points between.
            () if self.sign == '.' || first > 12 => Some(Order::Day),
            () if second > 12 => Some(Order::Month),
            () => None,
        }
    }

    /// The moment as spreadsheets count it, and the code that shows it as it was written.
    fn moment(&self, order: Order) -> Option<(f64, String)> {
        // In the first two months of 1900 programs do not agree.
        const FIRST: i64 = 61;
        let places = match order {
            Order::Year => ["y", "m", "d"],
            Order::Day => ["d", "m", "y"],
            Order::Month => ["m", "d", "y"],
        };
        let part = |name: &str| places.iter().position(|place| *place == name).and_then(|at| self.parts[at].parse::<u32>().ok());
        let day = look::number_of(i64::from(part("y")?), part("m")?, part("d")?).filter(|&day| day >= FIRST)?;
        let codes: Vec<_> = places.iter().zip(self.parts).map(|(place, part)| place.repeat(part.len())).collect();
        let sign = if self.sign == '/' { "\\/".to_owned() } else { self.sign.to_string() };
        let mut code = codes.join(&sign);
        let mut seconds = 0.0;
        if let Some(room) = self.time.chars().next() {
            let clock: Vec<&str> = self.time[1..].split(':').collect();
            let widths: Vec<_> = clock.iter().map(|part| part.len()).collect();
            let numbers = clock.iter().map(|part| part.parse::<f64>().ok()).collect::<Option<Vec<_>>>()?;
            let is_clock = self.time[1..].bytes().all(|sign| sign.is_ascii_digit() || b":.".contains(&sign));
            let times = match widths[..] {
                [2, 2] => "hh:mm",
                [2, 2, 2] => "hh:mm:ss",
                [2, 2, 6] if clock[2].as_bytes()[2] == b'.' => "hh:mm:ss.000",
                _ => return None,
            };
            if !is_clock || numbers[0] > 23.0 || numbers[1..].iter().any(|&number| number >= 60.0) {
                return None;
            }
            seconds = numbers[0] * 3600.0 + numbers[1] * 60.0 + numbers.get(2).unwrap_or(&0.0);
            code += &if room == 'T' { format!("\\T{times}") } else { format!(" {times}") };
        }
        Some((day as f64 + seconds / 86_400.0, code))
    }
}

/// What the values of a column are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Plan {
    Words,
    /// Each on its own a number or a text.
    Numbers,
    Truths,
    Days(Order),
    /// Each of them on its own, as behind the names of settings.
    Settings,
}

impl Rules {
    fn is_told_as_text(self, field: &Field) -> bool {
        self.are_quotes_told && field.is_quoted
    }
}

/// The plan of a column, and whether its days could mean two things.
fn plan<'f, 'a: 'f>(fields: impl Iterator<Item = &'f Field<'a>> + Clone, rules: Rules) -> (Plan, bool) {
    let mut fields = fields.filter(|field| !field.text.is_empty()).peekable();
    let Some(first) = fields.peek() else { return (Plan::Words, false) };
    if truth(&first.text).is_some() {
        let are_all = fields.clone().all(|field| truth(&field.text).is_some() && !rules.is_told_as_text(field));
        return (if are_all { Plan::Truths } else { Plan::Words }, false);
    }
    if let Some(date) = Date::read(&first.text) {
        return plan_of_days(fields, rules, date.sign);
    }
    let is_named = fields.any(|field| !rules.is_told_as_text(field) && is_code(&field.text));
    (if is_named { Plan::Words } else { Plan::Numbers }, false)
}

fn plan_of_days<'f, 'a: 'f>(fields: impl Iterator<Item = &'f Field<'a>> + Clone, rules: Rules, sign: char) -> (Plan, bool) {
    let mut order = None;
    for field in fields.clone() {
        let Some(date) = Date::read(&field.text).filter(|date| date.sign == sign && !rules.is_told_as_text(field)) else {
            return (Plan::Words, false);
        };
        match (order, date.order()) {
            (Some(one), Some(other)) if one != other => return (Plan::Words, false),
            (_, Some(other)) => order = Some(other),
            _ => {}
        }
    }
    let Some(order) = order else { return (Plan::Words, true) };
    let are_right = fields.into_iter().all(|field| Date::read(&field.text).and_then(|date| date.moment(order)).is_some());
    (if are_right { Plan::Days(order) } else { Plan::Words }, false)
}

/// How the numbers of a file are written, and whether some of them could mean two things.
fn marks_of(rows: &[Vec<Field>], rules: Rules) -> (Option<Marks>, bool) {
    const ENOUGH: usize = 100_000;
    let mut fits = [0_usize; WAYS.len()];
    let mut seen = 0;
    let fields = rows
        .iter()
        .flatten()
        .filter(|field| !rules.is_told_as_text(field) && has_digits_first(&field.text) && !is_code(&field.text));
    for field in fields {
        let read = WAYS.map(|marks| number(&field.text, marks).map(|(digits, _)| digits));
        if read.iter().all(|other| *other == read[0]) {
            continue;
        }
        fits.iter_mut().zip(&read).for_each(|(count, read)| *count += usize::from(read.is_some()));
        seen += 1;
        if seen == ENOUGH {
            break;
        }
    }
    if seen == 0 {
        return (None, false);
    }
    let most = fits.iter().copied().max().unwrap_or(0);
    let is_best = |marks: Marks| WAYS.iter().zip(fits).any(|(way, count)| *way == marks && count == most);
    let is_mixed = most < seen;
    let found = match (is_best(Marks::POINT), is_best(Marks::COMMA), rules.separator) {
        // `1,500` or `1.500`, and nothing else to tell what it means. A comma inside of a file with commas groups, and one
        // in a file with semicolons is there because the comma was needed for the decimals.
        (true, true, Some(',')) => Some(Marks::POINT),
        (true, true, Some(';')) => fields_have(rows, ',').then_some(Marks::COMMA),
        (true, true, _) => None,
        (true, ..) => Some(Marks::POINT),
        (_, true, _) => Some(Marks::COMMA),
        _ => WAYS.into_iter().find(|&way| is_best(way)),
    };
    (found, is_mixed || found.is_none())
}

fn fields_have(rows: &[Vec<Field>], sign: char) -> bool {
    rows.iter().flatten().any(|field| field.text.contains(sign) && is_number(&field.text))
}

/// Whether the first row names the columns.
fn is_header(rows: &[Vec<Field>], width: usize, plans: &[(Plan, bool)], rules: Rules, marks: Option<Marks>) -> bool {
    let Some(first) = rows.first() else { return false };
    let names: Vec<_> = first.iter().filter(|field| !field.text.is_empty()).collect();
    let mut different: Vec<_> = names.iter().map(|field| field.text.as_ref()).collect();
    different.sort_unstable();
    different.dedup();
    let is_year = |field: &Field| field.text.len() == 4 && field.text.parse().is_ok_and(|year: u32| (1900..2100).contains(&year));
    let is_name = |field: &Field| rules.is_told_as_text(field) || !is_like_a_value(&field.text) || truth(&field.text).is_some();
    let are_names = names.iter().all(|field| is_name(field))
        || names.first().is_some_and(|field| is_name(field)) && names.iter().skip(1).all(|field| is_year(field));
    let are_enough = names.len() * 3 >= width * 2 && different.len() == names.len();
    if !are_names || !are_enough || !rows[1..].iter().any(|row| !row.is_empty()) {
        return false;
    }
    let below = |at: usize| rows[1..].iter().filter_map(move |row| row.get(at)).filter(|field| !field.text.is_empty());
    let is_typed = |at: usize, plan: Plan, is_unsure: bool| match plan {
        Plan::Words => is_unsure || below(at).any(|field| is_code(&field.text)),
        Plan::Numbers => marks.is_some_and(|marks| below(at).any(|field| number(&field.text, marks).is_some())),
        Plan::Truths | Plan::Days(_) | Plan::Settings => true,
    };
    let is_told = plans.iter().enumerate().any(|(at, &(plan, is_unsure))| is_typed(at, plan, is_unsure));
    let is_repeated =
        first.iter().enumerate().any(|(at, name)| !name.text.is_empty() && below(at).any(|field| field.text == name.text));
    is_told || width > 1 && !is_repeated
}

/// Turns the values of a table into cells, column by column.
pub fn typed(rows: Vec<Vec<Field>>, rules: Rules, book: &mut Book) -> Guessed {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let (marks, mut is_unsure) = marks_of(&rows, rules);
    let plans = |from: usize| -> Vec<_> {
        (0..width).map(|at| plan(rows[from..].iter().filter_map(move |row| row.get(at)), rules)).collect()
    };
    let mut plans_below = plans(rules.names.unwrap_or(1).min(rows.len()));
    let whole_numbers = marks.unwrap_or(Marks::POINT);
    let has_header = match rules.names {
        Some(names) => names > 0,
        None => is_header(&rows, width, &plans_below, rules, Some(whole_numbers)),
    };
    if !has_header {
        plans_below = plans(0);
    }
    let is_settings = rows.first().is_some_and(|names| names.iter().map(|field| &*field.text).eq(["key", "value"]));
    if has_header && is_settings {
        plans_below[1] = (Plan::Settings, false);
    }
    is_unsure |= plans_below.iter().any(|(_, is_unsure)| *is_unsure);
    let mut cells = Vec::with_capacity(rows.len());
    for (number, row) in rows.into_iter().enumerate() {
        let is_name = has_header && number < rules.names.unwrap_or(1);
        let cell = |(field, &(plan, _)): (Field, &(Plan, bool))| {
            if field.text.is_empty() {
                return if rules.is_told_as_text(&field) { Cell::Text("".into()) } else { Cell::Empty };
            }
            let is_text = is_name || rules.is_told_as_text(&field);
            let plan = if is_text { Plan::Words } else { plan };
            cell_of(&field.text, plan, marks, book).unwrap_or_else(|| Cell::Text(field.text.into()))
        };
        cells.push(row.into_iter().zip(&plans_below).map(cell).collect());
    }
    Guessed { rows: cells, has_header, marks: whole_numbers, is_unsure }
}

/// Whether the first row of cells names what stands below: texts above something else.
pub fn has_names(rows: &[Vec<Cell>]) -> bool {
    let Some(first) = rows.first() else { return false };
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let names: Vec<_> = first.iter().filter_map(|cell| if let Cell::Text(text) = cell { Some(text) } else { None }).collect();
    let are_all =
        names.len() == first.iter().filter(|cell| !cell.is_empty()).count() && names.len() * 3 >= width * 2 && !names.is_empty();
    let below = |at: usize| rows[1..].iter().filter_map(move |row| row.get(at)).filter(|cell| !cell.is_empty());
    let is_other = (0..width).any(|at| below(at).any(|cell| !matches!(cell, Cell::Text(_))));
    let is_repeated = first.iter().enumerate().any(|(at, name)| !name.is_empty() && below(at).any(|cell| cell == name));
    are_all && (is_other || width > 1 && !is_repeated && rows[1..].iter().any(|row| !row.is_empty()))
}

/// Makes days of the columns that have nothing but days in the international form.
pub fn days_of_texts(rows: &mut [Vec<Cell>], book: &mut Book) {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    for at in 0..width {
        let mut days = Vec::new();
        for (number, row) in rows.iter().enumerate() {
            let day = match row.get(at) {
                None | Some(Cell::Empty) => continue,
                Some(Cell::Text(text)) => {
                    moment(text, book).filter(|day| matches!(day, Cell::Moment(value, _) if look::iso(*value) == **text))
                }
                Some(_) => None,
            };
            match day {
                Some(day) => days.push((number, day)),
                None => {
                    days.clear();
                    break;
                }
            }
        }
        for (number, day) in days {
            rows[number][at] = day;
        }
    }
}

/// The moment that a text of the international form means.
pub fn moment(text: &str, book: &mut Book) -> Option<Cell> {
    let (moment, code) = Date::read(text).filter(|date| date.order() == Some(Order::Year))?.moment(Order::Year)?;
    Some(Cell::Moment(moment, book.look(&code)))
}

fn cell_of(text: &str, plan: Plan, marks: Option<Marks>, book: &mut Book) -> Option<Cell> {
    match plan {
        Plan::Words => None,
        Plan::Truths => truth(text),
        Plan::Settings if is_code(text) => None,
        Plan::Settings => truth(text).or_else(|| cell_of(text, Plan::Numbers, marks.or(Some(Marks::POINT)), book)),
        Plan::Days(order) => {
            let (moment, code) = Date::read(text)?.moment(order)?;
            (look::moment(moment, &code) == text).then(|| Cell::Moment(moment, book.look(&code)))
        }
        Plan::Numbers => {
            if !has_digits_first(text) || is_code(text) {
                return None;
            }
            let (digits, code) = match marks {
                Some(marks) => number(text, marks)?,
                // It means the same however numbers are written, or it stays text.
                None => {
                    let read = [Marks::POINT, Marks::COMMA].map(|marks| number(text, marks));
                    let [Some(one), Some(other)] = read else { return None };
                    if one.0 != other.0 {
                        return None;
                    }
                    one
                }
            };
            let is_same = code.is_empty() || look::number(&digits, &code, marks.unwrap_or(Marks::POINT)).as_deref() == Some(text);
            is_same.then(|| Cell::Number(digits.into(), book.look(&code)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn guessed(rows: &[&[&str]], separator: char) -> (Book, Guessed) {
        let mut book = Book::new(Source::Written);
        let rows = rows.iter().map(|row| row.iter().map(|&text| Field::plain(text)).collect()).collect();
        let guessed = typed(rows, Rules { separator: Some(separator), are_quotes_told: false, names: None }, &mut book);
        book.marks = guessed.marks;
        (book, guessed)
    }

    fn column(values: &[&str], separator: char) -> Vec<Cell> {
        let rows: Vec<Vec<&str>> = std::iter::once(vec!["name"]).chain(values.iter().map(|&value| vec![value])).collect();
        let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        let (book, guessed) = guessed(&rows, separator);
        let shown: Vec<_> = guessed.rows.iter().map(|row| book.shown(&row[0]).into_owned()).collect();
        assert_eq!(shown[1..], *values, "what is shown is what was written");
        guessed.rows.into_iter().skip(1).map(|mut row| row.remove(0)).collect()
    }

    fn digits(cells: &[Cell]) -> Vec<Option<&str>> {
        cells.iter().map(|cell| if let Cell::Number(digits, _) = cell { Some(&**digits) } else { None }).collect()
    }

    #[test]
    fn names_made_of_digits_stay_text() {
        for values in [
            &["00420", "11000"][..],
            &["4111111111111111", "12"],
            &["+905321234567", "5"],
            &["05321234567", "1"],
            &["TR330006100519786457841326"],
            &["1-2", "3/4", "MARCH1", "SEPT2", "2E10", "1E5", "12:30", "1.2.3", "10.0.0.1"],
            &["0532 123 45 67"],
            &["٤٢"],
        ] {
            assert!(column(values, ',').iter().all(|cell| matches!(cell, Cell::Text(_))), "{values:?}");
        }
    }

    #[test]
    fn numbers_are_known_however_they_are_written() {
        assert_eq!(digits(&column(&["1", "-2.50", "0.5"], ',')), [Some("1"), Some("-2.50"), Some("0.5")]);
        assert_eq!(digits(&column(&["1.234,50", "7", "0,5"], ';')), [Some("1234.50"), Some("7"), Some("0.5")]);
        assert_eq!(digits(&column(&["1,234.50", "1,234"], ',')), [Some("1234.50"), Some("1234")]);
        assert_eq!(digits(&column(&["1,500", "2,750"], ';')), [Some("1.500"), Some("2.750")]);
        assert_eq!(digits(&column(&["1.500", "2.750"], ',')), [Some("1.500"), Some("2.750")]);
        assert_eq!(digits(&column(&["1.500", "2.750", "3"], ';')), [None, None, Some("3")]);
        assert_eq!(digits(&column(&["1\u{A0}234,5", "12,25"], ';')), [Some("1234.5"), Some("12.25")]);
        assert_eq!(digits(&column(&["12%", "7.5%"], ',')), [Some("0.12"), Some("0.075")]);
        assert_eq!(digits(&column(&["$1,200.00", "-$5.50"], ',')), [Some("1200.00"), Some("-5.50")]);
        assert_eq!(digits(&column(&["12,50 ₺", "3,00 TL"], ';')), [Some("12.50"), Some("3.00")]);
        assert_eq!(digits(&column(&["1.5e-05", "2.25E+10", "0.30000000000000004"], ',')).iter().flatten().count(), 3);
        assert_eq!(digits(&column(&["123456789012", ".5"], ',')), [Some("123456789012"), Some("0.5")]);
        assert_eq!(digits(&column(&["12", "none", ""], ',')), [Some("12"), None, None]);
    }

    #[test]
    fn days_are_known_only_when_they_can_mean_one_thing() {
        let days = |values: &[&str]| column(values, ',').iter().all(|cell| matches!(cell, Cell::Moment(..)));
        assert!(days(&["2024-03-05", "2023-12-31"]));
        assert!(days(&["5.3.2024", "31.12.2023"]));
        assert!(days(&["05/03/2024", "31/12/2023"]) && days(&["03/05/2024", "12/31/2023"]));
        assert!(days(&["2024-03-05T14:30:00", "2024-03-05 09:05"]));
        assert!(!days(&["05/03/2024", "04/03/2024"]) && !days(&["2024-02-30"]) && !days(&["2024-03-05", "soon"]));
        assert!(!days(&["1850-01-01"]) && !days(&["2024-03-05T14:30:00Z"]) && !days(&["13/13/2024"]));
        let (_, guessed) = guessed(&[&["day"], &["05/03/2024"]], ',');
        assert!(guessed.is_unsure);
    }

    #[test]
    fn a_first_row_of_names_is_a_header() {
        let has_header = |rows: &[&[&str]]| guessed(rows, ',').1.has_header;
        assert!(has_header(&[&["Ad", "Adet"], &["Elma", "3"]]));
        assert!(has_header(&[&["City", "Country"], &["Ankara", "Türkiye"]]));
        assert!(has_header(&[&["Country", "2019", "2020"], &["TR", "1", "2"]]));
        assert!(!has_header(&[&["1", "2"], &["3", "4"]]));
        assert!(!has_header(&[&["Ankara"], &["Adana"]]));
        assert!(!has_header(&[&["Report"], &["Ad", "Adet", "Fiyat"], &["Elma", "3", "4"]]));
        assert!(!has_header(&[&["a", "b"]]));
    }
}
