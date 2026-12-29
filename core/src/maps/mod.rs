//! Places, routes and areas on the earth: from one kind of map file into another, and as lists.

mod geojson;
mod gpx;
mod kml;
mod listed;

use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::zip::Archive;
use crate::{charset, parts, xml};

pub use listed::{Field, columns_of, grids};

const LOOKS: &str = "colours and signs of the map are not in it";
const VALUES: &str = "values of sensors, such as the heart rate, are not in it";
const PICTURES: &str = "pictures that lie on the map are not in it";
const AREAS: &str = "areas became the lines around them";
/// What a way that somebody means to take is marked with, where the kind of file has no word for it.
const PLANNED: &str = "planned";
const MORE: &str = "values that such a file has no place for are not in it";
const NOT_PLACED: &str = "rows without a location are not in it";
const NOWHERE: &str = "places without a location are not in it";
const OFF_EARTH: &str = "points that are not on the earth are not in it";
const HALF_TIMED: &str = "routes with a time at only some of their points come without times";

/// In degrees, and metres above the sea.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Point {
    pub east: f64,
    pub north: f64,
    pub height: Option<f64>,
    /// As the file has it: 2024-05-01T08:00:00Z.
    pub time: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Dot(Point),
    Line(Vec<Point>),
    /// Its edge, and those of the holes in it. Each ends where it begins.
    Area(Vec<Vec<Point>>),
}

/// What has a name on a map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub name: String,
    pub words: String,
    /// Whatever else is said of it, by name.
    pub more: Vec<(String, String)>,
    /// Lines that follow each other are parts of one track.
    pub shapes: Vec<Shape>,
    /// A way that somebody planned, not one that somebody went.
    pub is_planned: bool,
}

#[derive(Debug, Default)]
pub struct Map {
    pub name: String,
    pub words: String,
    pub places: Vec<Place>,
    pub losses: Vec<&'static str>,
}

impl Map {
    fn lose(&mut self, what: &'static str) {
        if !self.losses.contains(&what) {
            self.losses.push(what);
        }
    }

    /// Takes out the points that could not be read. A way ends before one and begins again behind it, as nobody knows where it went.
    fn settle(&mut self) {
        let is_there = |point: &Point| !point.east.is_nan();
        let mut is_whole = true;
        for mut place in std::mem::take(&mut self.places) {
            for shape in std::mem::take(&mut place.shapes) {
                match shape {
                    Shape::Dot(point) if !is_there(&point) => is_whole = false,
                    Shape::Line(line) if !line.iter().all(is_there) => {
                        is_whole = false;
                        let parts = line.split(|point| !is_there(point)).filter(|part| !part.is_empty());
                        place.shapes.extend(parts.map(|part| Shape::Line(part.to_vec())));
                    }
                    Shape::Area(mut edges) if !edges.iter().flatten().all(is_there) => {
                        is_whole = false;
                        edges.iter_mut().for_each(|edge| edge.retain(is_there));
                        // Without its outer edge there is no area, only what were holes in it.
                        if !edges[0].is_empty() {
                            edges.retain(|edge| !edge.is_empty());
                            place.shapes.push(Shape::Area(edges));
                        }
                    }
                    shape => place.shapes.push(shape),
                }
            }
            self.places.push(place);
        }
        if !is_whole {
            self.lose(OFF_EARTH);
        }
    }

    fn has_areas(&self) -> bool {
        self.places.iter().flat_map(|place| &place.shapes).any(|shape| matches!(shape, Shape::Area(_)))
    }
}

impl Point {
    /// Where one stands that cannot be read, until the map is settled.
    const LOST: Self = Self { east: f64::NAN, north: f64::NAN, height: None, time: None };

    /// None where it is not on the earth.
    fn of(east: f64, north: f64) -> Option<Self> {
        let is_there = east.is_finite() && north.is_finite() && north.abs() <= 90.0 && east.abs() <= 360.0;
        is_there.then(|| Self { east, north, ..Self::default() })
    }
}

/// A number as short as it can be written without losing any of it.
fn number(value: f64) -> String {
    format!("{value}")
}

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Gpx | Kind::Kml | Kind::Kmz | Kind::GeoJson)
}

fn is_list(kind: Kind) -> bool {
    matches!(kind, Kind::Csv | Kind::Tsv | Kind::Xlsx | Kind::Ods)
}

pub fn can(from: Kind, to: Kind) -> bool {
    from != to && is(to) && (is(from) || is_list(from))
}

/// Whether this very table has places on the earth, by the names of its columns.
pub fn suits(input: &Path, from: Kind) -> bool {
    !is_list(from)
        || crate::tables::names_of(input, from).is_ok_and(|sheets| sheets.iter().any(|names| columns_of(names).is_some()))
}

/// What a text is, by its first lines in small letters.
pub fn kind_of(start: &str) -> Option<Kind> {
    if start.starts_with('<') {
        return [("<gpx", Kind::Gpx), ("<kml", Kind::Kml)]
            .into_iter()
            .find(|(mark, _)| start.contains(mark))
            .map(|(_, kind)| kind);
    }
    let is_one = start.starts_with('{')
        && start.contains("\"type\"")
        && ["\"featurecollection\"", "\"feature\""].iter().any(|mark| start.contains(mark));
    is_one.then_some(Kind::GeoJson)
}

pub fn read(input: &Path, from: Kind) -> Result<Map> {
    let mut map = match from {
        Kind::Gpx => gpx::read(&xml::text_of(&parts::whole(input)?))?,
        Kind::Kml => kml::read(&xml::text_of(&parts::whole(input)?))?,
        Kind::Kmz => {
            const LARGEST: u64 = 1 << 30;
            let packed = Archive::open(parts::whole(input)?)?;
            let is_map = |name: &&str| name.to_lowercase().ends_with(".kml");
            // The first one is the map, whatever it is called.
            let name = packed.names().find(is_map).ok_or(Error::Lacks("place"))?.to_owned();
            kml::read(&xml::text_of(&packed.read(&name, LARGEST)?))?
        }
        Kind::GeoJson => geojson::read(&charset::read(&parts::whole(input)?, None).text)?,
        _ => listed::read(input, from)?,
    };
    map.settle();
    if map.places.iter().all(|place| place.shapes.is_empty()) { Err(Error::Lacks("place")) } else { Ok(map) }
}

pub fn convert(input: &Path, (from, to): (Kind, Kind), output: &Path) -> Result<Vec<String>> {
    let mut map = read(input, from)?;
    if map.name.is_empty() {
        map.name = input.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    }
    let is_half_timed = |shape: &Shape| matches!(shape, Shape::Line(line) if line.iter().any(|one| one.time.is_some()) && line.iter().any(|one| one.time.is_none()));
    if matches!(to, Kind::Kml | Kind::Kmz) && map.places.iter().flat_map(|place| &place.shapes).any(is_half_timed) {
        map.lose(HALF_TIMED);
    }
    match to {
        Kind::Gpx => {
            if map.places.iter().any(|place| place.shapes.is_empty()) {
                map.lose(NOWHERE);
            }
            if map.has_areas() {
                map.lose(AREAS);
            }
            if map.places.iter().any(|place| !place.more.is_empty()) {
                map.lose(MORE);
            }
            fs::write(output, gpx::write(&map))?;
        }
        Kind::GeoJson => fs::write(output, geojson::write(&map))?,
        Kind::Kmz => {
            let mut packed = crate::zip::Writer::new(fs::File::create(output)?);
            packed.pack_all("doc.kml", kml::write(&map).as_bytes())?;
            packed.finish()?;
        }
        _ => fs::write(output, kml::write(&map))?,
    }
    Ok(map.losses.into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Map {
        let at = |east: f64, north: f64, height: Option<f64>, time: &str| Point {
            east,
            north,
            height,
            time: Some(time.to_owned()).filter(|time| !time.is_empty()),
        };
        let place = |name: &str, shapes: Vec<Shape>| Place { name: name.into(), shapes, ..Place::default() };
        let edge = vec![at(0.0, 0.0, None, ""), at(4.0, 0.0, None, ""), at(4.0, 3.5, None, ""), at(0.0, 0.0, None, "")];
        let hole = vec![at(1.0, 0.5, None, ""), at(2.0, 0.5, None, ""), at(2.0, 1.0, None, ""), at(1.0, 0.5, None, "")];
        Map {
            name: "A & B".into(),
            places: vec![
                Place {
                    words: "first <b>line</b>\nsecond".into(),
                    more: vec![("depth".into(), "12 m".into())],
                    ..place("Well", vec![Shape::Dot(at(28.978_359, 41.008_238, Some(39.5), ""))])
                },
                place(
                    "Morning walk",
                    vec![
                        Shape::Line(vec![
                            at(28.1, 41.1, Some(10.0), "2024-05-01T08:00:00Z"),
                            at(28.2, 41.2, Some(11.5), "2024-05-01T08:00:05Z"),
                        ]),
                        Shape::Line(vec![
                            at(28.3, 41.3, Some(12.0), "2024-05-01T09:00:00Z"),
                            at(28.4, 41.4, Some(0.5), "2024-05-01T09:00:05Z"),
                        ]),
                    ],
                ),
                Place {
                    is_planned: true,
                    ..place("Way home", vec![Shape::Line(vec![at(-0.1, 51.5, None, ""), at(-0.2, 51.6, None, "")])])
                },
                place("Garden", vec![Shape::Area(vec![edge, hole])]),
            ],
            ..Map::default()
        }
    }

    #[test]
    fn every_kind_gives_back_what_it_was_given() {
        let map = sample();
        assert_eq!(geojson::read(&geojson::write(&map)).unwrap().places, map.places);
        let back = kml::read(&kml::write(&map)).unwrap();
        assert_eq!(back.name, map.name);
        assert_eq!(back.places, map.places);
        let back = gpx::read(&gpx::write(&map)).unwrap();
        assert_eq!(back.places[0], Place { more: Vec::new(), ..map.places[0].clone() });
        assert_eq!(back.places.iter().find(|place| place.is_planned), Some(&map.places[2]));
        assert!(back.places.contains(&map.places[1]));
    }

    /// What becomes of a map as a file of another kind, and what is told of it.
    fn converted(text: &str, from: Kind, to: Kind) -> (Map, Vec<String>) {
        let place = |kind: Kind| {
            let name = format!("converthing-map-{}-{:?}-{from:?}-{to:?}", std::process::id(), std::thread::current().id());
            std::env::temp_dir().join(name.replace(['(', ')'], "")).with_extension(kind.endings()[0])
        };
        fs::write(place(from), text).unwrap();
        let losses = convert(&place(from), (from, to), &place(to)).unwrap();
        let map = read(&place(to), to).unwrap();
        [from, to].iter().for_each(|&kind| fs::remove_file(place(kind)).unwrap());
        (map, losses)
    }

    #[test]
    fn what_a_map_cannot_show_is_told() {
        let shape =
            |form: &str, name: &str| format!(r#"{{"type":"Feature","properties":{{"name":"{name}"}},"geometry":{form}}}"#);
        let map = |parts: &[String]| format!(r#"{{"type":"FeatureCollection","features":[{}]}}"#, parts.join(","));
        let dot = shape(r#"{"type":"Point","coordinates":[10,20]}"#, "Located");
        let nowhere = map(&[dot.clone(), shape("null", "Awaiting survey")]);
        let (back, losses) = converted(&nowhere, Kind::GeoJson, Kind::Kml);
        assert_eq!((back.places[1].name.as_str(), back.places[1].shapes.len(), losses.len()), ("Awaiting survey", 0, 0));
        assert_eq!(geojson::read(&geojson::write(&back)).unwrap().places, back.places);
        let (back, losses) = converted(&nowhere, Kind::GeoJson, Kind::Gpx);
        assert_eq!((back.places.len(), losses), (1, vec![NOWHERE.to_owned()]));

        // No way is drawn across a point that is not there, and the times stay with their points.
        let way = r#"{"type":"Feature","properties":{"coordTimes":["1","2","3","4"]},"geometry":
            {"type":"LineString","coordinates":[[10,20],[11,999],[12,22],[13,23]]}}"#;
        let (back, losses) = converted(way, Kind::GeoJson, Kind::Gpx);
        let times = |shape: &Shape| match shape {
            Shape::Line(line) => line.iter().map(|point| point.time.clone().unwrap()).collect::<String>(),
            _ => String::new(),
        };
        assert_eq!(back.places[0].shapes.iter().map(times).collect::<Vec<_>>(), ["1", "34"]);
        assert_eq!(losses, [OFF_EARTH]);

        let time = |time: &str| format!("<time>2026-01-01T10:{time}:00Z</time>");
        let points = [time("00"), String::new(), time("10")].map(|time| format!("<trkpt lat='10' lon='20'>{time}</trkpt>"));
        let track = format!("<gpx version='1.1'><trk><trkseg>{}</trkseg></trk></gpx>", points.concat());
        assert_eq!(converted(&track, Kind::Gpx, Kind::Kml).1, [HALF_TIMED]);
        assert_eq!(converted(&track, Kind::Gpx, Kind::GeoJson).1, Vec::<String>::new());
    }

    #[test]
    fn a_way_is_planned_only_when_the_map_says_so() {
        for (value, is_planned) in [("1", true), ("true", true), ("0", false), ("false", false), ("in May", false)] {
            let text = format!(
                "<kml><Placemark><ExtendedData><Data name='planned'><value>{value}</value></Data></ExtendedData>\
                 <LineString><coordinates>10,20 11,21</coordinates></LineString></Placemark></kml>"
            );
            let place = kml::read(&text).unwrap().places.remove(0);
            assert_eq!((place.is_planned, place.more.is_empty()), (is_planned, is_planned), "{value}");
        }
    }

    #[test]
    fn maps_are_known_by_their_first_lines() {
        assert_eq!(kind_of("<?xml version=\"1.0\"?>\n<gpx version=\"1.1\">"), Some(Kind::Gpx));
        assert_eq!(kind_of("<kml xmlns=\"http://www.opengis.net/kml/2.2\">"), Some(Kind::Kml));
        assert_eq!(kind_of("{ \"type\": \"featurecollection\", \"features\": []}"), Some(Kind::GeoJson));
        assert_eq!(kind_of("{\"type\": \"bill\"}"), None);
    }
}
