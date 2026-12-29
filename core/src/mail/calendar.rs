//! Calendars (ICS): as a list, as something to read, and made of a list.

use super::cards::{Card, Line, folded, marked, plain};
use super::moment::{Moment, length};
use super::{List, Value, told_line};
use crate::writing::{Block, Document, Style};

/// The names of the columns are those by which Google and Outlook take a list as a calendar; the others follow.
const COLUMNS: [&str; 20] = [
    "Subject",
    "Start Date",
    "Start Time",
    "End Date",
    "End Time",
    "All Day Event",
    "Description",
    "Location",
    "Categories",
    "Repeats",
    "Not On",
    "Reminder",
    "Status",
    "Private",
    "Organizer",
    "Attendees",
    "URL",
    "Time Zone",
    "Done",
    "UID",
];

/// The same in other words: of other programs and languages, in small letters.
const OTHERS: [(&str, &[&str]); 11] = [
    (
        "Subject",
        &[
            "title",
            "summary",
            "event",
            "event name",
            "name",
            "konu",
            "başlık",
            "etkinlik",
            "betreff",
            "titel",
            "asunto",
            "título",
            "titulo",
            "objet",
            "titre",
            "assunto",
            "主题",
            "标题",
        ],
    ),
    (
        "Start Date",
        &[
            "start",
            "date",
            "day",
            "begins",
            "starts",
            "start_date",
            "startdate",
            "başlangıç tarihi",
            "başlangıç",
            "tarih",
            "gün",
            "beginnt am",
            "startdatum",
            "beginn",
            "datum",
            "fecha de comienzo",
            "fecha de inicio",
            "fecha",
            "inicio",
            "date de début",
            "début",
            "data de início",
            "data",
            "início",
            "开始日期",
            "日期",
        ],
    ),
    (
        "Start Time",
        &[
            "time",
            "başlangıç saati",
            "saat",
            "beginnt um",
            "startzeit",
            "uhrzeit",
            "hora de comienzo",
            "hora de inicio",
            "hora",
            "heure de début",
            "heure",
            "hora de início",
            "开始时间",
            "时间",
        ],
    ),
    (
        "End Date",
        &[
            "end",
            "ends",
            "end_date",
            "enddate",
            "due",
            "due date",
            "bitiş tarihi",
            "bitiş",
            "endet am",
            "enddatum",
            "ende",
            "fecha de finalización",
            "fecha de fin",
            "fin",
            "date de fin",
            "data de término",
            "data de fim",
            "fim",
            "结束日期",
        ],
    ),
    (
        "End Time",
        &[
            "bitiş saati",
            "endet um",
            "endzeit",
            "hora de finalización",
            "hora de fin",
            "heure de fin",
            "hora de término",
            "hora de fim",
            "结束时间",
        ],
    ),
    (
        "All Day Event",
        &[
            "all day",
            "all-day",
            "allday",
            "tüm gün",
            "tüm gün olay",
            "ganztägiges ereignis",
            "ganztägig",
            "todo el día",
            "journée entière",
            "dia inteiro",
            "o dia todo",
            "全天事件",
            "全天",
        ],
    ),
    (
        "Description",
        &[
            "notes",
            "note",
            "details",
            "açıklama",
            "not",
            "notlar",
            "beschreibung",
            "notizen",
            "descripción",
            "notas",
            "description",
            "descrição",
            "描述",
            "说明",
        ],
    ),
    ("Location", &["place", "where", "yer", "konum", "ort", "lugar", "ubicación", "emplacement", "lieu", "local", "地点"]),
    (
        "Categories",
        &[
            "category",
            "tags",
            "labels",
            "kategoriler",
            "kategori",
            "kategorien",
            "categorías",
            "catégories",
            "categorias",
            "类别",
        ],
    ),
    ("Repeats", &["rrule", "recurrence"]),
    ("Time Zone", &["timezone", "tz", "saat dilimi", "zeitzone", "zona horaria", "fuseau horaire", "fuso horário", "时区"]),
];

struct Event {
    subject: String,
    start: Option<Moment>,
    end: Option<Moment>,
    zone: String,
    values: Vec<(&'static str, String)>,
    is_task: bool,
}

/// The time that a line tells, on the clocks of its place; that of Greenwich on those of this computer.
fn moment(line: &Line) -> Option<(Moment, String)> {
    let (moment, is_greenwich) = Moment::of_packed(&line.value)?;
    if is_greenwich {
        return Some(moment.there(None).unwrap_or((moment, "UTC".to_owned())));
    }
    Some((moment, line.get("TZID").unwrap_or_default().trim_start_matches('/').to_owned()))
}

fn person(line: &Line) -> String {
    let address = line.value.trim();
    let address = address.get(7..).filter(|_| address[..7].eq_ignore_ascii_case("mailto:")).unwrap_or(address);
    match line.get("CN").map(str::trim).filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case(address)) {
        Some(name) => format!("{name} <{address}>"),
        None => address.to_owned(),
    }
}

impl Event {
    fn of(card: &Card) -> Self {
        let is_task = card.name == "VTODO";
        let start = card.line("DTSTART").and_then(moment);
        let end = card.line(if is_task { "DUE" } else { "DTEND" }).and_then(moment);
        let end = end.map(|(end, _)| end).or_else(|| {
            let (start, _) = start.as_ref()?;
            let long = length(card.line("DURATION")?.value.trim())?;
            Some(start.plus(long))
        });
        // Of whole days the file names the one after the last.
        let end = end.map(|end| {
            if end.is_day && !is_task && start.as_ref().is_some_and(|(start, _)| *start < end) { end.plus(-86_400) } else { end }
        });
        let joined = |name: &str, of: &dyn Fn(&Line) -> String| card.all(name).map(of).collect::<Vec<_>>().join(", ");
        let reminders = card.inside.iter().filter(|inner| inner.name == "VALARM").filter_map(|alarm| alarm.line("TRIGGER"));
        let reminders = reminders.map(|line| line.value.trim().to_owned()).collect::<Vec<_>>().join(", ");
        let is_private = matches!(card.text("CLASS").to_uppercase().as_str(), "PRIVATE" | "CONFIDENTIAL");
        Self {
            subject: card.text("SUMMARY"),
            zone: start.as_ref().map(|(start, zone)| if start.is_day { String::new() } else { zone.clone() }).unwrap_or_default(),
            start: start.map(|(start, _)| start),
            end,
            values: vec![
                ("Description", card.text("DESCRIPTION")),
                ("Location", card.text("LOCATION")),
                ("Categories", joined("CATEGORIES", &Line::text)),
                ("Repeats", card.line("RRULE").map(|line| line.value.trim().to_owned()).unwrap_or_default()),
                ("Not On", joined("EXDATE", &|line| line.value.trim().to_owned())),
                ("Reminder", reminders),
                ("Status", card.text("STATUS")),
                ("Private", if is_private { "TRUE".to_owned() } else { String::new() }),
                ("Organizer", joined("ORGANIZER", &person)),
                ("Attendees", joined("ATTENDEE", &person)),
                ("URL", card.text("URL")),
                ("Done", card.line("COMPLETED").and_then(moment).map(|(done, _)| done.iso()).unwrap_or_default()),
                ("UID", card.text("UID")),
            ],
            is_task,
        }
    }

    fn get(&self, name: &str) -> &str {
        self.values.iter().find(|(known, _)| *known == name).map_or("", |(_, value)| value)
    }

    fn value(&self, column: &str) -> Value {
        let day = |moment: Option<Moment>| moment.map_or(Value::Nothing, |moment| Value::Day(moment.day().in_sheets()));
        let time = |moment: Option<Moment>| {
            moment
                .filter(|moment| !moment.is_day)
                .map_or(Value::Nothing, |moment| Value::Time(moment.seconds_of_day() as f64 / 86_400.0))
        };
        match column {
            "Subject" => Value::words(&self.subject),
            "Start Date" => day(self.start),
            "Start Time" => time(self.start),
            "End Date" => day(self.end.or(self.start)),
            "End Time" => time(self.end),
            "All Day Event" => {
                self.start.map_or(Value::Nothing, |start| Value::words(if start.is_day { "TRUE" } else { "FALSE" }))
            }
            "Time Zone" => Value::words(&self.zone),
            name => Value::words(self.get(name)),
        }
    }
}

fn events(cards: &[Card]) -> Vec<Event> {
    let inner = cards.iter().filter(|card| card.name == "VCALENDAR").flat_map(|card| &card.inside);
    let mut out: Vec<Event> =
        inner.filter(|card| matches!(card.name.as_str(), "VEVENT" | "VTODO" | "VJOURNAL")).map(Event::of).collect();
    out.sort_by_key(|event| (event.is_task, event.start.or(event.end).map_or(i64::MAX, |moment| moment.seconds)));
    out
}

/// A list for the events, and one for what is to be done.
pub fn lists(cards: &[Card]) -> Vec<List> {
    let events = events(cards);
    let list = |name: &str, is_task: bool| {
        let own: Vec<&Event> = events.iter().filter(|event| event.is_task == is_task).collect();
        let rows: Vec<Vec<Value>> = own.iter().map(|event| COLUMNS.iter().map(|column| event.value(column)).collect()).collect();
        List::of_used(name, &COLUMNS, 6, rows)
    };
    [list("Events", false), list("Tasks", true)].into_iter().filter(|list| !list.rows.is_empty()).collect()
}

/// How often an event is, in words.
fn often(rule: &str) -> String {
    const NAMES: [(&str, &str); 7] = [
        ("MO", "Monday"),
        ("TU", "Tuesday"),
        ("WE", "Wednesday"),
        ("TH", "Thursday"),
        ("FR", "Friday"),
        ("SA", "Saturday"),
        ("SU", "Sunday"),
    ];
    let parts: Vec<(&str, &str)> = rule.split(';').filter_map(|part| part.split_once('=')).collect();
    let get = |name: &str| parts.iter().find(|(known, _)| *known == name).map(|(_, value)| *value);
    let unit = match get("FREQ") {
        Some("DAILY") => "day",
        Some("WEEKLY") => "week",
        Some("MONTHLY") => "month",
        Some("YEARLY") => "year",
        _ => return rule.to_owned(),
    };
    // Whatever these words do not tell is told as it is.
    if parts.iter().any(|(name, _)| !matches!(*name, "FREQ" | "INTERVAL" | "BYDAY" | "UNTIL" | "COUNT" | "WKST")) {
        return rule.to_owned();
    }
    let mut out = match get("INTERVAL").filter(|&count| count != "1") {
        Some(count) => format!("every {count} {unit}s"),
        None => format!("every {unit}"),
    };
    if let Some(days) = get("BYDAY") {
        let names: Option<Vec<&str>> =
            days.split(',').map(|day| NAMES.iter().find(|(short, _)| *short == day).map(|(_, name)| *name)).collect();
        let Some(names) = names else { return rule.to_owned() };
        out += &format!(" on {}", names.join(", "));
    }
    if let Some((until, _)) = get("UNTIL").and_then(Moment::of_packed) {
        out += &format!(" until {}", until.day().iso());
    }
    if let Some(count) = get("COUNT") {
        out += &format!(", {count} times");
    }
    out
}

/// When it is, as people say it.
fn when(event: &Event) -> String {
    let Some(start) = event.start else { return String::new() };
    let zone = if event.zone.is_empty() { String::new() } else { format!(" ({})", event.zone) };
    match event.end.filter(|&end| end != start) {
        None => start.iso() + &zone,
        Some(end) if end.day() == start.day() && !end.is_day => format!("{} – {}{zone}", start.iso(), end.clock()),
        Some(end) => format!("{} – {}{zone}", start.iso(), end.iso()),
    }
}

pub fn document(cards: &[Card]) -> Document {
    let title = cards.iter().map(|card| card.text("X-WR-CALNAME")).find(|name| !name.is_empty()).unwrap_or_default();
    let mut document = Document { title: title.clone(), ..Document::default() };
    let heading = |level: u8, text: &str| Block::Heading {
        level,
        words: vec![crate::writing::Piece::text(text, Style::default())],
        align: Default::default(),
    };
    if !title.is_empty() {
        document.blocks.push(heading(1, &title));
    }
    for event in events(cards) {
        document.blocks.push(heading(2, if event.subject.is_empty() { "Event" } else { &event.subject }));
        let due = event.end.filter(|_| event.is_task).map(Moment::iso).unwrap_or_default();
        let lines = [
            ("When", if event.is_task { String::new() } else { when(&event) }),
            ("Due", due),
            ("Done", event.get("Done").to_owned()),
            ("Repeats", Some(event.get("Repeats")).filter(|rule| !rule.is_empty()).map(often).unwrap_or_default()),
            ("Where", event.get("Location").to_owned()),
            ("Organizer", event.get("Organizer").to_owned()),
            ("Attendees", event.get("Attendees").to_owned()),
            ("Address", event.get("URL").to_owned()),
        ];
        document.blocks.extend(told_line(&lines));
        document.blocks.extend(super::plain_blocks(event.get("Description")));
    }
    document
}

/// Which column of a list is meant by each of its names.
pub fn columns_of(names: &[String]) -> Option<Vec<Option<&'static str>>> {
    let found = super::known_columns(names, &COLUMNS, &OTHERS);
    (found.contains(&Some("Subject")) && (found.contains(&Some("Start Date")) || found.contains(&Some("End Date"))))
        .then_some(found)
}

/// A calendar of a list whose columns have these names.
pub fn write(names: &[Option<&'static str>], rows: &[Vec<Value>]) -> String {
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Converthing//EN\r\nCALSCALE:GREGORIAN\r\n");
    for (number, row) in rows.iter().enumerate() {
        let get = |name: &str| {
            names.iter().position(|known| *known == Some(name)).and_then(|at| row.get(at)).unwrap_or(&Value::Nothing)
        };
        let text = |name: &str| get(name).text();
        let is_all_day = matches!(
            text("All Day Event").to_lowercase().as_str(),
            "true"
                | "yes"
                | "1"
                | "x"
                | "doğru"
                | "evet"
                | "wahr"
                | "ja"
                | "verdadero"
                | "sí"
                | "vrai"
                | "oui"
                | "verdadeiro"
                | "sim"
                | "是"
        );
        let time = |day: &str, clock: &str| {
            let moment = get(day).moment()?;
            Some(if is_all_day { moment.day() } else { get(clock).seconds_of_day().map_or(moment, |time| moment.at(time)) })
        };
        let start = time("Start Date", "Start Time");
        let end = time("End Date", "End Time")
            .or_else(|| start.filter(|start| !start.is_day)?.day().at(get("End Time").seconds_of_day()?).into());
        let (Some(first), subject) = (start.or(end), text("Subject")) else { continue };
        let is_task = start.is_none() || !text("Done").is_empty();
        let zone = text("Time Zone");
        let rule = text("Repeats");
        // What comes again stays at the same time on the clocks of its place, whatever happens to the clocks.
        let told = |name: &str, moment: Moment| match () {
            () if moment.is_day => format!("{name};VALUE=DATE:{}", moment.packed()),
            () if zone.is_empty() => format!("{name}:{}", moment.packed()),
            () => match moment.at_greenwich(&zone).filter(|_| rule.is_empty()) {
                Some(moment) => format!("{name}:{}Z", moment.packed()),
                None => format!("{name};TZID={zone}:{}", moment.packed()),
            },
        };
        let kind = if is_task { "VTODO" } else { "VEVENT" };
        let mut lines = vec![format!("BEGIN:{kind}")];
        let own = text("UID");
        lines
            .push(format!("UID:{}", if own.is_empty() { format!("{}-{}@converthing", first.packed(), number + 1) } else { own }));
        lines.push(format!("DTSTAMP:{}Z", if first.is_day { first.at(0) } else { first }.packed()));
        lines.extend(start.map(|start| told("DTSTART", start)));
        if is_task {
            lines.extend(end.map(|end| told("DUE", end)));
        } else if first.is_day {
            lines.push(told("DTEND", end.unwrap_or(first).day().max(first).plus(86_400)));
        } else {
            lines.extend(end.filter(|&end| end > first && !end.is_day).map(|end| told("DTEND", end)));
        }
        lines.push(format!("SUMMARY:{}", marked(&subject)));
        for (column, name) in [("Description", "DESCRIPTION"), ("Location", "LOCATION"), ("URL", "URL")] {
            let value = text(column);
            if !value.is_empty() {
                lines.push(format!("{name}:{}", if name == "URL" { value } else { marked(&value) }));
            }
        }
        let categories: Vec<String> =
            text("Categories").split([',', ';']).map(|one| marked(one.trim())).filter(|one| !one.is_empty()).collect();
        if !categories.is_empty() {
            lines.push(format!("CATEGORIES:{}", categories.join(",")));
        }
        if rule.starts_with("FREQ=") {
            lines.push(format!("RRULE:{rule}"));
        }
        for day in text("Not On")
            .split(", ")
            .filter_map(|day| Moment::of_packed(day).map(|(moment, is_greenwich)| (moment, is_greenwich, day.to_owned())))
        {
            let (moment, is_greenwich, packed) = day;
            lines.push(match () {
                () if moment.is_day => format!("EXDATE;VALUE=DATE:{packed}"),
                () if is_greenwich || zone.is_empty() => format!("EXDATE:{packed}"),
                () => format!("EXDATE;TZID={zone}:{packed}"),
            });
        }
        let status = text("Status").to_uppercase();
        if matches!(status.as_str(), "CONFIRMED" | "TENTATIVE" | "CANCELLED" | "NEEDS-ACTION" | "COMPLETED" | "IN-PROCESS") {
            lines.push(format!("STATUS:{status}"));
        }
        if matches!(text("Private").to_lowercase().as_str(), "true" | "yes" | "1") {
            lines.push("CLASS:PRIVATE".to_owned());
        }
        lines.extend(people(&text("Organizer")).into_iter().take(1).map(|person| format!("ORGANIZER{person}")));
        lines.extend(people(&text("Attendees")).into_iter().map(|person| format!("ATTENDEE{person}")));
        for reminder in text("Reminder").split(", ").filter(|reminder| length(reminder).is_some()) {
            lines.extend([
                "BEGIN:VALARM".into(),
                "ACTION:DISPLAY".into(),
                format!("DESCRIPTION:{}", marked(&subject)),
                format!("TRIGGER:{reminder}"),
                "END:VALARM".into(),
            ]);
        }
        lines.push(format!("END:{kind}"));
        lines.iter().for_each(|line| out += &folded(line));
    }
    out + "END:VCALENDAR\r\n"
}

/// `Name <address>, …` as the ends of lines.
fn people(text: &str) -> Vec<String> {
    let one = |person: &str| match person.trim().strip_suffix('>').and_then(|person| person.rsplit_once('<')) {
        Some((name, address)) => (name.trim().replace('"', "'"), address.trim().to_owned()),
        None => (String::new(), person.trim().to_owned()),
    };
    text.split(", ")
        .map(one)
        .filter(|(_, address)| address.contains('@'))
        .map(
            |(name, address)| {
                if name.is_empty() { format!(":mailto:{address}") } else { format!(";CN=\"{}\":mailto:{address}", plain(&name)) }
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::cards;
    use super::*;

    const TEXT: &str = "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Work\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Paris:20260705T140000\r\n\
        DURATION:PT90M\r\nSUMMARY:Tea\\, cake\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20261231\r\nATTENDEE;CN=A B:mailto:a@example.com\r\n\
        BEGIN:VALARM\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20260101\r\nDTEND;VALUE=DATE:20260103\r\n\
        UID:b\r\nSUMMARY:Trip\r\nEND:VEVENT\r\nBEGIN:VTODO\r\nSUMMARY:Pay\r\nDUE;VALUE=DATE:20260201\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

    #[test]
    fn a_calendar_goes_into_a_list_and_back() {
        let first = lists(&cards::read(TEXT));
        assert_eq!(
            first.iter().map(|list| (list.name.as_str(), list.rows.len())).collect::<Vec<_>>(),
            [("Events", 2), ("Tasks", 1)]
        );
        assert_eq!(first[0].rows[0][3].moment().unwrap().iso(), "2026-01-02");
        let names = columns_of(&first[0].columns).unwrap();
        let written = write(&names, &first[0].rows);
        assert!(
            written.contains("DTSTART;TZID=Europe/Paris:20260705T140000\r\nDTEND;TZID=Europe/Paris:20260705T153000\r\n"),
            "{written}"
        );
        assert!(written.contains("DTEND;VALUE=DATE:20260103\r\n") && written.contains("TRIGGER:-PT15M\r\n"), "{written}");
        assert_eq!(lists(&cards::read(&written))[0], first[0]);
    }

    #[test]
    fn a_calendar_can_be_read() {
        let document = document(&cards::read(TEXT));
        let text = crate::writing::in_markdown(&document);
        assert!(text.contains("## Tea, cake\n\n**When:** 2026-07-05 14:00 – 15:30 (Europe/Paris)"), "{text}");
        assert!(text.contains("**Repeats:** every week on Monday, Wednesday until 2026-12-31"), "{text}");
        assert!(text.contains("**When:** 2026-01-01 – 2026-01-02"), "{text}");
    }

    #[test]
    fn a_list_without_days_is_no_calendar() {
        assert!(columns_of(&["Name".into(), "Price".into()]).is_none());
        assert_eq!(columns_of(&["Etkinlik".into(), "Tarih".into()]), Some(vec![Some("Subject"), Some("Start Date")]));
    }
}
