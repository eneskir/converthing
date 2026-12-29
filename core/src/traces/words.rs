//! Texts that programs which make pictures from words leave in them: what was asked for, and how the picture was made.

use serde_json::{Map, Value};

use super::{Fate, Sweep, Trace};

/// How deep the plans of such programs are followed.
const DEEPEST: usize = 64;

/// Notes what a text under this name tells, and says what becomes of it.
pub(super) fn settle(name: &str, text: &str, sweep: &mut Sweep) -> Fate {
    let name = name.to_lowercase();
    if let Ok(mut plan) = serde_json::from_str::<Value>(text.trim_matches(char::from(0)).trim())
        && (plan.is_object() || plan.is_array())
        && is_of_a_generator(&name, text)
    {
        return planned(&mut plan, sweep);
    }
    if let Some((asked, settings)) = parameters(text) {
        return halves(asked, settings, sweep);
    }
    let trace = match name.as_str() {
        // Midjourney writes the number of its job behind what was asked for.
        _ if text.contains("Job ID: ") || text.contains("\nNegative prompt: ") => Trace::Prompt,
        _ if text.starts_with("Signature: ") => Trace::AiLabel,
        "aigc" => Trace::AiLabel,
        "prompt" | "negative_prompt" | "negative prompt" | "dream" | "parameters" => Trace::Prompt,
        "workflow" | "generation_data" | "sd-metadata" | "invokeai_metadata" | "invokeai_graph" => Trace::Generation,
        "software" | "source" | "creator tool" => Trace::Program,
        "author" | "artist" => Trace::Author,
        "copyright" | "disclaimer" => Trace::Copyright,
        "title" => Trace::Title,
        "creation time" | "date:create" | "date:modify" | "date:timestamp" | "create-date" | "modify-date" => Trace::Date,
        "" | "description" | "comment" | "warning" | "subject" => Trace::Caption,
        "keywords" => Trace::Keywords,
        _ => {
            return if sweep.meets(Trace::Other, &name) { Fate::Goes } else { Fate::Stays };
        }
    };
    if sweep.meets(trace, text) { Fate::Goes } else { Fate::Stays }
}

fn is_of_a_generator(name: &str, text: &str) -> bool {
    const NAMES: [&str; 8] =
        ["prompt", "workflow", "parameters", "generation_data", "sd-metadata", "invokeai_metadata", "invokeai_graph", "aigc"];
    const SIGNS: [&str; 5] = ["\"sampler\"", "\"class_type\"", "\"steps\"", "\"seed\"", "\"prompt\""];
    NAMES.contains(&name) || SIGNS.iter().any(|sign| text.contains(sign))
}

/// What was asked for, and the line of settings behind it.
fn parameters(text: &str) -> Option<(&str, &str)> {
    let from = if text.starts_with("Steps: ") { 0 } else { text.rfind("\nSteps: ")? + 1 };
    text[from..].contains(':').then(|| (text[..from].trim_end(), &text[from..]))
}

fn halves(asked: &str, settings: &str, sweep: &mut Sweep) -> Fate {
    let asked_goes = !asked.is_empty() && sweep.meets(Trace::Prompt, asked);
    let settings_go = sweep.meets(Trace::Generation, settings);
    match (asked_goes, settings_go) {
        (false, false) => Fate::Stays,
        (true, false) => Fate::Becomes(settings.to_owned()),
        (false, true) if !asked.is_empty() => Fate::Becomes(asked.to_owned()),
        _ => Fate::Goes,
    }
}

/// A plan holds what was asked for in the middle of everything else.
fn planned(plan: &mut Value, sweep: &mut Sweep) -> Fate {
    let mut asked = Vec::new();
    find(plan, Part::Else, 0, &mut |text| asked.push(text.clone()));
    let asked_goes = !asked.is_empty() && sweep.meets(Trace::Prompt, &asked.join("; "));
    let seed = value_of(plan, "steps", 0).map(|steps| format!("Steps: {steps}")).unwrap_or_default();
    let is_only_asked = plan.as_object().is_some_and(|map| map.len() == 1 && map.get("prompt").is_some_and(Value::is_array));
    let settings_go = !is_only_asked && sweep.meets(Trace::Generation, &seed);
    match (asked_goes, settings_go) {
        (false, false) => Fate::Stays,
        (true, false) => {
            find(plan, Part::Else, 0, &mut String::clear);
            Fate::Becomes(plan.to_string())
        }
        (false, true) if !asked.is_empty() => {
            Fate::Becomes(Value::Object(Map::from_iter([("prompt".into(), asked.into())])).to_string())
        }
        _ => Fate::Goes,
    }
}

/// What a part of a plan is for.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Asked,
    /// It hands over what somebody wrote, among numbers and links to other parts.
    Writer,
    Else,
}

/// Every text in the plan that somebody wrote for the picture.
fn find(value: &mut Value, part: Part, depth: usize, visit: &mut impl FnMut(&mut String)) {
    const WRITTEN: [&str; 8] = ["text", "text_g", "text_l", "clip_l", "t5xxl", "value", "string", "widgets_values"];
    if depth > DEEPEST {
        return;
    }
    match value {
        Value::String(text) if part == Part::Asked && !text.trim().is_empty() => visit(text),
        // A link names a part and one of its ends.
        Value::Array(list) if matches!(list[..], [Value::String(_), Value::Number(_)]) => {}
        Value::Array(list) => list.iter_mut().for_each(|value| find(value, part, depth + 1, visit)),
        Value::Object(map) => {
            let is_writer = ["class_type", "type"].iter().any(|name| {
                let kind = map.get(*name).and_then(Value::as_str).unwrap_or_default().to_lowercase();
                ["textencode", "prompt", "string"].iter().any(|word| kind.contains(word))
            });
            let is_writer = is_writer || part == Part::Writer;
            for (name, value) in map.iter_mut() {
                let name = name.to_lowercase();
                let is_asked = name.contains("prompt") || ["uc", "base_caption", "char_caption"].contains(&name.as_str());
                let part = if is_asked && !value.is_object() || is_writer && WRITTEN.contains(&name.as_str()) {
                    Part::Asked
                } else if is_writer && name == "inputs" {
                    Part::Writer
                } else {
                    Part::Else
                };
                find(value, part, depth + 1, visit);
            }
        }
        _ => {}
    }
}

fn value_of(value: &Value, wanted: &str, depth: usize) -> Option<Value> {
    if depth > DEEPEST {
        return None;
    }
    match value {
        Value::Object(map) => map
            .get(wanted)
            .filter(|value| value.is_number())
            .cloned()
            .or_else(|| map.values().find_map(|value| value_of(value, wanted, depth + 1))),
        Value::Array(list) => list.iter().find_map(|value| value_of(value, wanted, depth + 1)),
        _ => None,
    }
}
