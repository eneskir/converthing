//! PDF functions: the curves behind spot colours and gradients.

use crate::error::{Result, damaged};
use crate::pdf::file::File;
use crate::pdf::object::{Object, Parser, Token};

const MAX_DEPTH: usize = 16;
/// Functions in functions, each as often as it is used.
const MOST_FUNCTIONS: usize = 10_000;
/// Values a calculator may hold, as in PostScript.
const MAX_STACK: usize = 100;

#[derive(Debug)]
pub struct Function {
    domain: Vec<f64>,
    range: Vec<f64>,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Sampled(Samples),
    /// From the first values to the second, along a power.
    Power {
        from: Vec<f64>,
        to: Vec<f64>,
        exponent: f64,
    },
    /// Functions one after another along one input.
    Joined {
        parts: Vec<Function>,
        bounds: Vec<f64>,
        encode: Vec<f64>,
    },
    Calculator(Vec<Step>),
    /// One function for each output.
    Side(Vec<Function>),
}

#[derive(Debug)]
struct Samples {
    size: Vec<usize>,
    encode: Vec<f64>,
    decode: Vec<f64>,
    /// 0 to 1, all outputs of a sample together; the first input runs fastest.
    values: Vec<f32>,
}

#[derive(Debug)]
enum Step {
    Push(f64),
    Do(String),
    /// What to do when the value on top is true, and when it is not.
    If(Vec<Step>, Vec<Step>),
}

fn pair(values: &[f64], index: usize, default: (f64, f64)) -> (f64, f64) {
    match values.get(index * 2..index * 2 + 2) {
        Some(pair) => (pair[0], pair[1]),
        None => default,
    }
}

fn limit(value: f64, (low, high): (f64, f64)) -> f64 {
    value.max(low).min(high)
}

fn between(value: f64, (from, to): (f64, f64), (low, high): (f64, f64)) -> f64 {
    if to == from { low } else { low + (value - from) * (high - low) / (to - from) }
}

impl Function {
    pub fn read(file: &File, object: &Object) -> Result<Self> {
        let mut left = MOST_FUNCTIONS;
        Self::read_part(file, object, 0, &mut left)
    }

    fn read_part(file: &File, object: &Object, depth: usize, left: &mut usize) -> Result<Self> {
        if depth > MAX_DEPTH || *left == 0 {
            return damaged("functions nested too deeply");
        }
        *left -= 1;
        let object = file.resolve(object);
        if let Some(parts) = object.array() {
            let parts = parts.iter().map(|part| Self::read_part(file, part, depth + 1, left)).collect::<Result<_>>()?;
            return Ok(Self { domain: Vec::new(), range: Vec::new(), kind: Kind::Side(parts) });
        }
        let Some(dict) = object.dict() else { return damaged("a function is missing") };
        let numbers = |key: &str| dict.get(key).map(|value| file.numbers(value)).unwrap_or_default();
        let (domain, range) = (numbers("Domain"), numbers("Range"));
        let or = |values: Vec<f64>, default: &[f64]| if values.is_empty() { default.to_vec() } else { values };
        let kind = match (file.entry(dict, "FunctionType").number().map(|kind| kind as i32), &object) {
            (Some(0), Object::Stream(stream)) => {
                let bits = file.entry(dict, "BitsPerSample").number().unwrap_or(8.0) as usize;
                let bytes = file.unpack_stream(stream)?;
                Kind::Sampled(Samples::read(numbers("Size"), bits, numbers("Encode"), numbers("Decode"), &range, &bytes)?)
            }
            (Some(2), _) => Kind::Power {
                from: or(numbers("C0"), &[0.0]),
                to: or(numbers("C1"), &[1.0]),
                exponent: file.entry(dict, "N").number().unwrap_or(1.0),
            },
            (Some(3), _) => {
                let parts = file.entry(dict, "Functions");
                let parts: Vec<_> = parts.array().unwrap_or_default().to_vec();
                let parts = parts.iter().map(|part| Self::read_part(file, part, depth + 1, left)).collect::<Result<Vec<_>>>()?;
                let bounds = numbers("Bounds");
                if parts.is_empty() || bounds.len() + 1 != parts.len() {
                    return damaged("a joined function has a wrong number of bounds");
                }
                Kind::Joined { parts, bounds, encode: numbers("Encode") }
            }
            (Some(4), Object::Stream(stream)) => {
                let bytes = file.unpack_stream(stream)?;
                Kind::Calculator(steps(&bytes)?)
            }
            _ => return damaged("a function of an unknown kind"),
        };
        Ok(Self { domain, range, kind })
    }

    pub fn at(&self, inputs: &[f64]) -> Vec<f64> {
        const ANY: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);
        let inputs: Vec<_> = inputs.iter().enumerate().map(|(i, value)| limit(*value, pair(&self.domain, i, ANY))).collect();
        let first = inputs.first().copied().unwrap_or(0.0);
        let out = match &self.kind {
            Kind::Sampled(samples) => samples.at(&inputs, &self.domain, &self.range),
            Kind::Power { from, to, exponent } => {
                let part = if *exponent == 1.0 { first } else { first.powf(*exponent) };
                from.iter().zip(to).map(|(from, to)| from + part * (to - from)).collect()
            }
            Kind::Joined { parts, bounds, encode } => {
                let index = bounds.iter().take_while(|bound| first >= **bound).count();
                let whole = pair(&self.domain, 0, (0.0, 1.0));
                let low = if index == 0 { whole.0 } else { bounds[index - 1] };
                let high = bounds.get(index).copied().unwrap_or(whole.1);
                parts[index].at(&[between(first, (low, high), pair(encode, index, (0.0, 1.0)))])
            }
            Kind::Calculator(steps) => {
                let mut stack = inputs;
                run(steps, &mut stack);
                let count = self.range.len() / 2;
                stack.split_off(stack.len().saturating_sub(count))
            }
            Kind::Side(parts) => parts.iter().flat_map(|part| part.at(&inputs).into_iter().take(1)).collect(),
        };
        out.into_iter().enumerate().map(|(i, value)| limit(value, pair(&self.range, i, ANY))).collect()
    }

    /// Where a function of one input bends: enough to rebuild a gradient from stops.
    pub fn bends(&self) -> Vec<f64> {
        const STEPS: usize = 16;
        let whole = pair(&self.domain, 0, (0.0, 1.0));
        const MOST_SAMPLES: usize = 4096;
        let evenly = |count: usize| (0..=count).map(|i| between(i as f64, (0.0, count as f64), whole)).collect();
        match &self.kind {
            Kind::Power { exponent, .. } if *exponent == 1.0 => vec![whole.0, whole.1],
            Kind::Joined { parts, bounds, encode } => {
                let edges: Vec<_> = [whole.0].into_iter().chain(bounds.iter().copied()).chain([whole.1]).collect();
                let inside = parts.iter().enumerate().flat_map(|(i, part)| {
                    let encoded = pair(encode, i, (0.0, 1.0));
                    let place = (edges[i], edges[i + 1]);
                    part.bends().into_iter().map(move |bend| between(bend, encoded, place))
                });
                inside.collect()
            }
            Kind::Side(parts) => parts.iter().flat_map(Self::bends).collect(),
            Kind::Sampled(Samples { size, encode, .. }) if size.len() == 1 && size[0] > 1 && size[0] <= MOST_SAMPLES => {
                let last = (size[0] - 1) as f64;
                let encoded = pair(encode, 0, (0.0, last));
                (0..size[0]).map(|sample| between(sample as f64, encoded, whole)).collect()
            }
            _ => evenly(STEPS),
        }
    }
}

impl Samples {
    fn read(size: Vec<f64>, bits: usize, encode: Vec<f64>, decode: Vec<f64>, range: &[f64], bytes: &[u8]) -> Result<Self> {
        const MOST_INPUTS: usize = 8;
        let size: Vec<_> = size.into_iter().map(|size| (size as usize).max(1)).collect();
        let outputs = range.len() / 2;
        let count = size.iter().try_fold(outputs, |count, size| count.checked_mul(*size));
        let needed = count.and_then(|count| count.checked_mul(bits));
        let fits = needed.is_some_and(|needed| needed > 0 && needed.div_ceil(8) <= bytes.len());
        if !matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) || !fits || size.len() > MOST_INPUTS {
            return damaged("a sampled function does not fit its data");
        }
        let highest = ((1_u64 << bits) - 1) as f64;
        let bit = |at: usize| u64::from(bytes[at / 8] >> (7 - at % 8) & 1);
        let sample = |index: usize| (index * bits..(index + 1) * bits).fold(0, |value, at| value << 1 | bit(at));
        let values = (0..count.unwrap_or(0)).map(|index| (sample(index) as f64 / highest) as f32).collect();
        Ok(Self { size, encode, decode, values })
    }

    /// Blends the samples around the input.
    fn at(&self, inputs: &[f64], domain: &[f64], range: &[f64]) -> Vec<f64> {
        let outputs = range.len() / 2;
        let mut corners = vec![(0_usize, 1.0_f64)];
        let mut stride = 1;
        for (i, size) in self.size.iter().enumerate() {
            let last = (size - 1) as f64;
            let place =
                between(inputs.get(i).copied().unwrap_or(0.0), pair(domain, i, (0.0, 1.0)), pair(&self.encode, i, (0.0, last)));
            let place = limit(place, (0.0, last));
            let (low, part) = (place.floor() as usize, place.fract());
            corners = corners
                .into_iter()
                .flat_map(|(at, weight)| [(at + low * stride, weight * (1.0 - part)), (at + (low + 1) * stride, weight * part)])
                .filter(|(_, weight)| *weight > 0.0)
                .collect();
            stride *= size;
        }
        let blend = |output: usize| {
            let value = corners.iter().map(|(at, weight)| f64::from(self.values[at * outputs + output]) * weight).sum();
            between(value, (0.0, 1.0), pair(&self.decode, output, pair(range, output, (0.0, 1.0))))
        };
        (0..outputs).map(blend).collect()
    }
}

/// Braces are not PDF objects, so the text is cut at them first.
fn steps(bytes: &[u8]) -> Result<Vec<Step>> {
    let start = bytes.iter().position(|byte| *byte == b'{').map_or(0, |at| at + 1);
    let mut at = start;
    Ok(block(bytes, &mut at, 0).unwrap_or_default())
}

fn block(bytes: &[u8], at: &mut usize, depth: usize) -> Option<Vec<Step>> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut steps = Vec::new();
    let mut blocks: Vec<Vec<Step>> = Vec::new();
    loop {
        let length = bytes[*at..].iter().position(|byte| matches!(byte, b'{' | b'}')).unwrap_or(bytes.len() - *at);
        let mut parser = Parser::content(&bytes[*at..*at + length]);
        while let Some(token) = parser.next_token() {
            match token {
                Token::Object(Object::Number(value)) => steps.push(Step::Push(value)),
                Token::Object(Object::Bool(value)) => steps.push(Step::Push(f64::from(u8::from(value)))),
                Token::Object(_) => return None,
                Token::Keyword(word) if word == b"if" => steps.push(Step::If(blocks.pop()?, Vec::new())),
                Token::Keyword(word) if word == b"ifelse" => {
                    let otherwise = blocks.pop()?;
                    steps.push(Step::If(blocks.pop()?, otherwise));
                }
                Token::Keyword(word) => steps.push(Step::Do(String::from_utf8(word).ok()?)),
            }
        }
        *at += length;
        let bracket = bytes.get(*at).copied();
        *at += 1;
        match bracket {
            Some(b'{') => blocks.push(block(bytes, at, depth + 1)?),
            _ => {
                *at = (*at).min(bytes.len());
                return Some(steps);
            }
        }
    }
}

fn run(steps: &[Step], stack: &mut Vec<f64>) {
    for step in steps {
        match step {
            Step::Push(value) => stack.push(*value),
            Step::If(then, otherwise) => {
                let chosen = if stack.pop().unwrap_or(0.0) != 0.0 { then } else { otherwise };
                run(chosen, stack);
            }
            Step::Do(word) => calculate(word, stack),
        }
        stack.truncate(MAX_STACK);
    }
}

/// Truth is 1 and 0 here. A missing value counts as 0.
fn calculate(word: &str, stack: &mut Vec<f64>) {
    let mut pop = || stack.pop().unwrap_or(0.0);
    let truth = |value: bool| f64::from(u8::from(value));
    let bits = |a: f64, b: f64, work: fn(i64, i64) -> i64| work(a as i64, b as i64) as f64;
    let result = match word {
        "abs" => pop().abs(),
        "neg" => -pop(),
        "ceiling" => pop().ceil(),
        "floor" => pop().floor(),
        "round" => (pop() + 0.5).floor(),
        "truncate" | "cvi" => pop().trunc(),
        "cvr" => return,
        "sqrt" => pop().max(0.0).sqrt(),
        "sin" => pop().to_radians().sin(),
        "cos" => pop().to_radians().cos(),
        "ln" => pop().ln(),
        "log" => pop().log10(),
        "not" => truth(pop() == 0.0),
        "pop" => {
            pop();
            return;
        }
        "dup" => {
            let top = pop();
            stack.extend([top, top]);
            return;
        }
        "copy" => {
            let count = pop() as usize;
            let from = stack.len().saturating_sub(count);
            stack.extend_from_within(from..);
            return;
        }
        "index" => {
            let depth = pop() as usize;
            stack.iter().rev().nth(depth).copied().unwrap_or(0.0)
        }
        "roll" => {
            let (by, count) = (pop() as i64, pop() as usize);
            let from = stack.len().saturating_sub(count);
            let part = &mut stack[from..];
            if !part.is_empty() {
                part.rotate_right(by.rem_euclid(part.len() as i64) as usize);
            }
            return;
        }
        _ => {
            let (b, a) = (pop(), pop());
            match word {
                "exch" => {
                    stack.extend([b, a]);
                    return;
                }
                "add" => a + b,
                "sub" => a - b,
                "mul" => a * b,
                "div" => a / b,
                "idiv" => (a / b).trunc(),
                "mod" => a % b,
                "exp" => a.powf(b),
                "atan" => a.atan2(b).to_degrees().rem_euclid(360.0),
                "eq" => truth(a == b),
                "ne" => truth(a != b),
                "gt" => truth(a > b),
                "ge" => truth(a >= b),
                "lt" => truth(a < b),
                "le" => truth(a <= b),
                "and" => bits(a, b, |a, b| a & b),
                "or" => bits(a, b, |a, b| a | b),
                "xor" => bits(a, b, |a, b| a ^ b),
                "bitshift" => a * b.exp2(),
                _ => 0.0,
            }
        }
    };
    stack.push(if result.is_finite() { result } else { 0.0 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calculator(text: &str, inputs: &[f64]) -> Vec<f64> {
        let mut stack = inputs.to_vec();
        run(&steps(text.as_bytes()).unwrap(), &mut stack);
        stack
    }

    #[test]
    fn a_spot_colour_calculator() {
        assert_eq!(calculator("{dup 0.5 mul exch 0 exch 1 mul 0}", &[1.0]), [0.5, 0.0, 1.0, 0.0]);
        assert_eq!(calculator("{0 0 0 4 3 roll}", &[7.0]), [0.0, 0.0, 0.0, 7.0]);
        assert_eq!(calculator("{dup 0.5 gt {pop 1} {pop 2 3 add} ifelse}", &[0.2]), [5.0]);
        assert_eq!(calculator("{dup 0.5 gt {pop 1} {pop 2 3 add} ifelse}", &[0.8]), [1.0]);
    }

    #[test]
    fn joined_functions_meet_at_their_bounds() {
        let part = |from: f64, to: f64| Function {
            domain: vec![0.0, 1.0],
            range: Vec::new(),
            kind: Kind::Power { from: vec![from], to: vec![to], exponent: 1.0 },
        };
        let kind =
            Kind::Joined { parts: vec![part(0.0, 1.0), part(5.0, 9.0)], bounds: vec![0.25], encode: vec![0.0, 1.0, 1.0, 0.0] };
        let joined = Function { domain: vec![0.0, 1.0], range: Vec::new(), kind };
        assert_eq!(joined.at(&[0.125]), [0.5]);
        assert_eq!(joined.at(&[0.25]), [9.0]);
        assert_eq!(joined.at(&[2.0]), [5.0]);
    }

    #[test]
    fn samples_are_blended() {
        let samples = Samples::read(vec![2.0, 2.0], 8, Vec::new(), Vec::new(), &[0.0, 1.0], &[0, 255, 0, 255]).unwrap();
        let sampled = Function { domain: vec![0.0, 1.0, 0.0, 1.0], range: vec![0.0, 1.0], kind: Kind::Sampled(samples) };
        assert_eq!(sampled.at(&[0.25, 0.7]), [0.25]);
        assert_eq!(sampled.at(&[1.0, 1.0]), [1.0]);
    }
}
