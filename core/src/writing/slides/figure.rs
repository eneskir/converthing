//! Charts as the tables they were made of, and diagrams as lists.

use std::collections::{BTreeMap, HashMap};

use super::super::{Align, Block, Field, Item, List, Marker, Piece, Style, Table, Words};
use crate::tables;
use crate::xml::Element;

/// The values of a chart. What each series says stands in a column of its own.
pub fn chart(element: &Element) -> Vec<Block> {
    let chart = element.child("chart").unwrap_or(element);
    let title = chart.child("title").and_then(|title| title.find("rich")).map(plain_text).unwrap_or_default();
    let series: Vec<Series> = chart
        .child("plotArea")
        .into_iter()
        .flat_map(Element::children)
        .filter(|child| child.local().ends_with("Chart"))
        .flat_map(Element::children)
        .filter(|child| child.is("ser"))
        .map(Series::of)
        .collect();
    let mut out = Vec::new();
    // Those with the same names below them share a table.
    for group in series.chunk_by(|one, other| one.names == other.names) {
        let title = if out.is_empty() { words(&title) } else { Words::new() };
        out.extend(table(group).map(|rows| Block::Table(Table { title, rows, heads: 1 })));
    }
    out
}

/// The texts at the places where a chart has them.
type Points = BTreeMap<usize, String>;

struct Series {
    name: String,
    names: Points,
    values: Points,
    sizes: Points,
}

impl Series {
    fn of(element: &Element) -> Self {
        let points = |name: &str| element.child(name).map(points).unwrap_or_default();
        let or = |one: Points, other: &str| if one.is_empty() { points(other) } else { one };
        let name = element.child("tx").map(|name| self::points(name).into_values().collect::<Vec<_>>().join(" "));
        Self {
            name: name.unwrap_or_default(),
            names: or(points("cat"), "xVal"),
            values: or(points("val"), "yVal"),
            sizes: points("bubbleSize"),
        }
    }
}

fn points(element: &Element) -> Points {
    /// More than a chart can show.
    const MOST: usize = 100_000;
    fn collect(element: &Element, code: &str, out: &mut Points) {
        let code = element.child("formatCode").map(Element::text).unwrap_or_else(|| code.to_owned());
        for child in element.children() {
            let at = child.get("idx").and_then(|at| at.parse().ok()).filter(|&at| at < MOST);
            match (child.local(), at) {
                ("pt", Some(at)) => {
                    let value = child.child("v").map(Element::text).unwrap_or_default();
                    let code = child.get("formatCode").unwrap_or(&code);
                    let shown = if code.is_empty() { value } else { tables::plainly(&value, code) };
                    // Names in several rows go from the innermost to the outermost.
                    out.entry(at)
                        .and_modify(|inner| *inner = format!("{shown} {inner}").trim().to_owned())
                        .or_insert_with(|| shown.trim().to_owned());
                }
                ("v", _) => {
                    out.insert(0, child.text());
                }
                ("pt" | "f" | "formatCode" | "ptCount" | "extLst", _) => {}
                _ => collect(child, &code, out),
            }
        }
    }
    let mut out = Points::new();
    collect(element, "", &mut out);
    out
}

fn table(group: &[Series]) -> Option<Vec<Vec<Field>>> {
    let first = group.first()?;
    let columns: Vec<(&str, &Points)> = group
        .iter()
        .flat_map(|series| {
            let sizes = (!series.sizes.is_empty()).then_some(("", &series.sizes));
            std::iter::once((series.name.as_str(), &series.values)).chain(sizes)
        })
        .collect();
    let count =
        columns.iter().map(|(_, points)| *points).chain([&first.names]).filter_map(|points| points.keys().last()).max()? + 1;
    let field = |text: &str, align: Align| Field { blocks: paragraph(text), align, ..Field::default() };
    let is_named = !first.names.is_empty();
    let row = |name: &str, texts: &mut dyn Iterator<Item = &str>| -> Vec<Field> {
        let name = is_named.then(|| field(name, Align::Usual));
        name.into_iter().chain(texts.map(|text| field(text, Align::Right))).collect()
    };
    let text = |points: &'_ Points, at: usize| points.get(&at).cloned().unwrap_or_default();
    let mut rows = vec![row("", &mut columns.iter().map(|(name, _)| *name))];
    for at in 0..count {
        let texts: Vec<String> = columns.iter().map(|(_, points)| text(points, at)).collect();
        rows.push(row(&text(&first.names, at), &mut texts.iter().map(String::as_str)));
    }
    Some(rows)
}

fn words(text: &str) -> Words {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() { Words::new() } else { vec![Piece::text(text, Style::default())] }
}

fn paragraph(text: &str) -> Vec<Block> {
    let words = words(text);
    if words.is_empty() { Vec::new() } else { vec![Block::paragraph(words)] }
}

fn plain_text(element: &Element) -> String {
    element.children().filter(|child| child.is("p")).map(Element::text).collect::<Vec<_>>().join(" ")
}

/// What a diagram says, each part below the one that it belongs to.
pub fn diagram(element: &Element) -> Option<Block> {
    let list = |name: &str| element.child(name).into_iter().flat_map(Element::children);
    let mut points: HashMap<&str, &Element> = list("ptLst").filter_map(|point| Some((point.get("modelId")?, point))).collect();
    let mut below: HashMap<&str, Vec<(u32, &str)>> = HashMap::new();
    for tie in list("cxnLst").filter(|tie| tie.get("type").is_none_or(|kind| kind == "parOf")) {
        if let (Some(from), Some(to)) = (tie.get("srcId"), tie.get("destId")) {
            let place = tie.get("srcOrd").and_then(|place| place.parse().ok()).unwrap_or_default();
            below.entry(from).or_default().push((place, to));
        }
    }
    below.values_mut().for_each(|those| those.sort_by_key(|(place, _)| *place));
    let root = points.values().find(|point| point.get("type") == Some("doc"))?.get("modelId")?;
    items(root, &mut points, &mut below).map(Block::List)
}

/// Takes the points out that were told, so that a ring of them ends.
fn items<'a>(
    root: &'a str,
    points: &mut HashMap<&'a str, &Element>,
    below: &mut HashMap<&'a str, Vec<(u32, &'a str)>>,
) -> Option<List> {
    let mut list = List { marker: Marker::Dot, first: 1, is_tight: true, items: Vec::new() };
    for (_, id) in below.remove(root).unwrap_or_default() {
        let text = points.remove(id).and_then(|point| point.child("t")).map(plain_text).unwrap_or_default();
        let (mut blocks, inner) = (paragraph(&text), items(id, points, below));
        match inner {
            // A part without a word only holds others together.
            Some(inner) if blocks.is_empty() => list.items.extend(inner.items),
            inner => {
                blocks.extend(inner.map(Block::List));
                if !blocks.is_empty() {
                    list.items.push(Item { is_done: None, blocks });
                }
            }
        }
    }
    (!list.items.is_empty()).then_some(list)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Document, markdown};
    use super::*;

    fn shown(blocks: Vec<Block>) -> String {
        markdown::write(&Document { blocks, ..Document::default() }, &|_| String::new()).0
    }

    #[test]
    fn a_chart_is_a_table_of_its_values() {
        let names = "<c:cat><c:strRef><c:f>A</c:f><c:strCache><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>Ocak</c:v></c:pt>\
                     <c:pt idx=\"1\"><c:v>Şubat</c:v></c:pt></c:strCache></c:strRef></c:cat>";
        let text = format!(
            "<c:chartSpace><c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Satış</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea>\
             <c:barChart><c:ser><c:tx><c:strRef><c:strCache><c:pt idx=\"0\"><c:v>Çay</c:v></c:pt></c:strCache></c:strRef></c:tx>{names}\
             <c:val><c:numRef><c:numCache><c:formatCode>General</c:formatCode><c:pt idx=\"0\"><c:v>4.5</c:v></c:pt></c:numCache></c:numRef>\
             </c:val></c:ser></c:barChart><c:lineChart><c:ser>{names}<c:val><c:numLit><c:formatCode>0%</c:formatCode><c:pt idx=\"1\">\
             <c:v>0.25</c:v></c:pt></c:numLit></c:val></c:ser></c:lineChart></c:plotArea></c:chart></c:chartSpace>"
        );
        let blocks = chart(&Element::read(&text).unwrap());
        let Block::Table(table) = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!((blocks.len(), super::super::super::plain(&table.title)), (1, "Satış".to_owned()));
        let text = shown(blocks);
        assert!(text.contains("| Şubat |     |  25% |") || text.contains("| Şubat |     | 25% |"), "{text}");
        assert!(text.contains("| Ocak  | 4.5 |"), "{text}");
    }

    #[test]
    fn a_diagram_is_a_list_and_a_ring_in_it_ends() {
        let point = |id: u32, text: &str| {
            format!("<dgm:pt modelId=\"{id}\"><dgm:t><a:p><a:r><a:t>{text}</a:t></a:r></a:p></dgm:t></dgm:pt>")
        };
        let tie = |from: u32, to: u32, at: u32| format!("<dgm:cxn srcId=\"{from}\" destId=\"{to}\" srcOrd=\"{at}\"/>");
        let text = format!(
            "<dgm:dataModel><dgm:ptLst><dgm:pt modelId=\"0\" type=\"doc\"/>{}{}{}</dgm:ptLst><dgm:cxnLst>{}{}{}{}</dgm:cxnLst></dgm:dataModel>",
            point(1, "bir"),
            point(2, "iki"),
            point(3, "alt"),
            tie(0, 2, 1),
            tie(0, 1, 0),
            tie(1, 3, 0),
            tie(3, 1, 0),
        );
        assert_eq!(shown(vec![diagram(&Element::read(&text).unwrap()).unwrap()]), "- bir\n  - alt\n- iki\n");
    }
}
