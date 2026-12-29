//! Runs a PostScript program: its stacks, its words for numbers, texts, lists and flow.

use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use super::font::Faces;
use super::page::Space;
use super::paint::{Sheet, State};
use super::value::{File, Key, List, Stream, Table, Text, Token, Value, Way, letters, look, number, set, token};
use crate::pdf::Id;
use crate::pdf::filter::Predictor;

/// Why a program does not go on.
#[derive(Debug, PartialEq)]
pub enum Halt {
    Exit,
    Stop,
    Quit,
    /// A fault that the program itself may catch.
    Fault(&'static str),
    /// It wants more than is right for a drawing.
    TooMuch,
}

pub type Done = Result<(), Halt>;
pub type Act = fn(&mut Machine) -> Done;

pub const TYPE: Halt = Halt::Fault("typecheck");
pub const RANGE: Halt = Halt::Fault("rangecheck");
pub const EMPTY: Halt = Halt::Fault("stackunderflow");

pub struct Machine {
    pub stack: Vec<Value>,
    pub dicts: Vec<Table>,
    pub words: Vec<(&'static str, Act)>,
    pub files: Vec<File>,
    pub state: State,
    /// The states below, and whether `save` put them there.
    pub states: Vec<(State, bool)>,
    pub sheet: Sheet,
    pub faces: Faces,
    /// Fonts by name.
    pub fonts: Table,
    /// What else programs keep by a name, by its kind and that name.
    pub kept: BTreeMap<(Rc<str>, Key), Value>,
    /// Colour spaces that were set before, by their last part and the words of the others.
    pub spaces: BTreeMap<(Key, String), (Value, Rc<Space>)>,
    pub space_ids: BTreeMap<String, Id>,
    /// The last fault, for those who want to know what is missing.
    pub fault: Option<String>,
    made: Vec<Weak<std::cell::RefCell<BTreeMap<Key, Value>>>>,
    depth: usize,
    steps: usize,
    room: usize,
    seed: i64,
}

impl Drop for Machine {
    /// Tables often hold themselves; without this they would stay for ever.
    fn drop(&mut self) {
        for table in self.made.drain(..).filter_map(|table| table.upgrade()) {
            table.take();
        }
    }
}

impl Machine {
    pub fn new(sheet: Sheet) -> Self {
        let mut machine = Self {
            stack: Vec::new(),
            dicts: Vec::new(),
            words: Vec::new(),
            files: Vec::new(),
            state: State::new(),
            states: Vec::new(),
            sheet,
            faces: Faces::default(),
            fonts: Table::default(),
            kept: BTreeMap::new(),
            spaces: BTreeMap::new(),
            space_ids: BTreeMap::new(),
            fault: None,
            made: Vec::new(),
            depth: 0,
            steps: 0,
            room: 0,
            seed: 1,
        };
        let system = machine.table();
        machine.dicts = vec![system.clone(), machine.table(), machine.table()];
        for words in [WORDS, super::paint::WORDS, super::page::WORDS, super::font::WORDS] {
            for (name, act) in words {
                set(&system, name, Value::Word(machine.words.len()));
                machine.words.push((name, *act));
            }
        }
        for (name, value) in [("true", Value::Flag(true)), ("false", Value::Flag(false)), ("null", Value::Null)] {
            set(&system, name, value);
        }
        for (name, value) in [("languagelevel", 3), ("revision", 1), ("serialnumber", 0)] {
            set(&system, name, Value::Int(value));
        }
        for (name, value) in [("product", "Converthing"), ("version", "3010")] {
            set(&system, name, Value::Text(Text::new(value.into())));
        }
        set(&system, "systemdict", Value::Table(system.clone()));
        set(&system, "globaldict", Value::Table(machine.dicts[1].clone()));
        set(&system, "userdict", Value::Table(machine.dicts[2].clone()));
        set(&system, "FontDirectory", Value::Table(machine.fonts.clone()));
        set(&system, "GlobalFontDirectory", Value::Table(machine.fonts.clone()));
        for name in ["statusdict", "errordict", "$error"] {
            let table = machine.table();
            set(&system, name, Value::Table(table));
        }
        let faults = look(&system, "$error").and_then(|table| table.table().cloned()).expect("it was just made");
        set(&faults, "newerror", Value::Flag(false));
        set(&faults, "errorname", Value::Null);
        machine
    }

    pub fn table(&mut self) -> Table {
        let table = Table::default();
        self.made.push(Rc::downgrade(&table));
        table
    }

    /// Counts what is asked for, so that a small program cannot fill the memory.
    pub fn need(&mut self, size: usize) -> Done {
        const MOST: usize = 1 << 29;
        self.room = self.room.saturating_add(size);
        if self.room > MOST { Err(Halt::TooMuch) } else { Ok(()) }
    }

    pub fn push(&mut self, value: Value) {
        self.stack.push(value);
    }

    pub fn pop(&mut self) -> Result<Value, Halt> {
        self.stack.pop().ok_or(EMPTY)
    }

    pub fn pop_number(&mut self) -> Result<f64, Halt> {
        self.pop()?.number().ok_or(TYPE)
    }

    pub fn pop_int(&mut self) -> Result<i64, Halt> {
        match self.pop()? {
            Value::Int(value) => Ok(value),
            Value::Real(value) if value.fract() == 0.0 => Ok(value as i64),
            _ => Err(TYPE),
        }
    }

    pub fn pop_index(&mut self) -> Result<usize, Halt> {
        usize::try_from(self.pop_int()?).map_err(|_| RANGE)
    }

    pub fn pop_flag(&mut self) -> Result<bool, Halt> {
        if let Value::Flag(value) = self.pop()? { Ok(value) } else { Err(TYPE) }
    }

    pub fn pop_name(&mut self) -> Result<Rc<str>, Halt> {
        self.pop()?.as_name().ok_or(TYPE)
    }

    pub fn pop_text(&mut self) -> Result<Text, Halt> {
        if let Value::Text(text) = self.pop()? { Ok(text) } else { Err(TYPE) }
    }

    pub fn pop_table(&mut self) -> Result<Table, Halt> {
        if let Value::Table(table) = self.pop()? { Ok(table) } else { Err(TYPE) }
    }

    pub fn pop_file(&mut self) -> Result<File, Halt> {
        if let Value::File(file, _) = self.pop()? { Ok(file) } else { Err(TYPE) }
    }

    /// The last `N` numbers, in the order they were given.
    pub fn pop_numbers<const N: usize>(&mut self) -> Result<[f64; N], Halt> {
        let mut out = [0.0; N];
        for at in (0..N).rev() {
            out[at] = self.pop_number()?;
        }
        Ok(out)
    }

    pub fn find(&self, name: &str) -> Option<Value> {
        let key = Key::Name(name.into());
        self.dicts.iter().rev().find_map(|table| table.borrow().get(&key).cloned())
    }

    /// A program within the program; what it leaves is on the stack.
    pub fn run(&mut self, value: &Value) -> Done {
        /// Every step of a deeper one stands on the computer's own stack.
        const DEEPEST: usize = 400;
        const MOST_STEPS: usize = 200_000_000;
        self.steps += 1;
        if self.steps > MOST_STEPS || self.stack.len() > 1 << 20 {
            return Err(Halt::TooMuch);
        }
        match value {
            Value::Word(word) => (self.words[*word].1)(self),
            Value::Name(name, true) => {
                let Some(found) = self.find(name) else {
                    self.fault = Some(name.to_string());
                    return Err(Halt::Fault("undefined"));
                };
                self.run(&found)
            }
            Value::List(list) if list.runs => {
                if self.depth >= DEEPEST {
                    return Err(Halt::Fault("execstackoverflow"));
                }
                self.depth += 1;
                let done = self.each(list);
                self.depth -= 1;
                done
            }
            Value::Text(text) if text.runs => self.run_file(&Stream::new(text.get())),
            Value::File(file, true) => self.run_file(&file.clone()),
            _ => {
                self.stack.push(value.clone());
                Ok(())
            }
        }
    }

    fn each(&mut self, list: &List) -> Done {
        for at in 0..list.length {
            let Some(item) = list.at(at) else { break };
            self.step(&item)?;
        }
        Ok(())
    }

    /// As a program meets it: what stands in braces is only put down.
    fn step(&mut self, item: &Value) -> Done {
        if let Value::List(_) = item {
            self.stack.push(item.clone());
            return Ok(());
        }
        self.run(item)
    }

    pub fn run_file(&mut self, file: &File) -> Done {
        const DEEPEST: usize = 60;
        if self.files.len() >= DEEPEST {
            return Err(Halt::Fault("execstackoverflow"));
        }
        self.files.push(file.clone());
        let done = self.run_words(file);
        self.files.pop();
        done
    }

    fn run_words(&mut self, file: &File) -> Done {
        while !file.borrow().is_closed {
            match self.read(file)? {
                Some(value) => self.step(&value)?,
                None => break,
            }
        }
        Ok(())
    }

    /// The next word of a file, a whole program in braces as one.
    pub fn read(&mut self, file: &File) -> Result<Option<Value>, Halt> {
        const SYNTAX: Halt = Halt::Fault("syntaxerror");
        let mut open: Vec<Vec<Value>> = Vec::new();
        let (data, mut at) = file.borrow_mut().rest();
        loop {
            let (found, end) = match token(&data, at) {
                Ok(Some(found)) => found,
                Ok(None) => {
                    file.borrow_mut().at = data.len();
                    return if open.is_empty() { Ok(None) } else { Err(SYNTAX) };
                }
                Err(end) => {
                    file.borrow_mut().at = end;
                    return Err(SYNTAX);
                }
            };
            at = end;
            let value = match found {
                Token::Open => {
                    open.push(Vec::new());
                    continue;
                }
                Token::Close => {
                    let Some(items) = open.pop() else {
                        file.borrow_mut().at = at;
                        return Err(SYNTAX);
                    };
                    Value::List(List::new(items, true))
                }
                Token::Now(name) => self.find(&name).ok_or(Halt::Fault("undefined"))?,
                Token::Value(value) => value,
            };
            if let Some(items) = open.last_mut() {
                items.push(value);
                continue;
            }
            // One white sign belongs to the word: what is read next begins behind it.
            let is_word = matches!(value, Value::Name(_, true) | Value::Int(_) | Value::Real(_));
            file.borrow_mut().at = match data.get(at) {
                Some(b'\r') if is_word && data.get(at + 1) == Some(&b'\n') => at + 2,
                Some(b' ' | b'\n' | b'\r' | b'\t') if is_word => at + 1,
                _ => at,
            };
            return Ok(Some(value));
        }
    }

    fn mark(&self) -> Result<usize, Halt> {
        self.stack.iter().rposition(|value| matches!(value, Value::Mark)).ok_or(Halt::Fault("unmatchedmark"))
    }

    pub fn take_to_mark(&mut self) -> Result<Vec<Value>, Halt> {
        let at = self.mark()?;
        let items = self.stack.split_off(at + 1);
        self.stack.pop();
        Ok(items)
    }

    fn two(&mut self, whole: fn(i64, i64) -> Option<i64>, parts: fn(f64, f64) -> f64) -> Done {
        let (b, a) = (self.pop()?, self.pop()?);
        let value = match (&a, &b) {
            (Value::Int(a), Value::Int(b)) => whole(*a, *b).filter(|value| i32::try_from(*value).is_ok()).map(Value::Int),
            _ => None,
        };
        let value = match value {
            Some(value) => value,
            None => Value::Real(parts(a.number().ok_or(TYPE)?, b.number().ok_or(TYPE)?)),
        };
        self.put_real(value)
    }

    fn put_real(&mut self, value: Value) -> Done {
        if value.number().is_some_and(f64::is_finite) {
            self.push(value);
            Ok(())
        } else {
            Err(Halt::Fault("undefinedresult"))
        }
    }

    /// A number that stays whole if it was.
    fn one(&mut self, act: fn(f64) -> f64) -> Done {
        let value = self.pop()?;
        let result = act(value.number().ok_or(TYPE)?);
        let is_whole = matches!(value, Value::Int(_)) && result.fract() == 0.0;
        self.put_real(if is_whole { Value::Int(result as i64) } else { Value::Real(result) })
    }

    fn real(&mut self, act: fn(f64) -> f64) -> Done {
        let value = act(self.pop_number()?);
        self.put_real(Value::Real(value))
    }

    fn compare(&mut self, act: fn(std::cmp::Ordering) -> bool) -> Done {
        let (b, a) = (self.pop()?, self.pop()?);
        let order = match (&a, &b) {
            (Value::Text(a), Value::Text(b)) => a.get().cmp(&b.get()),
            _ => a.number().ok_or(TYPE)?.partial_cmp(&b.number().ok_or(TYPE)?).ok_or(TYPE)?,
        };
        self.push(Value::Flag(act(order)));
        Ok(())
    }

    fn logic(&mut self, flags: fn(bool, bool) -> bool, bits: fn(i64, i64) -> i64) -> Done {
        let value = match (self.pop()?, self.pop()?) {
            (Value::Flag(b), Value::Flag(a)) => Value::Flag(flags(a, b)),
            (Value::Int(b), Value::Int(a)) => Value::Int(bits(a, b)),
            _ => return Err(TYPE),
        };
        self.push(value);
        Ok(())
    }

    /// Runs a part again and again until it says enough.
    fn again(&mut self, mut before: impl FnMut(&mut Self) -> Result<bool, Halt>, what: &Value) -> Done {
        while before(self)? {
            match self.run(what) {
                Ok(()) => {}
                Err(Halt::Exit) => break,
                Err(halt) => return Err(halt),
            }
        }
        Ok(())
    }

    fn get(&mut self) -> Done {
        let (key, from) = (self.pop()?, self.pop()?);
        let value = match &from {
            Value::Table(table) => match table.borrow().get(&key.key()) {
                Some(value) => value.clone(),
                None => {
                    self.fault = key.as_name().map(|name| name.to_string());
                    return Err(Halt::Fault("undefined"));
                }
            },
            Value::List(list) => list.at(key.index().ok_or(RANGE)?).ok_or(RANGE)?,
            Value::Text(text) => {
                let at = key.index().filter(|at| *at < text.length).ok_or(RANGE)?;
                Value::Int(i64::from(text.bytes.borrow()[text.from + at]))
            }
            _ => return Err(TYPE),
        };
        self.push(value);
        Ok(())
    }

    fn put(&mut self) -> Done {
        let (value, key, to) = (self.pop()?, self.pop()?, self.pop()?);
        match &to {
            Value::Table(table) => {
                self.need(64)?;
                table.borrow_mut().insert(key.key(), value);
                Ok(())
            }
            Value::List(list) => list.put(key.index().ok_or(RANGE)?, &[value]).ok_or(RANGE),
            Value::Text(text) => {
                let byte = value.number().ok_or(TYPE)? as i64 as u8;
                text.put(key.index().ok_or(RANGE)?, &[byte]).ok_or(RANGE)
            }
            _ => Err(TYPE),
        }
    }

    fn part(&mut self) -> Done {
        let (length, at, from) = (self.pop_index()?, self.pop_index()?, self.pop()?);
        let part = match &from {
            Value::List(list) => list.part(at, length).map(Value::List),
            Value::Text(text) => text.part(at, length).map(Value::Text),
            _ => return Err(TYPE),
        };
        self.push(part.ok_or(RANGE)?);
        Ok(())
    }

    fn put_part(&mut self) -> Done {
        let (what, at, to) = (self.pop()?, self.pop_index()?, self.pop()?);
        match (&to, &what) {
            (Value::List(to), Value::List(what)) => to.put(at, &what.get()).ok_or(RANGE),
            (Value::Text(to), Value::Text(what)) => to.put(at, &what.get()).ok_or(RANGE),
            _ => Err(TYPE),
        }
    }

    fn length(&mut self) -> Done {
        let length = match self.pop()? {
            Value::List(list) => list.length,
            Value::Text(text) => text.length,
            Value::Table(table) => table.borrow().len(),
            Value::Name(name, _) => name.chars().count(),
            _ => return Err(TYPE),
        };
        self.push(Value::Int(length as i64));
        Ok(())
    }

    fn copy(&mut self) -> Done {
        match self.pop()? {
            Value::Int(count) => {
                let from = usize::try_from(count).ok().and_then(|count| self.stack.len().checked_sub(count)).ok_or(EMPTY)?;
                self.need(count as usize)?;
                self.stack.extend_from_within(from..);
            }
            Value::Table(to) => {
                let from = self.pop_table()?;
                let items = from.borrow().clone();
                self.need(items.len() * 64)?;
                to.borrow_mut().extend(items);
                self.push(Value::Table(to));
            }
            Value::List(to) => {
                let items = self.pop()?.list().ok_or(TYPE)?.get();
                to.put(0, &items).ok_or(RANGE)?;
                self.push(Value::List(to.part(0, items.len()).ok_or(RANGE)?));
            }
            Value::Text(to) => {
                let bytes = self.pop_text()?.get();
                to.put(0, &bytes).ok_or(RANGE)?;
                self.push(Value::Text(to.part(0, bytes.len()).ok_or(RANGE)?));
            }
            _ => return Err(TYPE),
        }
        Ok(())
    }

    fn roll(&mut self) -> Done {
        let (by, count) = (self.pop_int()?, self.pop_index()?);
        let from = self.stack.len().checked_sub(count).ok_or(EMPTY)?;
        if count > 0 {
            self.stack[from..].rotate_right(by.rem_euclid(count as i64) as usize);
        }
        Ok(())
    }

    fn for_all(&mut self) -> Done {
        let (what, over) = (self.pop()?, self.pop()?);
        let items: Vec<Vec<Value>> = match &over {
            Value::List(list) => list.get().into_iter().map(|item| vec![item]).collect(),
            Value::Text(text) => text.get().into_iter().map(|byte| vec![Value::Int(i64::from(byte))]).collect(),
            Value::Table(table) => {
                let as_value = |key: &Key| match key {
                    Key::Name(name) => Value::Name(name.clone(), false),
                    Key::Number(number) => Value::Int(*number),
                    Key::Flag(flag) => Value::Flag(*flag),
                    Key::Place(_) => Value::Null,
                };
                table.borrow().iter().map(|(key, value)| vec![as_value(key), value.clone()]).collect()
            }
            _ => return Err(TYPE),
        };
        let mut items = items.into_iter();
        self.again(
            |machine| {
                let Some(item) = items.next() else { return Ok(false) };
                machine.stack.extend(item);
                Ok(true)
            },
            &what,
        )
    }

    fn count_up(&mut self) -> Done {
        let (what, last, step, first) = (self.pop()?, self.pop_number()?, self.pop()?, self.pop()?);
        let by = step.number().ok_or(TYPE)?;
        let is_whole = matches!((&first, &step), (Value::Int(_), Value::Int(_)));
        let first = first.number().ok_or(TYPE)?;
        let mut turn = 0.0;
        self.again(
            |machine| {
                let at = first + by * turn;
                turn += 1.0;
                // Sums of parts may miss the last one by a hair.
                let hair = if is_whole { 0.0 } else { by.abs() * 1e-6 };
                if if by >= 0.0 { at > last + hair } else { at < last - hair } {
                    return Ok(false);
                }
                machine.push(if is_whole { Value::Int(at as i64) } else { Value::Real(at) });
                Ok(true)
            },
            &what,
        )
    }

    fn stopped(&mut self) -> Done {
        let what = self.pop()?;
        let (files, depth, dicts) = (self.files.len(), self.depth, self.dicts.len());
        let is_stopped = match self.run(&what) {
            Ok(()) => false,
            Err(halt @ (Halt::Stop | Halt::Fault(_))) => {
                if let (Halt::Fault(name), Some(Value::Table(table))) = (&halt, self.find("$error")) {
                    set(&table, "newerror", Value::Flag(true));
                    set(&table, "errorname", Value::name(name));
                    self.push(Value::Null);
                }
                true
            }
            Err(halt) => return Err(halt),
        };
        self.files.truncate(files);
        self.depth = depth;
        self.dicts.truncate(dicts.max(self.dicts.len()));
        self.push(Value::Flag(is_stopped));
        Ok(())
    }

    /// Whether a name says a word of the language itself, so that a program can hold the word and not only its name.
    fn bound(&mut self, list: &List, depth: usize) {
        const DEEPEST: usize = 50;
        for at in 0..list.length {
            match list.at(at) {
                Some(Value::Name(name, true)) => {
                    if let Some(word @ Value::Word(_)) = self.find(&name) {
                        list.put(at, &[word]);
                    }
                }
                Some(Value::List(inner)) if inner.runs && depth < DEEPEST => self.bound(&inner, depth + 1),
                _ => {}
            }
        }
    }

    fn told(&self, value: &Value) -> Vec<u8> {
        match value {
            Value::Int(value) => value.to_string().into_bytes(),
            Value::Real(value) if value.fract() == 0.0 && value.abs() < 1e15 => format!("{value:.1}").into_bytes(),
            Value::Real(value) => {
                let text = format!("{value:.6}");
                text.trim_end_matches('0').to_owned().into_bytes()
            }
            Value::Flag(value) => value.to_string().into_bytes(),
            Value::Text(text) => text.get(),
            Value::Name(name, _) => name.chars().map(|letter| letter as u32 as u8).collect(),
            Value::Word(word) => self.words[*word].0.as_bytes().to_vec(),
            _ => b"--nostringval--".to_vec(),
        }
    }

    fn write_down(&mut self, bytes: &[u8]) -> Done {
        let text = self.pop_text()?;
        text.put(0, bytes).ok_or(RANGE)?;
        self.push(Value::Text(text.part(0, bytes.len()).ok_or(RANGE)?));
        Ok(())
    }

    fn turned(&mut self, runs: bool) -> Done {
        let value = match self.pop()? {
            Value::Name(name, _) => Value::Name(name, runs),
            Value::Text(text) => Value::Text(Text { runs, ..text }),
            Value::List(list) => Value::List(List { runs, ..list }),
            Value::File(file, _) => Value::File(file, runs),
            other => other,
        };
        self.push(value);
        Ok(())
    }

    fn as_number(&mut self) -> Result<Value, Halt> {
        match self.pop()? {
            Value::Text(text) => number(text.get().trim_ascii()).ok_or(TYPE),
            value if value.number().is_some() => Ok(value),
            _ => Err(TYPE),
        }
    }

    fn search(&mut self, at: fn(&[u8], &[u8]) -> Option<usize>) -> Result<Option<(Text, usize, usize)>, Halt> {
        let (word, text) = (self.pop_text()?, self.pop_text()?);
        match at(&text.get(), &word.get()) {
            Some(at) => Ok(Some((text, at, word.length))),
            None => {
                self.push(Value::Text(text));
                self.push(Value::Flag(false));
                Ok(None)
            }
        }
    }

    fn filter(&mut self) -> Done {
        let name = self.pop_name()?;
        let mut more = None;
        if matches!(self.stack.last(), Some(Value::Table(_))) {
            more = Some(self.pop_table()?);
        }
        let own = |name: &str| more.as_ref().and_then(|table| look(table, name));
        let count = |name: &str, usual: i64| own(name).and_then(|value| value.number()).unwrap_or(usual as f64) as i64;
        let of_rows = || Predictor {
            kind: count("Predictor", 1).max(0) as usize,
            colors: count("Colors", 1).max(1) as usize,
            bits: count("BitsPerComponent", 8).max(1) as usize,
            columns: count("Columns", 1).max(1) as usize,
        };
        let way = match &*name {
            "ASCIIHexDecode" => Way::Hex,
            "ASCII85Decode" => Way::Letters85,
            "FlateDecode" => Way::Flate(of_rows()),
            "LZWDecode" => Way::Lzw(count("EarlyChange", 1) != 0, of_rows()),
            "RunLengthDecode" => Way::Run,
            "DCTDecode" => {
                let more = own("ColorTransform").and_then(|value| value.index()).map(|value| format!("/ColorTransform {value}"));
                Way::Kept("DCTDecode", more.unwrap_or_default())
            }
            "CCITTFaxDecode" => {
                let mut words = String::new();
                for (key, usual) in [("K", 0), ("Columns", 1728), ("Rows", 0)] {
                    words += &format!("/{key} {}", count(key, usual));
                }
                for key in ["BlackIs1", "EncodedByteAlign", "EndOfLine", "EndOfBlock"] {
                    if let Some(Value::Flag(flag)) = own(key) {
                        words += &format!("/{key} {flag}");
                    }
                }
                Way::Kept("CCITTFaxDecode", words)
            }
            "ReusableStreamDecode" => Way::Length(usize::MAX),
            "SubFileDecode" => {
                let (word, count) = match &more {
                    Some(_) => (own("EODString").unwrap_or(Value::Text(Text::new(Vec::new()))), count("EODCount", 0)),
                    None => (self.pop()?, self.pop_int()?),
                };
                let word = if let Value::Text(word) = word { word.get() } else { return Err(TYPE) };
                match usize::try_from(count).map_err(|_| RANGE)? {
                    count if word.is_empty() => Way::Length(if count == 0 { usize::MAX } else { count }),
                    count => Way::Until(word, count),
                }
            }
            _ => return Err(Halt::Fault("undefinedfilename")),
        };
        // Its table stands before the parameters of the older form.
        if more.is_none() && matches!(self.stack.last(), Some(Value::Table(_))) {
            self.pop()?;
        }
        let from = self.source()?;
        let file = Stream::unpacking(from, way);
        if &*name == "ReusableStreamDecode" {
            file.borrow_mut().rest();
        }
        self.push(Value::File(file, false));
        Ok(())
    }

    /// What data comes from: a file, a text, or a part of the program that gives a piece at a time.
    pub fn source(&mut self) -> Result<File, Halt> {
        match self.pop()? {
            Value::File(file, _) => Ok(file),
            Value::Text(text) => Ok(Stream::new(text.get())),
            what @ Value::List(_) => {
                let mut data = Vec::new();
                loop {
                    self.run(&what)?;
                    let piece = self.pop_text()?.get();
                    if piece.is_empty() {
                        return Ok(Stream::new(data));
                    }
                    self.need(piece.len())?;
                    data.extend(piece);
                }
            }
            _ => Err(TYPE),
        }
    }

    fn read_hex(&mut self) -> Done {
        let (text, file) = (self.pop_text()?, self.pop_file()?);
        let (mut out, mut half) = (Vec::with_capacity(text.length), None);
        {
            let mut file = file.borrow_mut();
            let (data, mut at) = file.rest();
            while out.len() < text.length {
                let Some(byte) = data.get(at) else { break };
                at += 1;
                let Some(digit) = char::from(*byte).to_digit(16) else { continue };
                match half.take() {
                    Some(high) => out.push((high << 4 | digit) as u8),
                    None => half = Some(digit),
                }
            }
            file.at = at;
        }
        self.gave(&text, &out)
    }

    fn gave(&mut self, text: &Text, bytes: &[u8]) -> Done {
        text.put(0, bytes).ok_or(RANGE)?;
        self.push(Value::Text(text.part(0, bytes.len()).ok_or(RANGE)?));
        self.push(Value::Flag(bytes.len() == text.length));
        Ok(())
    }

    fn read_line(&mut self) -> Done {
        let (text, file) = (self.pop_text()?, self.pop_file()?);
        let (mut out, mut is_ended) = (Vec::new(), false);
        while let Some(byte) = file.borrow_mut().next() {
            if matches!(byte, b'\n' | b'\r') {
                let mut file = file.borrow_mut();
                let (data, at) = file.rest();
                file.at += usize::from(byte == b'\r' && data.get(at) == Some(&b'\n'));
                is_ended = true;
                break;
            }
            out.push(byte);
        }
        text.put(0, &out).ok_or(RANGE)?;
        self.push(Value::Text(text.part(0, out.len()).ok_or(RANGE)?));
        self.push(Value::Flag(is_ended));
        Ok(())
    }

    fn read_token(&mut self) -> Done {
        match self.pop()? {
            Value::File(file, _) => {
                let value = self.read(&file)?;
                let is_there = value.is_some();
                self.stack.extend(value);
                self.push(Value::Flag(is_there));
            }
            Value::Text(text) => {
                let file = Stream::new(text.get());
                let value = self.read(&file)?;
                let is_there = value.is_some();
                if let Some(value) = value {
                    let at = file.borrow().at;
                    self.push(Value::Text(text.part(at, text.length - at).ok_or(RANGE)?));
                    self.push(value);
                }
                self.push(Value::Flag(is_there));
            }
            _ => return Err(TYPE),
        }
        Ok(())
    }

    /// Runs the locked part of a font, which stands behind the word.
    fn unlocked(&mut self) -> Done {
        const KEY: u16 = 55665;
        const SPARE: usize = 4;
        let file = self.pop_file()?;
        let (data, start) = file.borrow_mut().rest();
        let rest = &data[start..];
        let skip = rest.iter().take_while(|byte| byte.is_ascii_whitespace()).count();
        let end = crate::pdf::file::find(&rest[skip..], b"cleartomark").map_or(rest.len(), |end| skip + end);
        let locked = &rest[skip..end];
        let is_hex = locked.iter().take(4).all(u8::is_ascii_hexdigit);
        let bytes: Vec<u8> = if is_hex { crate::pdf::filter::ascii_hex(locked) } else { locked.to_vec() };
        self.need(bytes.len())?;
        let open = super::font::unlock(&bytes, KEY, SPARE);
        let inner = Stream::new(open);
        let system = self.dicts[0].clone();
        self.dicts.push(system);
        let depth = self.dicts.len();
        let done = self.run_file(&inner);
        if self.dicts.len() >= depth {
            self.dicts.remove(depth - 1);
        }
        let used = inner.borrow().at + SPARE;
        let used = if is_hex {
            let mut left = used * 2;
            let read = locked.iter().position(|byte| {
                left -= usize::from(byte.is_ascii_hexdigit());
                left == 0
            });
            read.map_or(locked.len(), |at| at + 1)
        } else {
            used.min(locked.len())
        };
        file.borrow_mut().at = start + skip + used;
        done
    }

    fn resource(&mut self) -> Result<Option<Value>, Halt> {
        let (kind, key) = (self.pop_name()?, self.pop()?);
        if &*kind == "Font" {
            return self.font_of(&key).map(Some);
        }
        if let Some(value) = self.kept.get(&(kind.clone(), key.key())) {
            return Ok(Some(value.clone()));
        }
        let name = key.as_name().unwrap_or_default();
        self.fault = Some(name.to_string());
        Ok(match (&*kind, &*name) {
            ("Encoding", "StandardEncoding" | "ISOLatin1Encoding") => self.find(&name),
            ("ColorSpaceFamily" | "Filter" | "FontType" | "PatternType" | "ImageType" | "ShadingType", _) => Some(key),
            _ => None,
        })
    }
}

fn starts(text: &[u8], word: &[u8]) -> Option<usize> {
    text.starts_with(word).then_some(0)
}

fn within(text: &[u8], word: &[u8]) -> Option<usize> {
    if word.is_empty() { Some(0) } else { crate::pdf::file::find(text, word) }
}

fn atan(high: f64, across: f64) -> f64 {
    let angle = high.atan2(across).to_degrees();
    if angle < 0.0 { angle + 360.0 } else { angle }
}

/// Angles like 90 have to give whole numbers.
pub fn turned(angle: f64, act: fn(f64) -> f64) -> f64 {
    let value = act((angle % 360.0).to_radians());
    if (value - value.round()).abs() < 1e-14 { value.round() } else { value }
}

/// Takes so many things away and does nothing with them.
pub fn drop_some(machine: &mut Machine, count: usize) -> Done {
    let rest = machine.stack.len().checked_sub(count).ok_or(EMPTY)?;
    machine.stack.truncate(rest);
    Ok(())
}

pub const WORDS: &[(&str, Act)] = &[
    ("add", |m| m.two(i64::checked_add, |a, b| a + b)),
    ("sub", |m| m.two(i64::checked_sub, |a, b| a - b)),
    ("mul", |m| m.two(i64::checked_mul, |a, b| a * b)),
    ("div", |m| m.two(|_, _| None, |a, b| a / b)),
    ("idiv", |m| {
        let (b, a) = (m.pop_int()?, m.pop_int()?);
        m.push(Value::Int(a.checked_div(b).ok_or(Halt::Fault("undefinedresult"))?));
        Ok(())
    }),
    ("mod", |m| {
        let (b, a) = (m.pop_int()?, m.pop_int()?);
        m.push(Value::Int(a.checked_rem(b).ok_or(Halt::Fault("undefinedresult"))?));
        Ok(())
    }),
    ("neg", |m| m.one(|a| -a)),
    ("abs", |m| m.one(f64::abs)),
    ("ceiling", |m| m.one(f64::ceil)),
    ("floor", |m| m.one(f64::floor)),
    ("round", |m| m.one(|a| (a + 0.5).floor())),
    ("truncate", |m| m.one(f64::trunc)),
    ("sqrt", |m| m.real(f64::sqrt)),
    ("sin", |m| m.real(|a| turned(a, f64::sin))),
    ("cos", |m| m.real(|a| turned(a, f64::cos))),
    ("ln", |m| m.real(f64::ln)),
    ("log", |m| m.real(f64::log10)),
    ("atan", |m| m.two(|_, _| None, atan)),
    ("exp", |m| m.two(|_, _| None, f64::powf)),
    ("rand", |m| {
        m.seed = m.seed * 16807 % 2_147_483_647;
        m.push(Value::Int(m.seed));
        Ok(())
    }),
    ("srand", |m| {
        m.seed = m.pop_int()?.rem_euclid(2_147_483_646) + 1;
        Ok(())
    }),
    ("rrand", |m| {
        m.push(Value::Int(m.seed));
        Ok(())
    }),
    ("pop", |m| m.pop().map(|_| ())),
    ("exch", |m| {
        let count = m.stack.len();
        if count < 2 {
            return Err(EMPTY);
        }
        m.stack.swap(count - 1, count - 2);
        Ok(())
    }),
    ("dup", |m| {
        let value = m.stack.last().cloned().ok_or(EMPTY)?;
        m.push(value);
        Ok(())
    }),
    ("copy", Machine::copy),
    ("index", |m| {
        let at = m.pop_index()?;
        let value = m.stack.len().checked_sub(at + 1).map(|at| m.stack[at].clone()).ok_or(EMPTY)?;
        m.push(value);
        Ok(())
    }),
    ("roll", Machine::roll),
    ("clear", |m| {
        m.stack.clear();
        Ok(())
    }),
    ("count", |m| {
        m.push(Value::Int(m.stack.len() as i64));
        Ok(())
    }),
    ("mark", |m| {
        m.push(Value::Mark);
        Ok(())
    }),
    ("[", |m| {
        m.push(Value::Mark);
        Ok(())
    }),
    ("<<", |m| {
        m.push(Value::Mark);
        Ok(())
    }),
    ("cleartomark", |m| m.take_to_mark().map(|_| ())),
    ("counttomark", |m| {
        let count = m.stack.len() - m.mark()? - 1;
        m.push(Value::Int(count as i64));
        Ok(())
    }),
    ("]", |m| {
        let items = m.take_to_mark()?;
        m.push(Value::List(List::new(items, false)));
        Ok(())
    }),
    (">>", |m| {
        let items = m.take_to_mark()?;
        if items.len() % 2 != 0 {
            return Err(RANGE);
        }
        let table = m.table();
        for pair in items.chunks(2) {
            table.borrow_mut().insert(pair[0].key(), pair[1].clone());
        }
        m.push(Value::Table(table));
        Ok(())
    }),
    ("array", |m| {
        let count = m.pop_index()?;
        m.need(count.saturating_mul(32))?;
        m.push(Value::List(List::new(vec![Value::Null; count], false)));
        Ok(())
    }),
    ("packedarray", |m| {
        let count = m.pop_index()?;
        let from = m.stack.len().checked_sub(count).ok_or(EMPTY)?;
        let items = m.stack.split_off(from);
        m.push(Value::List(List::new(items, false)));
        Ok(())
    }),
    ("string", |m| {
        let count = m.pop_index()?;
        m.need(count)?;
        m.push(Value::Text(Text::new(vec![0; count])));
        Ok(())
    }),
    ("length", Machine::length),
    ("get", Machine::get),
    ("put", Machine::put),
    ("getinterval", Machine::part),
    ("putinterval", Machine::put_part),
    ("aload", |m| {
        let list = m.pop()?;
        m.stack.extend(list.list().ok_or(TYPE)?.get());
        m.push(list);
        Ok(())
    }),
    ("astore", |m| {
        let list = m.pop()?;
        let to = list.list().ok_or(TYPE)?;
        let from = m.stack.len().checked_sub(to.length).ok_or(EMPTY)?;
        to.put(0, &m.stack.split_off(from));
        m.push(list);
        Ok(())
    }),
    ("forall", Machine::for_all),
    ("dict", |m| {
        m.pop_index()?;
        m.need(64)?;
        let table = m.table();
        m.push(Value::Table(table));
        Ok(())
    }),
    ("maxlength", |m| {
        m.length()?;
        let count = m.pop_int()?;
        m.push(Value::Int(count + 100));
        Ok(())
    }),
    ("begin", |m| {
        const DEEPEST: usize = 500;
        let table = m.pop_table()?;
        if m.dicts.len() > DEEPEST {
            return Err(Halt::Fault("dictstackoverflow"));
        }
        m.dicts.push(table);
        Ok(())
    }),
    ("end", |m| {
        if m.dicts.len() <= 3 {
            return Err(Halt::Fault("dictstackunderflow"));
        }
        m.dicts.pop();
        Ok(())
    }),
    ("def", |m| {
        let (value, key) = (m.pop()?, m.pop()?);
        m.need(64)?;
        m.dicts.last().expect("three always stay").borrow_mut().insert(key.key(), value);
        Ok(())
    }),
    ("load", |m| {
        let name = m.pop_name()?;
        let found = m.find(&name);
        m.fault = Some(name.to_string());
        m.push(found.ok_or(Halt::Fault("undefined"))?);
        Ok(())
    }),
    ("store", |m| {
        let (value, key) = (m.pop()?, m.pop()?.key());
        let table = m.dicts.iter().rev().find(|table| table.borrow().contains_key(&key)).or(m.dicts.last()).cloned();
        table.expect("three always stay").borrow_mut().insert(key, value);
        Ok(())
    }),
    ("known", |m| {
        let (key, table) = (m.pop()?, m.pop_table()?);
        let is_known = table.borrow().contains_key(&key.key());
        m.push(Value::Flag(is_known));
        Ok(())
    }),
    ("where", |m| {
        let key = m.pop()?.key();
        let table = m.dicts.iter().rev().find(|table| table.borrow().contains_key(&key)).cloned();
        let is_found = table.is_some();
        m.stack.extend(table.map(Value::Table));
        m.push(Value::Flag(is_found));
        Ok(())
    }),
    ("undef", |m| {
        let (key, table) = (m.pop()?, m.pop_table()?);
        table.borrow_mut().remove(&key.key());
        Ok(())
    }),
    ("currentdict", |m| {
        let table = m.dicts.last().expect("three always stay").clone();
        m.push(Value::Table(table));
        Ok(())
    }),
    ("countdictstack", |m| {
        m.push(Value::Int(m.dicts.len() as i64));
        Ok(())
    }),
    ("dictstack", |m| {
        let list = m.pop()?;
        let tables: Vec<_> = m.dicts.iter().cloned().map(Value::Table).collect();
        let list = list.list().ok_or(TYPE)?;
        list.put(0, &tables).ok_or(RANGE)?;
        m.push(Value::List(list.part(0, tables.len()).ok_or(RANGE)?));
        Ok(())
    }),
    ("cleardictstack", |m| {
        m.dicts.truncate(3);
        Ok(())
    }),
    ("eq", |m| {
        let (b, a) = (m.pop()?, m.pop()?);
        m.push(Value::Flag(a.is_same(&b)));
        Ok(())
    }),
    ("ne", |m| {
        let (b, a) = (m.pop()?, m.pop()?);
        m.push(Value::Flag(!a.is_same(&b)));
        Ok(())
    }),
    ("gt", |m| m.compare(std::cmp::Ordering::is_gt)),
    ("ge", |m| m.compare(std::cmp::Ordering::is_ge)),
    ("lt", |m| m.compare(std::cmp::Ordering::is_lt)),
    ("le", |m| m.compare(std::cmp::Ordering::is_le)),
    ("and", |m| m.logic(|a, b| a && b, |a, b| a & b)),
    ("or", |m| m.logic(|a, b| a || b, |a, b| a | b)),
    ("xor", |m| m.logic(|a, b| a != b, |a, b| a ^ b)),
    ("not", |m| {
        let value = match m.pop()? {
            Value::Flag(value) => Value::Flag(!value),
            Value::Int(value) => Value::Int(!value),
            _ => return Err(TYPE),
        };
        m.push(value);
        Ok(())
    }),
    ("bitshift", |m| {
        let (by, value) = (m.pop_int()?, m.pop_int()? as i32 as u32);
        let count = u32::try_from(by.unsigned_abs()).unwrap_or(u32::MAX);
        let value = if by >= 0 { value.checked_shl(count) } else { value.checked_shr(count) };
        m.push(Value::Int(i64::from(value.unwrap_or(0) as i32)));
        Ok(())
    }),
    ("exec", |m| {
        let what = m.pop()?;
        m.run(&what)
    }),
    ("if", |m| {
        let (what, is_so) = (m.pop()?, m.pop_flag()?);
        if is_so { m.run(&what) } else { Ok(()) }
    }),
    ("ifelse", |m| {
        let (other, what, is_so) = (m.pop()?, m.pop()?, m.pop_flag()?);
        m.run(if is_so { &what } else { &other })
    }),
    ("for", Machine::count_up),
    ("repeat", |m| {
        let (what, mut count) = (m.pop()?, m.pop_index()?);
        m.again(
            |_| {
                count = count.wrapping_sub(1);
                Ok(count != usize::MAX)
            },
            &what,
        )
    }),
    ("loop", |m| {
        let what = m.pop()?;
        m.again(
            |machine| {
                machine.steps += 1;
                Ok(true)
            },
            &what,
        )
    }),
    ("exit", |_| Err(Halt::Exit)),
    ("stop", |_| Err(Halt::Stop)),
    ("quit", |_| Err(Halt::Quit)),
    ("stopped", Machine::stopped),
    ("handleerror", |_| Ok(())),
    ("countexecstack", |m| {
        m.push(Value::Int(m.depth as i64));
        Ok(())
    }),
    ("execstack", |m| {
        let list = m.pop()?;
        m.push(Value::List(list.list().and_then(|list| list.part(0, 0)).ok_or(TYPE)?));
        Ok(())
    }),
    ("bind", |m| {
        if let Some(Value::List(list)) = m.stack.last().cloned() {
            m.bound(&list, 0);
        }
        Ok(())
    }),
    ("type", |m| {
        let name = match m.pop()? {
            Value::Null => "nulltype",
            Value::Mark => "marktype",
            Value::Flag(_) => "booleantype",
            Value::Int(_) => "integertype",
            Value::Real(_) => "realtype",
            Value::Name(..) => "nametype",
            Value::Text(_) => "stringtype",
            Value::List(_) => "arraytype",
            Value::Table(_) => "dicttype",
            Value::Word(_) => "operatortype",
            Value::File(..) => "filetype",
            Value::Save(_) => "savetype",
        };
        m.push(Value::Name(name.into(), true));
        Ok(())
    }),
    ("cvlit", |m| m.turned(false)),
    ("cvx", |m| m.turned(true)),
    ("xcheck", |m| {
        let runs = match m.pop()? {
            Value::Name(_, runs) | Value::File(_, runs) => runs,
            Value::Text(text) => text.runs,
            Value::List(list) => list.runs,
            Value::Word(_) => true,
            _ => false,
        };
        m.push(Value::Flag(runs));
        Ok(())
    }),
    ("executeonly", |_| Ok(())),
    ("noaccess", |_| Ok(())),
    ("readonly", |_| Ok(())),
    ("rcheck", |m| {
        m.pop()?;
        m.push(Value::Flag(true));
        Ok(())
    }),
    ("wcheck", |m| {
        m.pop()?;
        m.push(Value::Flag(true));
        Ok(())
    }),
    ("cvi", |m| {
        let value = m.as_number()?.number().ok_or(TYPE)?.trunc();
        if value.abs() > f64::from(i32::MAX) {
            return Err(RANGE);
        }
        m.push(Value::Int(value as i64));
        Ok(())
    }),
    ("cvr", |m| {
        let value = m.as_number()?.number().ok_or(TYPE)?;
        m.push(Value::Real(value));
        Ok(())
    }),
    ("cvn", |m| {
        let text = m.pop_text()?;
        m.push(Value::Name(letters(&text.get()), text.runs));
        Ok(())
    }),
    ("cvs", |m| {
        let to = m.pop()?;
        let value = m.pop()?;
        let bytes = m.told(&value);
        m.push(to);
        m.write_down(&bytes)
    }),
    ("cvrs", |m| {
        let (to, base) = (m.pop()?, m.pop_int()?);
        let value = m.pop()?;
        let bytes = if base == 10 {
            m.told(&value)
        } else {
            let base = u32::try_from(base).ok().filter(|base| (2..=36).contains(base)).ok_or(RANGE)?;
            let (mut left, mut out) = (value.number().ok_or(TYPE)? as i64 as u32, Vec::new());
            loop {
                out.push(char::from_digit(left % base, base).expect("it is below the base").to_ascii_uppercase() as u8);
                left /= base;
                if left == 0 {
                    break;
                }
            }
            out.reverse();
            out
        };
        m.push(to);
        m.write_down(&bytes)
    }),
    ("search", |m| {
        if let Some((text, at, length)) = m.search(within)? {
            let parts = [(at + length, text.length - at - length), (at, length), (0, at)];
            for (from, length) in parts {
                m.push(Value::Text(text.part(from, length).ok_or(RANGE)?));
            }
            m.push(Value::Flag(true));
        }
        Ok(())
    }),
    ("anchorsearch", |m| {
        if let Some((text, _, length)) = m.search(starts)? {
            for (from, length) in [(length, text.length - length), (0, length)] {
                m.push(Value::Text(text.part(from, length).ok_or(RANGE)?));
            }
            m.push(Value::Flag(true));
        }
        Ok(())
    }),
    ("token", Machine::read_token),
    ("filter", Machine::filter),
    ("currentfile", |m| {
        let file = m.files.last().cloned().unwrap_or_else(|| Stream::new(Vec::new()));
        m.push(Value::File(file, false));
        Ok(())
    }),
    ("closefile", |m| {
        m.pop_file()?.borrow_mut().is_closed = true;
        Ok(())
    }),
    ("flushfile", |m| {
        let file = m.pop_file()?;
        let mut file = file.borrow_mut();
        file.at = file.rest().0.len();
        Ok(())
    }),
    ("resetfile", |m| drop_some(m, 1)),
    ("status", |m| {
        m.pop()?;
        m.push(Value::Flag(false));
        Ok(())
    }),
    ("bytesavailable", |m| {
        m.pop()?;
        m.push(Value::Int(-1));
        Ok(())
    }),
    ("read", |m| {
        let byte = m.pop_file()?.borrow_mut().next();
        m.stack.extend(byte.map(|byte| Value::Int(i64::from(byte))));
        m.push(Value::Flag(byte.is_some()));
        Ok(())
    }),
    ("readstring", |m| {
        let (text, file) = (m.pop_text()?, m.pop_file()?);
        let bytes = file.borrow_mut().take(text.length);
        m.gave(&text, &bytes)
    }),
    ("readhexstring", Machine::read_hex),
    ("readline", Machine::read_line),
    ("setfileposition", |m| {
        let (at, file) = (m.pop_index()?, m.pop_file()?);
        let mut file = file.borrow_mut();
        file.at = at.min(file.rest().0.len());
        Ok(())
    }),
    ("fileposition", |m| {
        let at = m.pop_file()?.borrow_mut().rest().1;
        m.push(Value::Int(at as i64));
        Ok(())
    }),
    // A drawing has nothing to do with other files.
    ("file", |_| Err(Halt::Fault("invalidfileaccess"))),
    ("run", |_| Err(Halt::Fault("invalidfileaccess"))),
    ("deletefile", |_| Err(Halt::Fault("invalidfileaccess"))),
    ("renamefile", |_| Err(Halt::Fault("invalidfileaccess"))),
    ("eexec", Machine::unlocked),
    ("print", |m| drop_some(m, 1)),
    ("=", |m| drop_some(m, 1)),
    ("==", |m| drop_some(m, 1)),
    ("stack", |_| Ok(())),
    ("pstack", |_| Ok(())),
    ("flush", |_| Ok(())),
    ("prompt", |_| Ok(())),
    ("echo", |m| drop_some(m, 1)),
    ("setpacking", |m| drop_some(m, 1)),
    ("setglobal", |m| drop_some(m, 1)),
    ("setvmthreshold", |m| drop_some(m, 1)),
    ("vmreclaim", |m| drop_some(m, 1)),
    ("setobjectformat", |m| drop_some(m, 1)),
    ("setsystemparams", |m| drop_some(m, 1)),
    ("setuserparams", |m| drop_some(m, 1)),
    ("gcheck", |m| {
        m.pop()?;
        m.push(Value::Flag(true));
        Ok(())
    }),
    ("currentpacking", |m| {
        m.push(Value::Flag(false));
        Ok(())
    }),
    ("currentglobal", |m| {
        m.push(Value::Flag(false));
        Ok(())
    }),
    ("currentsystemparams", |m| {
        let table = m.table();
        m.push(Value::Table(table));
        Ok(())
    }),
    ("currentuserparams", |m| {
        let table = m.table();
        m.push(Value::Table(table));
        Ok(())
    }),
    ("vmstatus", |m| {
        m.stack.extend([Value::Int(1), Value::Int(1_000_000), Value::Int(500_000_000)]);
        Ok(())
    }),
    ("realtime", |m| {
        m.push(Value::Int(0));
        Ok(())
    }),
    ("usertime", |m| {
        m.push(Value::Int(0));
        Ok(())
    }),
    ("findresource", |m| match m.resource()? {
        Some(value) => {
            m.push(value);
            Ok(())
        }
        None => Err(Halt::Fault("undefinedresource")),
    }),
    ("resourcestatus", |m| {
        let kind = m.stack.last().and_then(Value::as_name);
        let is_known = if kind.as_deref() == Some("Font") {
            m.pop()?;
            let name = m.pop()?;
            m.fonts.borrow().contains_key(&name.key())
        } else {
            m.resource()?.is_some()
        };
        if is_known {
            m.stack.extend([Value::Int(1), Value::Int(-1)]);
        }
        m.push(Value::Flag(is_known));
        Ok(())
    }),
    ("defineresource", |m| {
        let (kind, value, key) = (m.pop_name()?, m.pop()?, m.pop()?);
        if &*kind == "Font" {
            m.stack.extend([key, value]);
            return m.define_font();
        }
        m.kept.insert((kind, key.key()), value.clone());
        m.push(value);
        Ok(())
    }),
    ("undefineresource", |m| {
        let (kind, key) = (m.pop_name()?, m.pop()?);
        m.kept.remove(&(kind, key.key()));
        Ok(())
    }),
    ("resourceforall", |m| drop_some(m, 4)),
];
