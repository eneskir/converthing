//! Maps as tables, one of places and one of ways, and tables as maps.

use std::path::Path;

use super::{AREAS, MORE, Map, NOT_PLACED, NOWHERE, Place, Point, Shape, number};
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::tables;

/// What stands in a cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Field {
    #[default]
    Nothing,
    Words(String),
    /// With all its digits.
    Number(String),
}

/// A table of a map; its first row are the names of the columns.
#[derive(Debug, Default)]
pub struct Grid {
    pub name: &'static str,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Field>>,
}

const NAME: &str = "Name";
const DESCRIPTION: &str = "Description";
const TRACK: &str = "Track";
const PART: &str = "Part";
const NORTH: &str = "Latitude";
const EAST: &str = "Longitude";
const HEIGHT: &str = "Elevation";
const TIME: &str = "Time";
/// Both numbers in one cell, or a whole shape as `POINT (28.9 41.0)`.
const SHAPE: &str = "WKT";

/// The names other programs and languages give the same columns, in small letters.
const OTHERS: [(&str, &[&str]); 9] = [
    (NORTH, &["latitude", "lat", "latitude (°)", "gps latitude", "enlem", "breitengrad", "breite", "latitud", "纬度"]),
    (
        EAST,
        &[
            "longitude",
            "lon",
            "lng",
            "long",
            "longitude (°)",
            "gps longitude",
            "boylam",
            "längengrad",
            "länge",
            "longitud",
            "经度",
        ],
    ),
    (
        SHAPE,
        &[
            "wkt",
            "geometry",
            "geom",
            "the_geom",
            "coordinates",
            "coordinate",
            "location",
            "koordinat",
            "koordinatlar",
            "konum",
            "koordinaten",
            "coordenadas",
            "coordonnées",
            "坐标",
        ],
    ),
    (
        HEIGHT,
        &[
            "elevation",
            "ele",
            "altitude",
            "alt",
            "height",
            "elevation (m)",
            "altitude (m)",
            "yükseklik",
            "rakım",
            "höhe",
            "altitud",
            "elevación",
            "élévation",
            "elevação",
            "海拔",
        ],
    ),
    (
        TIME,
        &[
            "time",
            "timestamp",
            "datetime",
            "date time",
            "date",
            "zaman",
            "tarih",
            "zeit",
            "datum",
            "fecha",
            "heure",
            "data",
            "时间",
        ],
    ),
    (NAME, &["name", "title", "ad", "adı", "isim", "başlık", "titel", "nombre", "título", "nom", "titre", "nome", "名称"]),
    (DESCRIPTION, &["description", "desc", "notes", "açıklama", "beschreibung", "descripción", "descrição", "描述"]),
    (TRACK, &["track", "route", "rota", "iz", "strecke", "ruta", "trajet", "trilha", "路线"]),
    (PART, &["part", "segment"]),
];

/// Which of our columns those of a table are. None when they say of no place where it is.
pub fn columns_of(names: &[String]) -> Option<Vec<Option<&'static str>>> {
    let mut found: Vec<Option<&'static str>> = vec![None; names.len()];
    let names: Vec<String> = names.iter().map(|name| name.trim().replace('İ', "i").to_lowercase()).collect();
    for (own, others) in OTHERS {
        // The likeliest name first, wherever it stands.
        let at = others.iter().find_map(|other| names.iter().position(|name| name == other));
        if let Some(at) = at.filter(|&at| found[at].is_none()) {
            found[at] = Some(own);
        }
    }
    let has = |name| found.contains(&Some(name));
    (has(NORTH) && has(EAST) || has(SHAPE)).then_some(found)
}

pub fn read(input: &Path, from: Kind) -> Result<Map> {
    let (sheets, losses) = tables::exact_rows(input, from)?;
    // What a table loses here has no words of its own in a map.
    let mut map = Map::default();
    if !losses.is_empty() {
        map.lose(MORE);
    }
    let mut is_map = false;
    for sheet in sheets {
        let mut rows = sheet.into_iter();
        let Some(names) = rows.next() else { continue };
        let Some(known) = columns_of(&names) else { continue };
        is_map = true;
        // The way that is being read, and which part of it.
        let mut open: Option<(String, String)> = None;
        for row in rows.filter(|row| row.iter().any(|cell| !cell.trim().is_empty())) {
            let get = |name: &str| {
                known.iter().position(|one| *one == Some(name)).and_then(|at| row.get(at)).map_or("", |cell| cell.trim())
            };
            let told = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
            let mut shapes = match (degrees(get(EAST)), degrees(get(NORTH))) {
                (Some(east), Some(north)) => Point::of(east, north).map(Shape::Dot).into_iter().collect(),
                _ => shapes(get(SHAPE)),
            };
            if shapes.is_empty() {
                map.lose(NOT_PLACED);
                continue;
            }
            if let [Shape::Dot(point)] = &mut shapes[..] {
                point.height = point.height.or_else(|| decimal(get(HEIGHT)));
                point.time = told(get(TIME));
            }
            let way = (get(TRACK).to_owned(), get(PART).to_owned());
            if let ([Shape::Dot(point)], false) = (&shapes[..], way.0.is_empty()) {
                let is_same = |open: &(String, String)| open.0 == way.0;
                match map.places.last_mut().filter(|_| open.as_ref().is_some_and(is_same)) {
                    Some(place) if open.as_ref() == Some(&way) => {
                        if let Some(Shape::Line(line)) = place.shapes.last_mut() {
                            line.push(point.clone());
                        }
                    }
                    Some(place) => place.shapes.push(Shape::Line(vec![point.clone()])),
                    None => map.places.push(Place {
                        name: way.0.clone(),
                        shapes: vec![Shape::Line(vec![point.clone()])],
                        ..Place::default()
                    }),
                }
                open = Some(way);
                continue;
            }
            open = None;
            let more = names
                .iter()
                .zip(&known)
                .zip(&row)
                .filter(|((name, known), cell)| known.is_none() && !name.trim().is_empty() && !cell.trim().is_empty());
            let more = more.map(|((name, _), cell)| (name.trim().to_owned(), cell.trim().to_owned())).collect();
            let name = told(get(NAME)).or_else(|| told(get(TRACK))).unwrap_or_default();
            map.places.push(Place { name, words: get(DESCRIPTION).to_owned(), more, shapes, is_planned: false });
        }
    }
    if is_map { Ok(map) } else { Err(Error::Lacks("place")) }
}

/// `41.008`, `41,008`, `41° 0' 29.7" N` or `N 41 0.495`, in degrees.
fn degrees(text: &str) -> Option<f64> {
    if let Some(plain) = decimal(text) {
        return Some(plain);
    }
    let upper = text.trim().to_uppercase();
    let is_side = |sign: char| matches!(sign, 'N' | 'S' | 'E' | 'W' | 'K' | 'G' | 'D' | 'B');
    let sides: Vec<char> = upper.chars().filter(|sign| sign.is_alphabetic()).collect();
    // In Turkish these are K, G, D and B.
    let is_back = match sides[..] {
        [] => false,
        [side] if is_side(side) => matches!(side, 'S' | 'W' | 'G' | 'B'),
        _ => return None,
    };
    let is_number = |sign: char| sign.is_ascii_digit() || matches!(sign, '.' | ',' | '-');
    let parts: Option<Vec<f64>> =
        upper.split(|sign: char| !is_number(sign)).filter(|part| !part.is_empty()).map(decimal).collect();
    let parts = parts?;
    let (&whole, rest) = parts.split_first()?;
    if rest.len() > 2 || rest.iter().any(|part| !(0.0..=60.0).contains(part)) {
        return None;
    }
    let size = whole.abs() + rest.iter().zip([60.0, 3600.0]).map(|(part, of)| part / of).sum::<f64>();
    Some(if is_back || whole.is_sign_negative() { -size } else { size })
}

fn decimal(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = if text.contains('.') { text.to_owned() } else { text.replacen(',', ".", 1) };
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// Shapes as other programs write them in one cell, or two numbers with the northern one first.
fn shapes(text: &str) -> Vec<Shape> {
    let text = text.trim();
    let Some((name, rest)) = text.split_once('(') else {
        let parts: Vec<&str> = if text.contains(';') {
            text.split(';').collect()
        } else {
            text.split(", ").flat_map(|part| part.split(',')).collect()
        };
        let parts = if let [one] = parts[..] { one.split_whitespace().collect() } else { parts };
        let [north, east] = parts[..] else { return Vec::new() };
        return degrees(east)
            .zip(degrees(north))
            .and_then(|(east, north)| Point::of(east, north))
            .map(Shape::Dot)
            .into_iter()
            .collect();
    };
    let name = name.trim().to_uppercase();
    let name = name.rsplit(';').next().unwrap_or(&name).split_whitespace().next().unwrap_or_default().to_owned();
    // Every innermost pair of brackets is a line of points, and an area ends where two of them close.
    let line = |text: &str| -> Vec<Point> {
        let point = |one: &str| {
            let mut parts = one.trim_matches(['(', ')', ' ']).split_whitespace().map(|part| part.parse::<f64>().ok());
            let mut point = Point::of(parts.next()??, parts.next()??)?;
            point.height = parts.next().flatten();
            Some(point)
        };
        text.split(',').filter(|one| !one.trim().is_empty()).map(|one| point(one).unwrap_or(Point::LOST)).collect()
    };
    let lines = |text: &str| -> Vec<Vec<Point>> {
        text.split(')').map(|one| line(one.rsplit('(').next().unwrap_or(one))).filter(|line| !line.is_empty()).collect()
    };
    match &name[..] {
        "POINT" | "MULTIPOINT" => line(rest).into_iter().map(Shape::Dot).collect(),
        "LINESTRING" | "MULTILINESTRING" => lines(rest).into_iter().map(Shape::Line).collect(),
        "POLYGON" => Some(lines(rest)).filter(|edges| !edges.is_empty()).map(Shape::Area).into_iter().collect(),
        "MULTIPOLYGON" => {
            let tight: String = rest.split_whitespace().collect::<Vec<_>>().join(" ").replace(") )", "))").replace(") ,", "),");
            tight.split(")),").map(lines).filter(|edges| !edges.is_empty()).map(Shape::Area).collect()
        }
        _ => Vec::new(),
    }
}

/// The places of a map, and the points of its ways.
pub fn grids(map: &mut Map) -> Vec<Grid> {
    if map.places.iter().any(|place| place.shapes.is_empty()) {
        map.lose(NOWHERE);
    }
    let words = |text: &str| if text.is_empty() { Field::Nothing } else { Field::Words(text.to_owned()) };
    let height = |point: &Point| point.height.map_or(Field::Nothing, |height| Field::Number(number(height)));
    let time = |point: &Point| words(point.time.as_deref().unwrap_or_default());
    let mut more: Vec<&str> = Vec::new();
    let mut known = std::collections::HashSet::new();
    let has_dot = |place: &&Place| place.shapes.iter().any(|shape| matches!(shape, Shape::Dot(_)));
    for (name, _) in map.places.iter().filter(has_dot).flat_map(|place| &place.more) {
        if known.insert(name.as_str()) {
            more.push(name);
        }
    }
    let columns = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
    let mut places = Grid { name: "Places", columns: columns(&[NAME, DESCRIPTION, NORTH, EAST, HEIGHT, TIME]), rows: Vec::new() };
    places.columns.extend(more.iter().map(|&name| name.to_owned()));
    let mut ways = Grid { name: "Tracks", columns: columns(&[TRACK, PART, NORTH, EAST, HEIGHT, TIME]), rows: Vec::new() };
    let (mut has_areas, mut has_more) = (false, false);
    for place in &map.places {
        let mut part = 0;
        for shape in &place.shapes {
            let lines = match shape {
                Shape::Dot(point) => {
                    let said: std::collections::HashMap<&str, &str> =
                        place.more.iter().map(|(name, text)| (name.as_str(), text.as_str())).collect();
                    let mut row = vec![
                        words(&place.name),
                        words(&place.words),
                        Field::Number(number(point.north)),
                        Field::Number(number(point.east)),
                        height(point),
                        time(point),
                    ];
                    row.extend(more.iter().map(|name| words(said.get(name).copied().unwrap_or_default())));
                    places.rows.push(row);
                    continue;
                }
                Shape::Line(line) => std::slice::from_ref(line),
                Shape::Area(edges) => {
                    has_areas = true;
                    edges
                }
            };
            has_more |= !place.more.is_empty() || !place.words.is_empty();
            for line in lines {
                part += 1;
                // A way needs a name, as its points are only told apart by it.
                let name = if place.name.is_empty() { TRACK } else { &place.name };
                for point in line {
                    let row = [
                        Field::Words(name.to_owned()),
                        Field::Number(part.to_string()),
                        Field::Number(number(point.north)),
                        Field::Number(number(point.east)),
                        height(point),
                        time(point),
                    ];
                    ways.rows.push(row.into());
                }
            }
        }
    }
    if has_areas {
        map.lose(AREAS);
    }
    if has_more {
        map.lose(MORE);
    }
    [places, ways].into_iter().filter(|grid| !grid.rows.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degrees_are_read_as_people_write_them() {
        for (text, wanted) in [
            ("41.5", 41.5),
            ("41,5", 41.5),
            ("-0.25", -0.25),
            ("41° 30' 0\" N", 41.5),
            ("W 0 15", -0.25),
            ("28°30′D", 28.5),
            ("33.5 S", -33.5),
        ] {
            assert_eq!(degrees(text), Some(wanted), "{text}");
        }
        for text in ["", "north", "41 70", "1 2 3 4"] {
            assert_eq!(degrees(text), None, "{text}");
        }
    }

    #[test]
    fn shapes_in_one_cell_are_read() {
        let at = |east: f64, north: f64| Point { east, north, ..Point::default() };
        assert_eq!(shapes("POINT (28.9 41)"), [Shape::Dot(at(28.9, 41.0))]);
        assert_eq!(shapes("SRID=4326;POINT Z (28.9 41 7)"), [Shape::Dot(Point { height: Some(7.0), ..at(28.9, 41.0) })]);
        assert_eq!(shapes("41, 28.9"), [Shape::Dot(at(28.9, 41.0))]);
        assert_eq!(shapes("41.0 28.9"), [Shape::Dot(at(28.9, 41.0))]);
        assert_eq!(shapes("MULTILINESTRING ((1 2, 3 4), (5 6, 7 8))").len(), 2);
        let area = |text: &str| {
            shapes(text).iter().map(|shape| if let Shape::Area(edges) = shape { edges.len() } else { 0 }).collect::<Vec<_>>()
        };
        assert_eq!(area("POLYGON ((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1))"), [2]);
        assert_eq!(area("MULTIPOLYGON (((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1)), ((8 8, 9 8, 9 9, 8 8)))"), [2, 1]);
        assert!(shapes("somewhere").is_empty() && shapes("CIRCLE (1 2)").is_empty());
    }

    #[test]
    fn columns_are_known_in_other_languages() {
        let of = |names: &[&str]| columns_of(&names.iter().map(|&name| name.to_owned()).collect::<Vec<_>>());
        assert_eq!(of(&["Ad", "Enlem", "Boylam", "Not"]), Some(vec![Some(NAME), Some(NORTH), Some(EAST), None]));
        assert_eq!(of(&["WKT", "name"]), Some(vec![Some(SHAPE), Some(NAME)]));
        assert!(of(&["Name", "Latitude"]).is_none() && of(&["Name", "Price"]).is_none());
    }
}
