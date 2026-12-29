//! KML: the maps of Google Earth, plain or in a ZIP.

use super::{LOOKS, Map, PICTURES, PLANNED, Place, Point, Shape, number};
use crate::error::Result;
use crate::xml::{self, Element, Event, Node, Reader};

pub fn read(text: &str) -> Result<Map> {
    let mut map = Map::default();
    let mut reader = Reader::new(text);
    // Whether a folder or the whole file has been named already.
    let mut is_inside = false;
    while let Some(event) = reader.turn()? {
        let Event::Begin(tag) = event else { continue };
        match tag.local() {
            "Placemark" => {
                let element = element(&mut reader, tag)?;
                let place = place(&element, &mut map);
                map.places.push(place);
            }
            "Document" | "kml" => {}
            "Folder" => is_inside = true,
            "Style" | "StyleMap" => {
                map.lose(LOOKS);
                reader.skip()?;
            }
            "GroundOverlay" | "ScreenOverlay" | "PhotoOverlay" => {
                map.lose(PICTURES);
                reader.skip()?;
            }
            "name" if map.name.is_empty() && !is_inside => map.name = reader.text()?.trim().to_owned(),
            "description" if map.words.is_empty() && !is_inside => map.words = reader.text()?.trim().to_owned(),
            _ => reader.skip()?,
        }
    }
    Ok(map)
}

/// The element that has just begun, with everything in it.
fn element(reader: &mut Reader, tag: xml::Tag) -> Result<Element> {
    let mut open = vec![Element::of(tag)];
    while let Some(event) = reader.turn()? {
        match event {
            Event::Begin(tag) => open.push(Element::of(tag)),
            Event::Text(text) => {
                if let Some(parent) = open.last_mut() {
                    parent.nodes.push(Node::Text(text.into_owned()));
                }
            }
            Event::End(_) => {
                let Some(done) = open.pop() else { break };
                match open.last_mut() {
                    Some(parent) => parent.nodes.push(Node::Element(done)),
                    None => return Ok(done),
                }
            }
            Event::Comment(_) | Event::Instruction(_) => {}
        }
    }
    crate::error::damaged("a place of the map has no end")
}

fn place(element: &Element, map: &mut Map) -> Place {
    let words = |name: &str| element.child(name).map(|child| child.text().trim().to_owned()).unwrap_or_default();
    let mut place = Place { name: words("name"), words: words("description"), ..Place::default() };
    for data in element.child("ExtendedData").into_iter().flat_map(everything) {
        let (name, value) = match data.local() {
            "Data" => (data.get("name"), data.child("value").map(Element::text)),
            "SimpleData" => (data.get("name"), Some(data.text())),
            _ => continue,
        };
        if let (Some(name), Some(value)) = (name, value.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())) {
            if name == PLANNED && ["1", "true"].contains(&&value.to_lowercase()[..]) {
                place.is_planned = true;
            } else {
                place.more.push((name.to_owned(), value));
            }
        }
    }
    for child in element.children() {
        shapes(child, &mut place.shapes);
    }
    let when = element.child("TimeStamp").and_then(|stamp| stamp.child("when")).map(|when| when.text().trim().to_owned());
    if let (Some(when), [Shape::Dot(point)]) = (when, &mut place.shapes[..]) {
        point.time = Some(when);
    }
    if element.child("Style").is_some() {
        map.lose(LOOKS);
    }
    place
}

/// The children of an element and theirs.
fn everything(element: &Element) -> Vec<&Element> {
    element.children().flat_map(|child| std::iter::once(child).chain(child.children())).collect()
}

fn shapes(element: &Element, out: &mut Vec<Shape>) {
    let line = |element: &Element| points(&element.child("coordinates").map(Element::text).unwrap_or_default());
    match element.local() {
        "Point" => out.extend(line(element).into_iter().next().map(Shape::Dot)),
        "LineString" | "LinearRing" => out.extend(Some(line(element)).filter(|line| !line.is_empty()).map(Shape::Line)),
        "Polygon" => {
            let edges = |name: &'static str| element.children().filter(move |child| child.is(name)).flat_map(Element::children);
            let edges = edges("outerBoundaryIs").take(1).chain(edges("innerBoundaryIs")).map(line);
            let edges: Vec<_> = edges.filter(|edge| !edge.is_empty()).collect();
            out.extend(Some(edges).filter(|edges| !edges.is_empty()).map(Shape::Area));
        }
        "Track" => out.extend(Some(track(element)).filter(|line| !line.is_empty()).map(Shape::Line)),
        "MultiGeometry" | "MultiTrack" => element.children().for_each(|child| shapes(child, out)),
        _ => {}
    }
}

/// Points as `east,north,height`, with room between them.
fn points(text: &str) -> Vec<Point> {
    text.split_whitespace().map(|one| point(one.split(',')).unwrap_or(Point::LOST)).collect()
}

fn point<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<Point> {
    let mut part = || parts.next()?.trim().parse::<f64>().ok();
    let mut point = Point::of(part()?, part()?)?;
    point.height = part().filter(|height| height.is_finite());
    Some(point)
}

/// Times and places in two rows beside each other.
fn track(element: &Element) -> Vec<Point> {
    let texts = |name: &'static str| element.children().filter(move |child| child.is(name)).map(Element::text);
    let mut times = texts("when").map(|time| time.trim().to_owned());
    let with_time = |place: String| {
        let time = times.next().filter(|time| !time.is_empty());
        Point { time, ..point(place.split_whitespace()).unwrap_or(Point::LOST) }
    };
    texts("coord").map(with_time).collect()
}

pub fn write(map: &Map) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<kml xmlns=\"http://www.opengis.net/kml/2.2\" xmlns:gx=\"http://www.google.com/kml/ext/2.2\">\n<Document>\n",
    );
    let say = |out: &mut String, room: &str, name: &str, text: &str| {
        if !text.is_empty() {
            *out += &format!("{room}<{name}>{}</{name}>\n", xml::escaped(text));
        }
    };
    say(&mut out, "  ", "name", &map.name);
    say(&mut out, "  ", "description", &map.words);
    for place in &map.places {
        out += "  <Placemark>\n";
        say(&mut out, "    ", "name", &place.name);
        say(&mut out, "    ", "description", &place.words);
        if let [Shape::Dot(Point { time: Some(time), .. })] = &place.shapes[..] {
            out += &format!("    <TimeStamp><when>{}</when></TimeStamp>\n", xml::escaped(time));
        }
        let planned = place.is_planned.then(|| (PLANNED.to_owned(), "1".to_owned()));
        if !place.more.is_empty() || planned.is_some() {
            out += "    <ExtendedData>\n";
            for (name, value) in place.more.iter().chain(&planned) {
                out += &format!("      <Data name=\"{}\"><value>{}</value></Data>\n", xml::quoted(name), xml::escaped(value));
            }
            out += "    </ExtendedData>\n";
        }
        if place.shapes.len() > 1 {
            out += "    <MultiGeometry>\n";
        }
        place.shapes.iter().for_each(|shape| write_shape(shape, &mut out));
        if place.shapes.len() > 1 {
            out += "    </MultiGeometry>\n";
        }
        out += "  </Placemark>\n";
    }
    out + "</Document>\n</kml>\n"
}

fn write_shape(shape: &Shape, out: &mut String) {
    let place = |point: &Point, sign: &str| {
        let height = point.height.map(|height| format!("{sign}{}", number(height))).unwrap_or_default();
        format!("{}{sign}{}{height}", number(point.east), number(point.north))
    };
    let line = |points: &[Point]| {
        let all: Vec<String> = points.iter().map(|point| place(point, ",")).collect();
        format!("<coordinates>{}</coordinates>", all.join(" "))
    };
    match shape {
        Shape::Dot(point) => *out += &format!("    <Point><coordinates>{}</coordinates></Point>\n", place(point, ",")),
        Shape::Line(points) if points.iter().all(|point| point.time.is_some()) => {
            *out += "    <gx:Track>\n";
            for point in points {
                *out += &format!("      <when>{}</when>\n", xml::escaped(point.time.as_deref().unwrap_or_default()));
            }
            // It always has three numbers.
            for point in points {
                let zero = if point.height.is_none() { " 0" } else { "" };
                *out += &format!("      <gx:coord>{}{zero}</gx:coord>\n", place(point, " "));
            }
            *out += "    </gx:Track>\n";
        }
        Shape::Line(points) => {
            *out += &format!("    <LineString><tessellate>1</tessellate>{}</LineString>\n", line(points));
        }
        Shape::Area(edges) => {
            *out += "    <Polygon>\n";
            for (at, edge) in edges.iter().enumerate() {
                let name = if at == 0 { "outerBoundaryIs" } else { "innerBoundaryIs" };
                *out += &format!("      <{name}><LinearRing>{}</LinearRing></{name}>\n", line(edge));
            }
            *out += "    </Polygon>\n";
        }
    }
}
