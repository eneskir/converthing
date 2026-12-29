//! GeoJSON: maps of web pages and of programs for maps.

use serde_json::{Map as Object, Value, json};

use super::{LOOKS, Map, PLANNED, Place, Point, Shape};
use crate::error::{Error, Result};

/// Where other programs put the times of a way.
const TIMES: &str = "coordTimes";

pub fn read(text: &str) -> Result<Map> {
    let whole: Value =
        serde_json::from_str(text.trim_start_matches('\u{FEFF}')).map_err(|error| Error::Damaged(error.to_string()))?;
    let mut map = Map::default();
    let text = |name: &str| whole.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    (map.name, map.words) = (text("name"), text("description"));
    match whole.get("type").and_then(Value::as_str) {
        Some("FeatureCollection") => {
            for one in whole.get("features").and_then(Value::as_array).into_iter().flatten() {
                feature(one, &mut map);
            }
        }
        Some("Feature") => feature(&whole, &mut map),
        _ => {
            let mut place = Place::default();
            shapes(&whole, &mut place.shapes);
            map.places.push(place);
        }
    }
    Ok(map)
}

fn feature(one: &Value, map: &mut Map) {
    let mut place = Place::default();
    if let Some(form) = one.get("geometry") {
        shapes(form, &mut place.shapes);
    }
    let none = Object::new();
    let mut times = None;
    for (name, value) in one.get("properties").and_then(Value::as_object).unwrap_or(&none) {
        let text = match value {
            Value::Null => continue,
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        match &name.to_lowercase()[..] {
            "name" | "title" if place.name.is_empty() => place.name = text,
            "description" | "desc" if place.words.is_empty() => place.words = text,
            "coordtimes" => times = Some(value),
            "coordinateproperties" => times = value.get("times"),
            PLANNED if value == &Value::Bool(true) => place.is_planned = true,
            "stroke" | "stroke-width" | "stroke-opacity" | "fill" | "fill-opacity" | "marker-color" | "marker-size"
            | "marker-symbol" => {
                map.lose(LOOKS);
            }
            "time" if matches!(place.shapes[..], [Shape::Dot(_)]) => {
                if let [Shape::Dot(point)] = &mut place.shapes[..] {
                    point.time = Some(text);
                }
            }
            _ => place.more.push((name.clone(), text)),
        }
    }
    if let Some(times) = times {
        set_times(times, &mut place.shapes);
    }
    map.places.push(place);
}

/// One list for a way of one part, else one for each of them.
fn set_times(times: &Value, shapes: &mut [Shape]) {
    let lines = shapes.iter_mut().filter_map(|shape| if let Shape::Line(line) = shape { Some(line) } else { None });
    let lines: Vec<_> = lines.collect();
    let Some(times) = times.as_array() else { return };
    let is_one = times.iter().all(Value::is_string);
    for (at, line) in lines.into_iter().enumerate() {
        let own = if is_one && at == 0 { Some(times) } else { times.get(at).and_then(Value::as_array) };
        for (point, time) in line.iter_mut().zip(own.into_iter().flatten()) {
            point.time = time.as_str().map(str::to_owned);
        }
    }
}

fn point(value: &Value) -> Option<Point> {
    let part = |at: usize| value.get(at).and_then(Value::as_f64);
    Some(Point { height: part(2), ..Point::of(part(0)?, part(1)?)? })
}

fn line(value: &Value) -> Vec<Point> {
    value.as_array().into_iter().flatten().map(|one| point(one).unwrap_or(Point::LOST)).collect()
}

fn shapes(form: &Value, out: &mut Vec<Shape>) {
    let places = form.get("coordinates").unwrap_or(&Value::Null);
    let each = || places.as_array().into_iter().flatten();
    let area = |edges: &Value| -> Option<Shape> {
        let edges: Vec<_> = edges.as_array()?.iter().map(line).filter(|edge| !edge.is_empty()).collect();
        (!edges.is_empty()).then_some(Shape::Area(edges))
    };
    let way = |value: &Value| Some(line(value)).filter(|line| !line.is_empty()).map(Shape::Line);
    match form.get("type").and_then(Value::as_str) {
        Some("Point") => out.push(Shape::Dot(point(places).unwrap_or(Point::LOST))),
        Some("MultiPoint") => out.extend(line(places).into_iter().map(Shape::Dot)),
        Some("LineString") => out.extend(way(places)),
        Some("MultiLineString") => out.extend(each().filter_map(way)),
        Some("Polygon") => out.extend(area(places)),
        Some("MultiPolygon") => out.extend(each().filter_map(area)),
        Some("GeometryCollection") => {
            form.get("geometries").and_then(Value::as_array).into_iter().flatten().for_each(|form| shapes(form, out));
        }
        _ => {}
    }
}

pub fn write(map: &Map) -> String {
    let of_point = |point: &Point| -> Value { [point.east, point.north].into_iter().chain(point.height).collect() };
    let of_line = |line: &[Point]| -> Value { line.iter().map(of_point).collect() };
    let of_area = |edges: &[Vec<Point>]| -> Value { edges.iter().map(|edge| of_line(edge)).collect() };
    let form = |shape: &Shape| match shape {
        Shape::Dot(point) => json!({ "type": "Point", "coordinates": of_point(point) }),
        Shape::Line(line) => json!({ "type": "LineString", "coordinates": of_line(line) }),
        Shape::Area(edges) => json!({ "type": "Polygon", "coordinates": of_area(edges) }),
    };
    let mut features = Vec::new();
    for place in &map.places {
        let lines: Vec<&[Point]> =
            place.shapes.iter().filter_map(|shape| if let Shape::Line(line) = shape { Some(&line[..]) } else { None }).collect();
        let form = match &place.shapes[..] {
            [] => Value::Null,
            [one] => form(one),
            all if all.len() == lines.len() => {
                json!({ "type": "MultiLineString", "coordinates": lines.iter().map(|line| of_line(line)).collect::<Value>() })
            }
            all => json!({ "type": "GeometryCollection", "geometries": all.iter().map(form).collect::<Value>() }),
        };
        let mut said = Object::new();
        for (name, text) in [("name", &place.name), ("description", &place.words)] {
            if !text.is_empty() {
                said.insert(name.into(), text.clone().into());
            }
        }
        for (name, text) in &place.more {
            said.entry(name.clone()).or_insert_with(|| told(text));
        }
        if let [Shape::Dot(Point { time: Some(time), .. })] = &place.shapes[..] {
            said.insert("time".into(), time.clone().into());
        }
        if place.is_planned {
            said.insert(PLANNED.into(), true.into());
        }
        if lines.iter().any(|line| line.iter().any(|point| point.time.is_some())) {
            let of = |line: &[Point]| -> Value { line.iter().map(|point| json!(point.time)).collect() };
            let times = if let [line] = lines[..] { of(line) } else { lines.iter().map(|line| of(line)).collect() };
            said.insert(TIMES.into(), times);
        }
        features.push(json!({ "type": "Feature", "properties": said, "geometry": form }));
    }
    let mut out = String::from("{\n\"type\": \"FeatureCollection\",\n");
    for (name, text) in [("name", &map.name), ("description", &map.words)] {
        if !text.is_empty() {
            out += &format!("\"{name}\": {},\n", Value::from(text.as_str()));
        }
    }
    // A line for each, as a long way with every number on a line of its own is many times as large.
    let features: Vec<String> = features.iter().map(Value::to_string).collect();
    out + &format!("\"features\": [\n{}\n]\n}}\n", features.join(",\n"))
}

/// Numbers, what is true or false, and lists stay what they are.
fn told(text: &str) -> Value {
    let is_plain = |value: &Value| {
        let written = value.to_string();
        written == text
    };
    serde_json::from_str(text)
        .ok()
        .filter(|value| !matches!(value, Value::String(_) | Value::Null) && is_plain(value))
        .unwrap_or_else(|| text.into())
}
