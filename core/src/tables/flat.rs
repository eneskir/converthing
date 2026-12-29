//! Nested values as tables, and tables as nested values. A value inside of another stands in a column that is called by the way to
//! it, such as `address.city` or `tags[0]`, and by these names the way back finds its place.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{Book, Case, Cell, Look, Sheet, Source, guess, look};
use crate::data::{self, Data, Map, is_number, read_json, write_json_short};
use crate::error::{Error, Result};

/// The names of the two columns that a map becomes, or of the first one when more is known of each name in it.
const NAME: &str = "key";
const VALUE: &str = "value";

const LOST_NAMES: &str = "the names around the table are not in it";
const EMPTY: &str = "values that are missing and values that are null are both empty cells";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Step {
    Name(Rc<str>),
    At(usize),
}

/// Whether the name can follow a point, so that `Rev 1.0` and `Mr. Smith` are no ways to anywhere.
fn can_follow(name: &str) -> bool {
    name.starts_with(|sign: char| sign.is_alphabetic() || "_$@#-".contains(sign))
        && !name.contains(|sign: char| sign.is_whitespace() || ".[]\"".contains(sign))
}

fn written(steps: &[Step]) -> String {
    let bracketed = |name: &str| format!("[{}]", write_json_short(&Data::text(name)));
    if let [Step::Name(name)] = steps {
        let is_plain = !name.is_empty() && read(name).is_none_or(|steps| steps.len() == 1);
        return if is_plain { name.to_string() } else { bracketed(name) };
    }
    let mut out = String::new();
    for (at, step) in steps.iter().enumerate() {
        out += &match step {
            Step::At(number) => format!("[{number}]"),
            Step::Name(name)
                if at == 0 && !name.trim().is_empty() && name.trim() == &**name && !name.contains(['.', '[', ']', '"']) =>
            {
                name.to_string()
            }
            Step::Name(name) if at > 0 && can_follow(name) => format!(".{name}"),
            Step::Name(name) => bracketed(name),
        };
    }
    out
}

/// The names of columns. Where only one begins this way, a point would mean nothing to `Shape::of_names`.
fn all_written(ways: &[Vec<Step>]) -> Vec<String> {
    let mut counts: HashMap<&Step, usize> = HashMap::new();
    ways.iter().filter_map(|way| way.first()).for_each(|step| *counts.entry(step).or_insert(0) += 1);
    let name = |way: &Vec<Step>| {
        let name = written(way);
        let is_alone = way.len() > 1 && way.first().and_then(|step| counts.get(step)) == Some(&1) && !name.contains('[');
        match way.last() {
            Some(Step::Name(last)) if is_alone => {
                format!("{}[{}]", written(&way[..way.len() - 1]), write_json_short(&Data::Text(last.clone())))
            }
            _ => name,
        }
    };
    ways.iter().map(name).collect()
}

/// The steps that a name of a column means, if it means any.
fn read(name: &str) -> Option<Vec<Step>> {
    /// A list from a table is not longer.
    const LAST: usize = 10_000;
    /// Nothing that somebody wrote goes deeper.
    const DEEPEST: usize = 100;
    let mut steps = Vec::new();
    let mut rest = name;
    if !rest.starts_with('[') {
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        steps.push(Step::Name(rest[..end].into()));
        rest = &rest[end..];
        if end == 0 {
            return None;
        }
    }
    while !rest.is_empty() {
        if steps.len() == DEEPEST {
            return None;
        }
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            steps.push(Some(&after[..end]).filter(|name| can_follow(name)).map(|name| Step::Name(name.into()))?);
            rest = &after[end..];
            continue;
        }
        let after = rest.strip_prefix('[')?;
        let end = if after.starts_with('"') { after.find("\"]")? + 1 } else { after.find(']')? };
        steps.push(match read_json(&after[..end]).ok()?.data {
            Data::Text(name) => Step::Name(name),
            Data::Number(number) => Step::At(number.parse().ok().filter(|&at| at <= LAST && !steps.is_empty())?),
            _ => return None,
        });
        rest = &after[end + 1..];
    }
    Some(steps)
}

/// How much of the nested values gets columns of its own. The rest stands in one cell each, as JSON.
#[derive(Clone, Copy)]
struct Limits {
    list: usize,
    depth: usize,
}

const LIMITS: [Limits; 4] = [
    Limits { list: 10, depth: 100 },
    Limits { list: 3, depth: 100 },
    Limits { list: 0, depth: 100 },
    Limits { list: 0, depth: 1 },
];

impl Limits {
    fn is_value(self, data: &Data, depth: usize) -> bool {
        match data {
            Data::List(list) => list.is_empty() || list.len() > self.list || depth >= self.depth,
            Data::Map(map) => map.is_empty() || depth >= self.depth,
            _ => true,
        }
    }
}

/// The columns that values need, in the order in which they are met, with everything of one name side by side.
#[derive(Default)]
struct Shape {
    steps: Vec<(Step, Self)>,
    places: HashMap<Step, usize>,
    has_value: bool,
    /// Whether one of the values is too long, so that each of them stands in one cell.
    is_whole: bool,
    column: usize,
}

fn steps_of(data: &Data) -> impl Iterator<Item = (Step, &Data)> {
    let (list, map) = match data {
        Data::List(list) => (&list[..], &[][..]),
        Data::Map(map) => (&[][..], &map[..]),
        _ => (&[][..], &[][..]),
    };
    let list = list.iter().enumerate().map(|(at, value)| (Step::At(at), value));
    list.chain(map.iter().map(|(name, value)| (Step::Name(name.clone()), value)))
}

impl Shape {
    fn below(&mut self, step: Step) -> &mut Self {
        let at = *self.places.entry(step.clone()).or_insert_with(|| {
            self.steps.push((step, Self::default()));
            self.steps.len() - 1
        });
        &mut self.steps[at].1
    }

    fn grow(&mut self, data: &Data, limits: Limits, depth: usize) {
        if limits.is_value(data, depth) {
            self.has_value = true;
            self.is_whole |= matches!(data, Data::List(list) if !list.is_empty());
        } else {
            steps_of(data).for_each(|(step, value)| self.below(step).grow(value, limits, depth + 1));
        }
    }

    /// Gives every value its column, and tells the names of them all.
    fn number(&mut self, way: &mut Vec<Step>, ways: &mut Vec<Vec<Step>>) {
        if self.is_whole {
            self.steps.clear();
        }
        if self.has_value {
            self.column = ways.len();
            ways.push(way.clone());
        }
        for (step, shape) in &mut self.steps {
            way.push(step.clone());
            shape.number(way, ways);
            way.pop();
        }
    }

    fn fill(&self, data: &Data, limits: Limits, depth: usize, row: &mut [Cell]) {
        if self.is_whole || limits.is_value(data, depth) {
            row[self.column] = cell_of(data);
            return;
        }
        for (step, value) in steps_of(data) {
            if let Some((_, shape)) = self.places.get(&step).and_then(|&at| self.steps.get(at)) {
                shape.fill(value, limits, depth + 1, row);
            }
        }
    }

    /// The columns by their names, for these rows. `value` is what stands in one of them, in one column.
    fn of_rows(names: &[Rc<str>], rows: usize, value: &dyn Fn(usize, usize) -> Data) -> Self {
        let shape = Self::of_names(names, &HashSet::new());
        let is_no_way = |below: &Self| {
            below.has_gaps() || below.is_mixed() && (0..rows).any(|row| below.is_twofold(&|column| value(row, column)).1)
        };
        let plain: HashSet<Step> =
            shape.steps.iter().filter(|(_, below)| is_no_way(below)).map(|(step, _)| step.clone()).collect();
        if plain.is_empty() { shape } else { Self::of_names(names, &plain) }
    }

    /// Whether things of a list are missing here, which no list that became columns has.
    fn has_gaps(&self) -> bool {
        let mut places: Vec<usize> =
            self.steps.iter().filter_map(|(step, _)| if let Step::At(at) = step { Some(*at) } else { None }).collect();
        places.sort_unstable();
        places.into_iter().enumerate().any(|(count, at)| count != at) || self.steps.iter().any(|(_, below)| below.has_gaps())
    }

    /// Whether some name is that of a column and the beginning of others.
    fn is_mixed(&self) -> bool {
        !self.steps.is_empty() && (self.has_value || self.steps.iter().any(|(_, below)| below.is_mixed()))
    }

    /// Whether the cells hold anything, and whether one place has a value and others below it, which cannot both be there.
    fn is_twofold(&self, value: &dyn Fn(usize) -> Data) -> (bool, bool) {
        let own = self.has_value && value(self.column) != Data::Null;
        let below = self.steps.iter().map(|(_, below)| below.is_twofold(value));
        let (has_below, is_below) = below.fold((false, false), |sum, one| (sum.0 | one.0, sum.1 | one.1));
        (own || has_below, own && has_below || is_below)
    }

    /// The columns by their names. A point alone means nothing when no other column begins the same way, and where `plain` says so.
    fn of_names(names: &[Rc<str>], plain: &HashSet<Step>) -> Self {
        let ways: Vec<_> = names.iter().map(|name| read(name)).collect();
        let mut counts: HashMap<&Step, usize> = HashMap::new();
        ways.iter().flatten().for_each(|way| *counts.entry(&way[0]).or_insert(0) += 1);
        let mut shape = Self::default();
        for (column, (name, way)) in names.iter().zip(&ways).enumerate() {
            let is_way = |way: &&Vec<Step>| {
                let is_told = name.contains('[') || counts.get(&way[0]).is_some_and(|&count| count > 1);
                way.len() == 1 || is_told && !plain.contains(&way[0])
            };
            let own = [Step::Name(name.clone())];
            let way = way.as_ref().filter(is_way).map_or(&own[..], Vec::as_slice);
            // Two names can mean the same place.
            let is_taken = way.iter().fold(&mut shape, |shape, step| shape.below(step.clone())).has_value;
            let way = if is_taken { &own[..] } else { way };
            let place = way.iter().fold(&mut shape, |shape, step| shape.below(step.clone()));
            place.has_value = true;
            place.column = column;
        }
        shape
    }

    /// The value that the cells make, or nothing when all of them are empty.
    fn gather(&self, value: &dyn Fn(usize) -> Data) -> Option<Data> {
        let own = self.has_value.then(|| value(self.column)).filter(|value| *value != Data::Null);
        let below: Vec<_> = self.steps.iter().filter_map(|(step, shape)| Some((step, shape.gather(value)?))).collect();
        if below.is_empty() {
            return own;
        }
        if below.iter().any(|(step, _)| matches!(step, Step::Name(_))) {
            let name = |step: &Step| match step {
                Step::Name(name) => name.clone(),
                Step::At(number) => number.to_string().into(),
            };
            return Some(Data::Map(below.into_iter().map(|(step, value)| (name(step), value)).collect()));
        }
        let mut list = Vec::new();
        for (step, value) in below {
            if let Step::At(at) = *step {
                if list.len() <= at {
                    list.resize(at + 1, Data::Null);
                }
                list[at] = value;
            }
        }
        Some(Data::List(list))
    }

    /// The values of one row under their names.
    fn record(&self, value: &dyn Fn(usize) -> Data, is_missing_left_out: bool) -> Data {
        let mut map = Map::new();
        for (step, shape) in &self.steps {
            let Step::Name(name) = step else { continue };
            match shape.gather(value) {
                Some(value) => map.push((name.clone(), value)),
                None if shape.steps.is_empty() && !is_missing_left_out => map.push((name.clone(), Data::Null)),
                None => {}
            }
        }
        Data::Map(map)
    }
}

/// How the note for the way back ends when all numbers with many digits were numbers, and none of them a text.
const LONG: &str = "\"long\":true}";

/// Whether it is a number with more digits than Excel counts with, so that it stands there as a text.
fn is_long(text: &str) -> bool {
    text.bytes().filter(u8::is_ascii_digit).count() > 15 && is_number(text)
}

/// Whether the text would be taken for a value written as JSON.
fn is_like_json(text: &str) -> bool {
    text.starts_with(['[', '{', '"']) && read_json(text).is_ok()
}

fn cell_of(data: &Data) -> Cell {
    match data {
        Data::Null => Cell::Empty,
        Data::Truth(is) => Cell::Truth(*is, Case::Small),
        Data::Number(number) => Cell::Number(number.clone(), Look::default()),
        Data::Text(text) if !is_like_json(text) => Cell::Text(text.clone()),
        other => Cell::Text(write_json_short(other).into()),
    }
}

fn value_of(cell: &Cell, book: &Book) -> Data {
    match cell {
        Cell::Empty => Data::Null,
        Cell::Truth(is, _) => Data::Truth(*is),
        Cell::Text(text) => match Some(text).filter(|text| text.starts_with(['[', '{', '"'])).map(|text| read_json(text)) {
            Some(Ok(tree)) => tree.data,
            _ if is_long(text) && book.nested.as_ref().is_some_and(|told| told.ends_with(LONG)) => Data::Number(text.clone()),
            _ => Data::Text(text.clone()),
        },
        Cell::Moment(value, _) if book.source == Source::Counted => Data::Text(look::iso(*value).into()),
        Cell::Moment(..) => Data::text(&book.shown(cell)),
        Cell::Number(digits, look) => {
            let shown = book.plain(cell);
            // A number with a unit was written as a text, and one with zeros in front is a name.
            let is_bare = book.code(*look).chars().all(|sign| "0#,.eE+".contains(sign));
            let is_name = shown.starts_with('0') && shown.bytes().all(|sign| sign.is_ascii_digit()) && !is_number(&shown);
            if is_number(digits) && !is_name && (is_bare || book.source == Source::Counted) {
                Data::Number(digits.clone())
            } else {
                Data::text(&shown)
            }
        }
    }
}

fn is_record(data: &Data) -> bool {
    matches!(data, Data::Map(map) if !map.is_empty())
}

/// Whether the values of a map are alike, so that they are rows with a name each.
fn is_dictionary(map: &Map) -> bool {
    let mut counts: HashMap<&Rc<str>, usize> = HashMap::new();
    for (name, value) in map {
        let Data::Map(inner) = value else { return false };
        if name.is_empty()
            || inner.is_empty()
            || inner.iter().any(|(_, value)| matches!(value, Data::List(list) if list.iter().any(is_record)))
        {
            return false;
        }
        inner.iter().for_each(|(name, _)| *counts.entry(name).or_insert(0) += 1);
    }
    let shared = counts.values().filter(|&&count| count * 2 > map.len()).count();
    map.len() > 1 && shared * 2 >= counts.len()
}

type Way = Vec<Rc<str>>;

/// Finds the values that are tables, and the way of names to each.
fn find_tables<'a>(data: &'a Data, way: &mut Way, found: &mut Vec<(Way, &'a Data)>) {
    match data {
        Data::List(list) if !list.is_empty() && list.iter().all(is_record) => found.push((way.clone(), data)),
        Data::Map(map) if is_dictionary(map) => found.push((way.clone(), data)),
        Data::Map(map) => {
            for (name, value) in map {
                way.push(name.clone());
                find_tables(value, way, found);
                way.pop();
            }
        }
        _ => {}
    }
}

/// What is left of a value without the tables in it.
fn without(data: &Data, way: &mut Way, tables: &HashSet<Way>) -> Option<Data> {
    if tables.contains(way) {
        return None;
    }
    let Data::Map(map) = data else { return Some(data.clone()) };
    let mut left = Map::new();
    for (name, value) in map {
        way.push(name.clone());
        // Which names a file uses says nothing of its values.
        let is_named = name.starts_with("@xmlns") || name.starts_with("@xsi:");
        if let Some(value) = without(value, way, tables).filter(|_| !is_named) {
            left.push((name.clone(), value));
        }
        way.pop();
    }
    (!left.is_empty() || map.is_empty()).then_some(Data::Map(left))
}

/// The tables in nested values.
pub fn book_of(data: &Data, losses: Vec<String>) -> Result<Book> {
    const MOST_TABLES: usize = 30;
    let mut book = Book::new(Source::Told);
    book.losses = losses;
    let mut found = Vec::new();
    find_tables(data, &mut Way::new(), &mut found);
    if found.len() > MOST_TABLES {
        found.clear();
    }
    let ways: HashSet<Way> = found.iter().map(|(way, _)| way.clone()).collect();
    let rest = without(data, &mut Way::new(), &ways);
    let mut told = Vec::new();
    let mut missing = Missing::default();
    for (way, table) in &found {
        let mut sheet = if let Data::Map(map) = table { dictionary(map, &mut missing) } else { records(table, &mut missing) };
        sheet.name = way.last().map(ToString::to_string).unwrap_or_default();
        told.push(Data::List(way.iter().map(|name| Data::Text(name.clone())).collect()));
        book.sheets.push(sheet);
    }
    if let Some(rest) = rest {
        let mut sheet = match &rest {
            Data::Map(map) => named(map),
            Data::List(list) => lines(list),
            single => Sheet { rows: vec![vec![cell_of(single)]], ..Sheet::default() },
        };
        sheet.name = if found.is_empty() { String::new() } else { VALUE.to_owned() + "s" };
        // Neither names nor lines say that a value stood alone.
        told.push(if matches!(rest, Data::List(_) | Data::Map(_)) { Data::Null } else { Data::Truth(false) });
        book.sheets.push(sheet);
    }
    if book.sheets.iter().all(Sheet::is_empty) {
        return Err(Error::Lacks("table"));
    }
    if missing.has_missing && missing.has_null {
        book.lose(EMPTY);
    }
    book.has_names_around = found.iter().any(|(way, _)| !way.is_empty());
    let sheets = (Rc::from("sheets"), Data::List(told));
    let cells = || book.sheets.iter().flat_map(|sheet| &sheet.rows).flatten();
    let has_long = cells().any(|cell| matches!(cell, Cell::Number(digits, _) if is_long(digits)))
        && !cells().any(|cell| matches!(cell, Cell::Text(text) if is_long(text)));
    let mut note = vec![sheets, ("omit".into(), Data::Truth(missing.has_missing))];
    if has_long {
        note.push(("long".into(), Data::Truth(true)));
    }
    book.nested = Some(write_json_short(&Data::Map(note)));
    for at in 0..book.sheets.len() {
        let mut rows = std::mem::take(&mut book.sheets[at].rows);
        let names = usize::from(book.sheets[at].has_header);
        guess::days_of_texts(&mut rows[names..], &mut book);
        book.sheets[at].rows = rows;
    }
    Ok(book)
}

/// What a file without names around its tables has to say of that.
pub fn lost_names(book: &Book) -> Option<&'static str> {
    book.has_names_around.then_some(LOST_NAMES)
}

#[derive(Default)]
struct Missing {
    has_missing: bool,
    has_null: bool,
}

/// A row for each value, with the names in it above.
fn records(table: &Data, missing: &mut Missing) -> Sheet {
    let Data::List(list) = table else { return Sheet::default() };
    let values: Vec<_> = list.iter().map(|value| (None, value)).collect();
    rows_of(&values, missing)
}

fn dictionary(map: &Map, missing: &mut Missing) -> Sheet {
    let values: Vec<_> = map.iter().map(|(name, value)| (Some(name), value)).collect();
    rows_of(&values, missing)
}

fn rows_of(values: &[(Option<&Rc<str>>, &Data)], missing: &mut Missing) -> Sheet {
    const MOST_COLUMNS: usize = 1000;
    let is_named = values.iter().any(|(name, _)| name.is_some());
    let mut last = None;
    for limits in LIMITS {
        let (mut shape, mut ways) = (Shape::default(), Vec::new());
        values.iter().for_each(|(_, value)| shape.grow(value, limits, 0));
        shape.number(&mut Vec::new(), &mut ways);
        let is_enough = ways.len() <= MOST_COLUMNS;
        last = Some((limits, shape, all_written(&ways)));
        if is_enough {
            break;
        }
    }
    let Some((limits, shape, mut names)) = last else { return Sheet::default() };
    let mut rows = vec![Vec::new()];
    for (name, value) in values {
        let mut row = vec![Cell::Empty; names.len()];
        shape.fill(value, limits, 0, &mut row);
        let Data::Map(map) = value else { continue };
        missing.has_missing |= map.len() < shape.steps.len();
        missing.has_null |= map.iter().any(|(_, value)| *value == Data::Null);
        if let Some(name) = name {
            row.insert(0, Cell::Text((*name).clone()));
        }
        rows.push(row);
    }
    if is_named {
        if names.len() == 1 && names[0] == VALUE {
            names[0] = format!("[\"{VALUE}\"]");
        }
        names.insert(0, NAME.to_owned());
    } else if names.first().is_some_and(|name| name == NAME) {
        // The name alone would say that the rows are the values of a map.
        names[0] = format!("[\"{NAME}\"]");
    }
    rows[0] = names.into_iter().map(|name| Cell::Text(name.into())).collect();
    Sheet { rows, has_header: true, ..Sheet::default() }
}

/// A row for each single value, with the way to it before it.
fn named(map: &Map) -> Sheet {
    fn collect(data: &Data, way: &mut Vec<Step>, ways: &mut Vec<Vec<Step>>, cells: &mut Vec<Cell>) {
        if LIMITS[0].is_value(data, way.len()) {
            ways.push(way.clone());
            cells.push(cell_of(data));
            return;
        }
        for (step, value) in steps_of(data) {
            way.push(step);
            collect(value, way, ways, cells);
            way.pop();
        }
    }
    let (mut ways, mut cells) = (Vec::new(), Vec::new());
    for (name, value) in map {
        collect(value, &mut vec![Step::Name(name.clone())], &mut ways, &mut cells);
    }
    let names = all_written(&ways).into_iter().map(|name| Cell::Text(name.into()));
    let mut rows = vec![vec![Cell::Text(NAME.into()), Cell::Text(VALUE.into())]];
    rows.extend(names.zip(cells).map(|(name, cell)| vec![name, cell]));
    Sheet { rows, has_header: true, ..Sheet::default() }
}

fn lines(list: &[Data]) -> Sheet {
    let are_rows = list.iter().any(|value| matches!(value, Data::List(list) if !list.is_empty()));
    let row = |value: &Data| match value {
        Data::List(list) if are_rows => list.iter().map(cell_of).collect(),
        value => vec![cell_of(value)],
    };
    Sheet { rows: list.iter().map(row).collect(), ..Sheet::default() }
}

/// The values of a book under their names.
pub fn data_of(book: &Book) -> Data {
    let nested = book.nested.as_ref().and_then(|told| read_json(told).ok()).map(|tree| tree.data);
    let told = |wanted: &str| match &nested {
        Some(Data::Map(map)) => map.iter().find(|(name, _)| **name == *wanted).map(|(_, value)| value),
        _ => None,
    };
    let is_missing_left_out = told("omit") == Some(&Data::Truth(true));
    let sheets: Vec<_> = book.sheets.iter().filter(|sheet| !sheet.is_empty()).collect();
    let mut values = sheets.iter().map(|sheet| value_of_sheet(book, sheet, is_missing_left_out));
    if let Some(Data::List(ways)) = told("sheets")
        && ways.len() == sheets.len()
    {
        let mut root = Data::Null;
        for (way, value) in ways.iter().zip(values) {
            let Data::List(way) = way else {
                let single = |value| match value {
                    Data::List(list) => list.into_iter().next().unwrap_or(Data::Null),
                    value => value,
                };
                root = joined(root, if *way == Data::Null { value } else { single(value) });
                continue;
            };
            let names = way.iter().rev().filter_map(|name| if let Data::Text(name) = name { Some(name.clone()) } else { None });
            root = joined(root, names.fold(value, |value, name| Data::Map(vec![(name, value)])));
        }
        return root;
    }
    if sheets.len() == 1 {
        return values.next().unwrap_or(Data::Null);
    }
    let mut taken = Vec::new();
    let names = sheets.iter().map(|sheet| unique(&sheet.name, &mut taken));
    Data::Map(names.zip(values).collect())
}

/// Two parts of one value.
fn joined(one: Data, other: Data) -> Data {
    match (one, other) {
        (Data::Map(mut one), Data::Map(other)) => {
            for (name, value) in other {
                match one.iter_mut().find(|(known, _)| *known == name) {
                    Some((_, place)) => *place = joined(std::mem::replace(place, Data::Null), value),
                    None => one.push((name, value)),
                }
            }
            Data::Map(one)
        }
        (Data::Null, other) => other,
        (one, _) => one,
    }
}

/// A name that none of the others has.
fn unique(name: &str, taken: &mut Vec<Rc<str>>) -> Rc<str> {
    let name = if name.trim().is_empty() { format!("column {}", taken.len() + 1) } else { name.to_owned() };
    let mut names = std::iter::once(name.clone()).chain((2..).map(|number| format!("{name} ({number})")));
    let free: Rc<str> = names.find(|name| taken.iter().all(|other| **other != **name)).unwrap_or(name.clone()).into();
    taken.push(free.clone());
    free
}

fn value_of_sheet(book: &Book, sheet: &Sheet, is_missing_left_out: bool) -> Data {
    let width = sheet.width();
    let value = |cells: &[Cell], at: usize| cells.get(at).map_or(Data::Null, |cell| value_of(cell, book));
    if !sheet.has_header {
        let row = |cells: &Vec<Cell>| match width {
            0 | 1 => value(cells, 0),
            _ => Data::List(cells.iter().map(|cell| value_of(cell, book)).collect()),
        };
        return Data::List(sheet.rows.iter().map(row).collect());
    }
    let mut taken = Vec::new();
    let names: Vec<_> = (0..width)
        .map(|at| unique(&sheet.rows[0].get(at).map(|cell| book.shown(cell)).unwrap_or_default(), &mut taken))
        .collect();
    let rows: Vec<_> = sheet.rows[1..].iter().filter(|row| !row.iter().all(Cell::is_empty)).collect();
    let mut seen = HashSet::new();
    let mut first = rows.iter().map(|row| book.shown(row.first().unwrap_or(&Cell::Empty)));
    let is_named = width > 1 && *names[0] == *NAME && first.all(|name| !name.is_empty() && seen.insert(name));
    if is_named && width == 2 && *names[1] == *VALUE {
        let names: Vec<Rc<str>> = rows.iter().map(|row| book.shown(&row[0]).into()).collect();
        return Shape::of_rows(&names, 1, &|_, at| value(rows[at], 1)).record(&|at| value(rows[at], 1), false);
    }
    let first = usize::from(is_named);
    let shape = Shape::of_rows(&names[first..], rows.len(), &|row, at| value(rows[row], at + first));
    if is_named {
        let record = |row: &&Vec<Cell>| (book.shown(&row[0]).into(), shape.record(&|at| value(row, at + 1), is_missing_left_out));
        return Data::Map(rows.iter().map(record).collect());
    }
    Data::List(rows.iter().map(|row| shape.record(&|at| value(row, at), is_missing_left_out)).collect())
}

/// Reads a file with nested values as tables.
pub fn read_book(bytes: &[u8], kind: crate::kind::Kind) -> Result<Book> {
    let tree = data::read(bytes, kind)?;
    book_of(&tree.data, tree.losses)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> (Book, Vec<Vec<String>>) {
        let book = book_of(&read_json(text).unwrap().data, Vec::new()).unwrap();
        let rows = book.sheets[0].rows.iter().map(|row| row.iter().map(|cell| book.plain(cell).into_owned()).collect()).collect();
        (book, rows)
    }

    #[test]
    fn ways_are_written_and_read() {
        let name = |name: &str| Step::Name(name.into());
        for (steps, text) in [
            (vec![name("a")], "a"),
            (vec![name("a"), name("b"), Step::At(2), name("c")], "a.b[2].c"),
            (vec![name("a.b")], "[\"a.b\"]"),
            (vec![name("a"), name("2019")], "a[\"2019\"]"),
            (vec![name("First name"), name("x y")], "First name[\"x y\"]"),
            (vec![name("ağaç"), name("çınar")], "ağaç.çınar"),
        ] {
            assert_eq!(written(&steps), text);
            assert_eq!(read(text), Some(steps));
        }
        for other in ["Rev 1.0", "Mr. Smith", "Nr.", ".a", "a[", "a[x]", "a]b[1", "", "a[99999999]", "a..b"] {
            assert_eq!(read(other).filter(|steps| steps.len() > 1), None, "{other}");
        }
    }

    #[test]
    fn nested_values_get_columns_side_by_side() {
        let (_, rows) =
            table(r#"[{"id":1,"a":{"x":"ş"},"t":["p"]},{"id":2,"a":{"x":"y","z":true},"t":["q","r"],"e":[]},{"id":3,"n":null}]"#);
        assert_eq!(
            rows,
            [
                ["id", "a.x", "a.z", "t[0]", "t[1]", "e", "n"],
                ["1", "ş", "", "p", "", "", ""],
                ["2", "y", "true", "q", "r", "[]", ""],
                ["3", "", "", "", "", "", ""],
            ]
        );
    }

    #[test]
    fn values_come_back_from_tables() {
        for text in [
            r#"[{"id":1,"a":{"x":"ş","y":[1,2]}},{"id":2,"a":{"x":"5","y":[]}}]"#,
            r#"{"orders":[{"id":1},{"id":2}]}"#,
            r#"{"data":{"items":[{"id":1,"tags":["a","b"]}],"count":1},"page":2}"#,
            r#"{"tr":{"hello":"merhaba","bye":"güle güle"},"en":{"hello":"hello","bye":"bye"}}"#,
            r#"{"name":"x","address":{"city":"İzmir","zip":"00420"},"a.b":1,"list":[1,2],"none":null}"#,
            r#"[1,2.50,"x",null,"5"]"#,
            r#"[[1,"a"],[2,"b"]]"#,
            r#"[{"key":"a","value":1},{"key":"b","value":2}]"#,
            r#"[{"t":"[1]"},{"t":"\"q\""},{"t":[1,2,3,4,5,6,7,8,9,10,11,12]}]"#,
            r#"[{"a":{"b":1}},{"a":{"b":2}}]"#,
            r#"[{"a":1},{"a":{"b":2}},{"a":[3,{"c":4}]}]"#,
            r#"[{"when":"2024-03-05"},{"when":"2024-03-06"}]"#,
            r#"[{"a":1},{"b":2}]"#,
            r#"{"a":"x","":"","b":[1],"c":{"":2}}"#,
            r#"[{"":1,"a":2},{"":3,"a":4}]"#,
            r#"{"":{"a":1},"b":{"a":2}}"#,
            "5",
        ] {
            let (book, rows) = table(text);
            assert_eq!(write_json_short(&data_of(&book)), text, "{rows:?}");
        }
    }

    #[test]
    fn no_column_takes_the_place_of_another() {
        let deep = format!("a{}", "[0]".repeat(100_000));
        let deep_json = format!(r#"[{{"id":"0","{deep}":"1","z":"2"}}]"#);
        for (names, json) in [
            (["customer", "customer.id", "sum"], r#"[{"customer":"0","customer.id":"1","sum":"2"}]"#),
            (["x.a", "x[\"a\"]", "y"], r#"[{"x":{"a":"0"},"x[\"a\"]":"1","y":"2"}]"#),
            (["id", "value[10000]", "t[1]"], r#"[{"id":"0","value[10000]":"1","t[1]":"2"}]"#),
            (["t[1]", "t[0]", "o[0].n"], r#"[{"t":["1","0"],"o":[{"n":"2"}]}]"#),
            (["id", deep.as_str(), "z"], deep_json.as_str()),
        ] {
            let mut book = Book::new(Source::Written);
            let row = |texts: [&str; 3]| texts.map(|text| Cell::Text(text.into())).to_vec();
            book.sheets.push(Sheet { rows: vec![row(names), row(["0", "1", "2"])], has_header: true, ..Sheet::default() });
            assert_eq!(write_json_short(&data_of(&book)), json);
        }
    }

    #[test]
    fn names_of_other_files_are_no_ways() {
        let mut book = Book::new(Source::Written);
        let text = |text: &str| Cell::Text(text.into());
        let rows = vec![
            vec![text("Tel.No"), text("a.b"), text("a.c"), text(""), text("x"), text("x")],
            (0..6).map(|at| text(&at.to_string())).collect(),
        ];
        book.sheets.push(Sheet { rows, has_header: true, ..Sheet::default() });
        assert_eq!(
            write_json_short(&data_of(&book)),
            r#"[{"Tel.No":"0","a":{"b":"1","c":"2"},"column 4":"3","x":"4","x (2)":"5"}]"#
        );
    }
}
