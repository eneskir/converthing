//! Tables of LibreOffice and its relatives (OpenDocument 1.3), without a program of Office.

mod format;
mod names;
mod read;
mod write;

pub use names::restore;
pub use read::{read, refuse_locked};
pub use write::write;

/// What our own files say of themselves, and the name of the note in them that is for the way back.
const OURS: &str = "Converthing";

/// The moment that a text such as `2024-03-05T14:30:00` means, counted as Excel does.
fn moment_of(text: &str) -> Option<f64> {
    use super::look::number_of;
    /// Before 1 March 1900 Excel counts a day less, as if there had been one more in that February.
    const FIRST: i64 = 61;
    let (date, time) = text.split_once('T').unwrap_or((text, "00:00:00"));
    let mut parts = date.splitn(3, '-').map(|part| part.parse::<u32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let day = number_of(i64::from(year), month, day)?;
    let day = if day < FIRST { day - 1 } else { day };
    let mut parts = time.trim_end_matches('Z').splitn(3, ':').map(|part| part.parse::<f64>().ok());
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    let is_clock = (0.0..=24.0).contains(&hours) && [minutes, seconds].iter().all(|part| (0.0..60.0).contains(part));
    (day > 0 && is_clock).then_some(day as f64 + (hours * 3600.0 + minutes * 60.0 + seconds) / 86_400.0)
}

/// A time such as `PT13H45M00S` in days.
fn days_of(text: &str) -> Option<f64> {
    let (mut seconds, mut digits) = (0.0, String::new());
    for sign in text.strip_prefix("PT")?.chars() {
        let factor = match sign {
            'H' => 3600.0,
            'M' => 60.0,
            'S' => 1.0,
            _ => {
                digits.push(if sign == ',' { '.' } else { sign });
                continue;
            }
        };
        seconds += digits.parse::<f64>().ok().filter(|value| value.is_finite())? * factor;
        digits.clear();
    }
    Some(seconds / 86_400.0)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::super::paint::Paint;
    use super::super::{Area, Book, Case, Cell, Sheet, Source, csv, flat};
    use super::*;
    use crate::kind::Kind;
    use crate::parts::Parts;
    use crate::writing::Align;

    fn written(book: &Book) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        write(book, "a", &mut out).unwrap();
        out.into_inner()
    }

    fn there_and_back(book: &Book) -> Book {
        read(written(book), &|_| std::ops::ControlFlow::Continue(())).unwrap()
    }

    #[test]
    fn moments_and_times_keep_every_part_of_a_second() {
        assert_eq!(
            [moment_of("2024-03-05"), moment_of("1900-01-01"), moment_of("1900-02-28")],
            [Some(45356.0), Some(1.0), Some(59.0)]
        );
        assert_eq!(
            [moment_of("1899-12-30"), moment_of("2023-02-29"), moment_of("5"), moment_of("2024-03-05T25:00:00")],
            [None; 4]
        );
        assert_eq!(moment_of("2024-03-05T14:30:00"), Some(45356.0 + 52200.0 / 86400.0));
        assert_eq!([days_of("PT36H00M00S"), days_of("PT0H0M2.5S"), days_of("x")], [Some(1.5), Some(2.5 / 86400.0), None]);
    }

    /// A book with everything a sheet can have.
    fn full() -> Book {
        let mut book = Book::new(Source::Counted);
        book.is_painted = true;
        let [money, percent, day, clock, long, power, code] =
            ["[$₺-41F]#,##0.00;[Red]-[$₺-41F]#,##0.00", "0.0%", "dd.mm.yyyy", "hh:mm", "[h]:mm:ss", "0.0e+0", "00000"]
                .map(|code| book.look(code));
        let bold = book.painted(Paint { is_bold: true, ground: Some([255, 230, 153]), side: Align::Middle, ..Paint::default() });
        let red = book.painted(Paint { is_italic: true, is_struck: true, ink: Some([192, 0, 0]), ..Paint::default() });
        let text = |text: &str| Cell::Text(text.into());
        let rows = vec![
            vec![text("Ad"), text("Tutar"), text("Oran"), text("Gün")],
            vec![
                text("Işık & <b>"),
                Cell::Number("1234.5".into(), money),
                Cell::Number("0.125".into(), percent),
                Cell::Moment(45356.0, day),
            ],
            vec![
                text("iki\nsatır  ve\tara "),
                Cell::Number("-7".into(), money),
                Cell::Empty,
                Cell::Moment(45356.604166666664, day),
            ],
            vec![],
            vec![Cell::Empty, Cell::Truth(true, Case::Large), Cell::Moment(0.5, clock), Cell::Moment(45356.5, clock)],
            vec![
                text(" 00420"),
                Cell::Number("420".into(), code),
                Cell::Moment(1.5, long),
                Cell::Number("0.00015".into(), power),
            ],
            vec![
                text("123"),
                Cell::Number("1e300".into(), book.look("")),
                Cell::Moment(1.0, day),
                Cell::Moment(45356.123456789, day),
            ],
            vec![
                text(""),
                Cell::Empty,
                Cell::Number("0.30000000000000004".into(), book.look("")),
                Cell::Truth(false, Case::Large),
            ],
        ];
        let mut first =
            Sheet { name: "Satış".into(), rows, has_header: true, widths: vec![100.0, 60.0, 0.0, 80.0], ..Sheet::default() };
        for column in 0..4 {
            first.set_paint(0, column, bold);
        }
        first.set_paint(2, 1, red);
        first.set_paint(3, 2, bold);
        first.joined = vec![Area { top: 1, left: 2, bottom: 2, right: 2 }, Area { top: 6, left: 1, bottom: 8, right: 1 }];
        first.links.insert((1, 0), "https://example.com/?a=1&b=2".into());
        let second =
            Sheet {
                name: "a/b".into(), rows: vec![vec![text("שלום"), text("עולם")]], is_hidden: true, ..Sheet::default()
            };
        book.sheets = vec![first, second, Sheet { name: "leer".into(), ..Sheet::default() }];
        book
    }

    #[test]
    fn a_book_comes_back_as_it_was() {
        let book = full();
        let back = there_and_back(&book);
        assert_eq!(back.sheets.len(), 3);
        for (one, other) in book.sheets.iter().zip(&back.sheets) {
            for (row, (cells, others)) in one.rows.iter().zip(&other.rows).enumerate() {
                for column in 0..one.width() {
                    let place = format!("{} {row} {column}", one.name);
                    let [cell, same] = [cells, others].map(|cells| cells.get(column).unwrap_or(&Cell::Empty));
                    let code = |book: &Book, cell: &Cell| match cell {
                        Cell::Number(_, look) | Cell::Moment(_, look) => book.code(*look).to_owned(),
                        _ => String::new(),
                    };
                    let plain = |cell: &Cell| match cell {
                        Cell::Number(digits, _) => format!("number {digits}"),
                        Cell::Moment(value, _) => format!("moment {value}"),
                        cell => format!("{cell:?}"),
                    };
                    assert_eq!(plain(cell), plain(same), "{place}");
                    assert_eq!(code(&book, cell), code(&back, same), "{place}");
                    assert_eq!(book.paint_of(one, row, column), back.paint_of(other, row, column), "{place}");
                }
            }
            assert_eq!((one.rows.len(), &one.joined, &one.links), (other.rows.len(), &other.joined, &other.links));
            assert_eq!((one.is_hidden, one.has_header), (other.is_hidden, other.has_header));
        }
        assert_eq!([&back.sheets[0].name, &back.sheets[1].name], ["Satış", "a b"]);
        let widths = &back.sheets[0].widths;
        assert!((widths[0] - 100.0).abs() < 0.01 && widths[2] > 20.0 && (widths[3] - 80.0).abs() < 0.01, "{widths:?}");
    }

    #[test]
    fn plain_and_nested_files_come_back_byte_by_byte() {
        for text in [
            "Ad;Fiyat;Tarih\r\nElma;1.234,50;05.03.2024\r\nArmut;7,00;31.12.2023\r\n",
            "id,value,ok\n1,0.30000000000000004,True\n2,1.5e-05,False\n",
            "code,name\n\"123\",x\n\"124\",\"\"\n\"125\",\" y \"\n",
            "a,b\n\"one\ntwo\",\"true\"\n x ,true\n",
            "Işık,Şişli\n",
        ] {
            let book = csv::read(text.as_bytes(), false).unwrap();
            let back = there_and_back(&book);
            assert_eq!(back.dialect, book.dialect);
            let [one, other] = [&book, &back].map(|book| csv::write(book, &book.sheets[0], &book.dialect.unwrap()));
            assert_eq!(String::from_utf8(other).unwrap(), String::from_utf8(one).unwrap());
        }
        let json =
            r#"{"users": [{"name": "Işık", "age": 41, "is": true}, {"name": "x", "age": 1.50, "is": false}], "version": "1.0"}"#;
        let book = flat::read_book(json.as_bytes(), Kind::Json).unwrap();
        let back = there_and_back(&book);
        assert_eq!(flat::data_of(&back), flat::data_of(&book));
    }

    #[test]
    fn the_parts_are_those_that_the_standard_asks_for() {
        let bytes = written(&full());
        assert_eq!(&bytes[30..38], b"mimetype");
        assert_eq!(&bytes[38..84], b"application/vnd.oasis.opendocument.spreadsheet");
        let parts = Parts::open(bytes).unwrap();
        for name in ["content.xml", "styles.xml", "meta.xml", "settings.xml", "META-INF/manifest.xml"] {
            parts.element(name).unwrap();
        }
        let content = parts.text("content.xml").unwrap();
        for piece in [
            "office:value-type=\"currency\" office:currency=\"TRY\" office:value=\"1234.5\"",
            "office:value-type=\"percentage\" office:value=\"0.125\"",
            "office:value-type=\"date\" office:date-value=\"2024-03-05\"",
            "office:value-type=\"time\" office:time-value=\"PT12H00M00S\"",
            "office:value-type=\"time\" office:time-value=\"PT36H00M00S\"",
            "<text:p>satır <text:s text:c=\"1\"/>ve<text:tab/>ara<text:s text:c=\"1\"/></text:p>",
        ] {
            assert!(content.contains(piece), "{piece}\n{content}");
        }
    }

    #[test]
    fn areas_that_lie_over_others_do_no_harm() {
        let mut book = Book::new(Source::Counted);
        let area = |top, left, bottom, right| Area { top, left, bottom, right };
        let joined = vec![area(0, 0, 2, 1), area(1, 1, 1, 3), area(1, 2, 9_999, 2), area(0, 3, 0, 16_383), area(2, 0, 2, 0)];
        let rows = (0..3).map(|_| vec![Cell::Text("x".into()); 3]).collect();
        book.sheets = vec![Sheet { rows, joined, ..Sheet::default() }];
        let back = there_and_back(&book);
        assert_eq!(back.sheets[0].joined, [area(0, 0, 2, 1), area(0, 3, 0, 16_383), area(1, 2, 9_999, 2)]);
    }
}
