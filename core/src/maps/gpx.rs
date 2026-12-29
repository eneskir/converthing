//! GPX: what devices that know their place write.

use super::{Map, Place, Point, Shape, VALUES, number};
use crate::error::Result;
use crate::xml::{self, Event, Reader};

/// Reads one part after the other, since a long way has a great many points.
pub fn read(text: &str) -> Result<Map> {
    let mut map = Map::default();
    let mut reader = Reader::new(text);
    while let Some(event) = reader.turn()? {
        let Event::Begin(tag) = event else { continue };
        match tag.local() {
            "wpt" => {
                let mut place = Place::default();
                let point = point(&mut reader, &tag, &mut map, Some(&mut place))?;
                place.shapes.push(Shape::Dot(point.unwrap_or(Point::LOST)));
                map.places.push(place);
            }
            "rte" | "trk" => {
                let place = way(&mut reader, tag.local() == "rte", &mut map)?;
                map.places.push(place);
            }
            "metadata" => about(&mut reader, &mut map)?,
            // Older files say it without a part of its own.
            "name" if map.name.is_empty() => map.name = reader.text()?.trim().to_owned(),
            "desc" if map.words.is_empty() => map.words = reader.text()?.trim().to_owned(),
            "extensions" => reader.skip()?,
            _ => {}
        }
    }
    Ok(map)
}

fn about(reader: &mut Reader, map: &mut Map) -> Result<()> {
    while let Some(event) = reader.turn()? {
        match event {
            Event::End(_) => break,
            Event::Begin(tag) => match tag.local() {
                "name" => map.name = reader.text()?.trim().to_owned(),
                "desc" => map.words = reader.text()?.trim().to_owned(),
                _ => reader.skip()?,
            },
            _ => {}
        }
    }
    Ok(())
}

fn say(place: &mut Place, name: &str, text: &str) {
    let text = text.trim();
    match name {
        _ if text.is_empty() => {}
        "name" => place.name = text.to_owned(),
        "desc" => place.words = text.to_owned(),
        // Many devices write the same twice.
        "cmt" if place.words.is_empty() || place.words == text => place.words = text.to_owned(),
        "cmt" => place.more.push(("comment".to_owned(), text.to_owned())),
        "sym" => place.more.push(("symbol".to_owned(), text.to_owned())),
        "type" => place.more.push(("type".to_owned(), text.to_owned())),
        _ => {}
    }
}

fn point(reader: &mut Reader, tag: &xml::Tag, map: &mut Map, mut place: Option<&mut Place>) -> Result<Option<Point>> {
    let part = |name: &str| tag.get(name).and_then(|value| value.trim().parse::<f64>().ok());
    let mut point = part("lon").zip(part("lat")).and_then(|(east, north)| Point::of(east, north));
    while let Some(event) = reader.turn()? {
        match event {
            Event::End(_) => break,
            Event::Begin(tag) => match (tag.local(), &mut point) {
                ("ele", Some(point)) => {
                    point.height = reader.text()?.trim().parse().ok().filter(|height: &f64| height.is_finite())
                }
                ("time", Some(point)) => point.time = Some(reader.text()?.trim().to_owned()).filter(|time| !time.is_empty()),
                ("name" | "desc" | "cmt" | "sym" | "type", _) if place.is_some() => {
                    let text = reader.text()?;
                    if let Some(place) = place.as_deref_mut() {
                        say(place, tag.local(), &text);
                    }
                }
                ("extensions", _) => {
                    map.lose(VALUES);
                    reader.skip()?;
                }
                _ => reader.skip()?,
            },
            _ => {}
        }
    }
    Ok(point)
}

fn way(reader: &mut Reader, is_planned: bool, map: &mut Map) -> Result<Place> {
    let mut place = Place { is_planned, ..Place::default() };
    let mut line = Vec::new();
    while let Some(event) = reader.turn()? {
        match event {
            Event::End(tag) => match xml::local(tag) {
                "trkseg" => end(&mut line, &mut place),
                _ => break,
            },
            Event::Begin(tag) => match tag.local() {
                "trkpt" | "rtept" => line.push(point(reader, &tag, map, None)?.unwrap_or(Point::LOST)),
                "trkseg" => {}
                "name" | "desc" | "cmt" | "type" => {
                    let text = reader.text()?;
                    say(&mut place, tag.local(), &text);
                }
                _ => reader.skip()?,
            },
            _ => {}
        }
    }
    end(&mut line, &mut place);
    Ok(place)
}

fn end(line: &mut Vec<Point>, place: &mut Place) {
    if !line.is_empty() {
        place.shapes.push(Shape::Line(std::mem::take(line)));
    }
}

/// The order in which the parts stand is laid down: points, planned ways, then ways that were gone.
pub fn write(map: &Map) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx version=\"1.1\" creator=\"Converthing\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n",
    );
    let say = |out: &mut String, room: &str, name: &str, text: &str| {
        if !text.is_empty() {
            *out += &format!("{room}<{name}>{}</{name}>\n", xml::escaped(text));
        }
    };
    if !map.name.is_empty() || !map.words.is_empty() {
        out += "  <metadata>\n";
        say(&mut out, "    ", "name", &map.name);
        say(&mut out, "    ", "desc", &map.words);
        out += "  </metadata>\n";
    }
    let dot = |out: &mut String, room: &str, name: &str, point: &Point, place: Option<&Place>| {
        *out += &format!("{room}<{name} lat=\"{}\" lon=\"{}\">", number(point.north), number(point.east));
        if let Some(height) = point.height {
            *out += &format!("<ele>{}</ele>", number(height));
        }
        if let Some(time) = &point.time {
            *out += &format!("<time>{}</time>", xml::escaped(time));
        }
        if let Some(place) = place {
            for (name, text) in [("name", &place.name), ("desc", &place.words)] {
                if !text.is_empty() {
                    *out += &format!("<{name}>{}</{name}>", xml::escaped(text));
                }
            }
        }
        *out += &format!("</{name}>\n");
    };
    for place in &map.places {
        for shape in &place.shapes {
            if let Shape::Dot(point) = shape {
                dot(&mut out, "  ", "wpt", point, Some(place));
            }
        }
    }
    let lines = |place: &Place| -> Vec<Vec<Point>> {
        let of = |shape: &Shape| match shape {
            Shape::Dot(_) => Vec::new(),
            Shape::Line(line) => vec![line.clone()],
            Shape::Area(edges) => edges.clone(),
        };
        place.shapes.iter().flat_map(of).collect()
    };
    for is_planned in [true, false] {
        for place in map.places.iter().filter(|place| place.is_planned == is_planned) {
            let lines = lines(place);
            if lines.is_empty() {
                continue;
            }
            if is_planned {
                for line in &lines {
                    out += "  <rte>\n";
                    say(&mut out, "    ", "name", &place.name);
                    say(&mut out, "    ", "desc", &place.words);
                    line.iter().for_each(|point| dot(&mut out, "    ", "rtept", point, None));
                    out += "  </rte>\n";
                }
                continue;
            }
            out += "  <trk>\n";
            say(&mut out, "    ", "name", &place.name);
            say(&mut out, "    ", "desc", &place.words);
            for line in &lines {
                out += "    <trkseg>\n";
                line.iter().for_each(|point| dot(&mut out, "      ", "trkpt", point, None));
                out += "    </trkseg>\n";
            }
            out += "  </trk>\n";
        }
    }
    out + "</gpx>\n"
}
