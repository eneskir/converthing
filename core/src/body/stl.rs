//! STL: triangles and nothing else, as bytes or as words.

use super::{Body, Numbers, Part, Triple, byte, key, unit, way_of};
use crate::error::{Result, damaged};

const HEAD: usize = 84;
const FACE: usize = 50;

pub fn is_one(head: &[u8], length: u64) -> bool {
    let count = u64::from(count(head));
    count > 0 && HEAD as u64 + count * FACE as u64 == length || is_text(head)
}

fn is_text(head: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&head[..head.len().min(1000)]).trim_start().to_ascii_lowercase();
    start.starts_with("solid") && start.contains("facet")
}

/// How many triangles it says that it has.
fn count(data: &[u8]) -> u32 {
    data.get(80..HEAD).map_or(0, |count| u32::from_le_bytes([count[0], count[1], count[2], count[3]]))
}

pub fn read(data: &[u8]) -> Result<Body> {
    let count = count(data) as usize;
    // Some begin with the word of the other kind although they are packed.
    if data.len() < HEAD || is_text(data) && HEAD + count.saturating_mul(FACE) != data.len() {
        return read_text(&String::from_utf8_lossy(data));
    }
    let head = &data[..80];
    // Two programs keep colours in the two bytes that mean nothing, each in its own way.
    let whole = head.windows(10).find(|part| part.starts_with(b"COLOR=")).map(|part| [part[6], part[7], part[8], part[9]]);
    let faces = data[HEAD..].chunks_exact(FACE).take(count);
    let is_coloured = whole.is_some() || faces.clone().any(|face| face[49] & 0x80 != 0);
    let mut part = Part::default();
    let mut numbers = Numbers::new();
    for face in faces {
        let number = |at: usize| f64::from(f32::from_le_bytes([face[at], face[at + 1], face[at + 2], face[at + 3]]));
        let mark = u16::from_le_bytes([face[48], face[49]]);
        let is_marked = mark & 0x8000 != 0;
        let five = |shift: u32| (u32::from(mark >> shift & 31) * 255 / 31) as u8;
        let colour = match whole {
            _ if !is_coloured => [0; 4],
            Some(whole) if is_marked => whole,
            Some(_) => [five(0), five(5), five(10), 255],
            None if is_marked => [five(10), five(5), five(0), 255],
            None => super::PLAIN.map(byte),
        };
        let corners = [12, 24, 36].map(|at| {
            let point = [number(at), number(at + 4), number(at + 8)];
            let (corner, is_new) = numbers.of((key(point), colour));
            if is_new {
                part.points.push(point);
                part.colours.extend(is_coloured.then_some(colour));
            }
            corner
        });
        part.faces.push(corners);
    }
    Ok(Body { parts: vec![part], ..Body::default() })
}

fn read_text(text: &str) -> Result<Body> {
    let mut body = Body::default();
    let mut part = Part::default();
    let mut numbers = Numbers::new();
    let mut corners: Vec<u32> = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next().unwrap_or_default().to_ascii_lowercase().as_str() {
            "solid" => part.name = words.collect::<Vec<_>>().join(" "),
            "vertex" => {
                let sides: Vec<f64> = words.map_while(|word| word.parse().ok()).collect();
                let Ok(point) = Triple::try_from(sides) else { return damaged("a corner has no place") };
                let (corner, is_new) = numbers.of(key(point));
                if is_new {
                    part.points.push(point);
                }
                corners.push(corner);
            }
            "endfacet" => {
                part.faces.extend(corners.windows(2).skip(1).map(|two| [corners[0], two[0], two[1]]));
                corners.clear();
            }
            "endsolid" => {
                body.parts.push(std::mem::take(&mut part));
                numbers = Numbers::new();
            }
            _ => {}
        }
    }
    body.parts.push(part);
    Ok(body)
}

pub fn write(body: &Body) -> Vec<u8> {
    let mut out = vec![b' '; 80];
    let count: usize = body.parts.iter().map(|part| part.faces.len()).sum();
    out.extend((count as u32).to_le_bytes());
    out.reserve(count * FACE);
    for part in &body.parts {
        for face in &part.faces {
            let corners = face.map(|corner| part.points[corner as usize]);
            for side in [unit(way_of(part, face))].iter().chain(&corners).flatten() {
                out.extend((*side as f32).to_le_bytes());
            }
            out.extend([0, 0]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cube, volume};
    use super::*;

    #[test]
    fn words_and_bytes_give_the_same() {
        let text = "solid a b\nfacet normal 0 0 1\n outer loop\n  vertex 0 0 0\n  vertex 1 0 0\n  vertex 0 1e0 0\n endloop\nendfacet\nendsolid\n";
        let body = read(text.as_bytes()).unwrap();
        assert_eq!((body.parts[0].name.as_str(), body.parts[0].points.len(), body.parts[0].faces.len()), ("a b", 3, 1));
        assert!(is_one(text.as_bytes(), text.len() as u64));
        let packed = write(&Body { parts: vec![cube([1.0, 2.0, 3.0])], ..Body::default() });
        assert!(is_one(&packed, packed.len() as u64) && !is_one(&packed, 99));
        let again = read(&packed).unwrap();
        assert_eq!(again.parts[0].points.len(), 8);
        assert!((volume(&again.parts[0]) - 6.0).abs() < 1e-6);
    }

    #[test]
    fn colours_in_the_two_spare_bytes() {
        let mut packed = write(&Body { parts: vec![cube([1.0; 3])], ..Body::default() });
        let mark = 0x8000_u16 | 31 << 10;
        packed[HEAD + 48..HEAD + 50].copy_from_slice(&mark.to_le_bytes());
        let part = read(&packed).unwrap().parts.remove(0);
        assert_eq!(part.colours[part.faces[0][0] as usize], [255, 0, 0, 255]);
        assert_eq!(part.colours[part.faces[1][0] as usize], [204, 204, 204, 255]);
    }
}
