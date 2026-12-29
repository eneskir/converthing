//! Days and times in letters and calendars, and the clocks of other places.

use windows::Foundation::DateTime;
use windows::Globalization::Calendar;
use windows::core::HSTRING;

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// From the first day that Windows counts, 1 January 1601, to 1 January 1970.
const TO_1970: i64 = 134_774;
/// From the day before the first one that spreadsheets count, 30 December 1899, to 1 January 1970.
const OF_SHEETS: i64 = 25_569;
const TICKS: i64 = 10_000_000;
const DAY: i64 = 86_400;

/// A time on a clock, or a whole day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment {
    /// Since the beginning of 1970 on that clock.
    pub seconds: i64,
    pub is_day: bool,
}

/// Days since the beginning of 1970, by the rules of our calendar for all times.
fn days_of(year: i64, month: i64, day: i64) -> i64 {
    let year = if month < 3 { year - 1 } else { year };
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let era = year.div_euclid(400);
    let in_era = year.rem_euclid(400);
    era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + of_year - 719_468
}

/// Year, month and day.
fn date_of(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let in_era = days.rem_euclid(146_097);
    let years = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
    let of_year = in_era - (365 * years + years / 4 - years / 100);
    let shifted = (5 * of_year + 2) / 153;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    (era * 400 + years + i64::from(month < 3), month, of_year - (153 * shifted + 2) / 5 + 1)
}

impl Moment {
    fn new((year, month, day): (i64, i64, i64), time: Option<(i64, i64, i64)>) -> Option<Self> {
        let is_date = (1..=9999).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
        let (hour, minute, second) = time.unwrap_or_default();
        let is_time = (0..=24).contains(&hour) && (0..60).contains(&minute) && (0..=60).contains(&second);
        let days = days_of(year, month, day);
        let is_real = is_date && date_of(days) == (year, month, day);
        (is_real && is_time).then_some(Self { seconds: days * DAY + hour * 3600 + minute * 60 + second, is_day: time.is_none() })
    }

    /// Windows counts tenths of a millionth of a second since 1601.
    pub fn of_windows(ticks: u64) -> Option<Self> {
        let seconds = i64::try_from(ticks).ok()? / TICKS - TO_1970 * DAY;
        (ticks > 0 && date_of(seconds.div_euclid(DAY)).0 < 10_000).then_some(Self { seconds, is_day: false })
    }

    /// As spreadsheets count: days since the end of 1899.
    pub fn in_sheets(self) -> f64 {
        (self.seconds + OF_SHEETS * DAY) as f64 / DAY as f64
    }

    pub fn of_sheets(days: f64) -> Option<Self> {
        let seconds = (days * DAY as f64).round() as i64 - OF_SHEETS * DAY;
        (days.is_finite() && days.abs() < 3e6).then_some(Self { seconds, is_day: seconds.rem_euclid(DAY) == 0 })
    }

    pub fn plus(self, seconds: i64) -> Self {
        Self { seconds: self.seconds.saturating_add(seconds), ..self }
    }

    pub fn day(self) -> Self {
        Self { seconds: self.seconds.div_euclid(DAY) * DAY, is_day: true }
    }

    pub fn at(self, seconds_of_day: i64) -> Self {
        Self { seconds: self.day().seconds + seconds_of_day, is_day: false }
    }

    pub fn seconds_of_day(self) -> i64 {
        self.seconds.rem_euclid(DAY)
    }

    /// `2026-03-05`, and the time where there is one.
    pub fn iso(self) -> String {
        let (year, month, day) = date_of(self.seconds.div_euclid(DAY));
        let time = if self.is_day { String::new() } else { format!(" {}", self.clock()) };
        format!("{year:04}-{month:02}-{day:02}{time}")
    }

    /// `14:03`, with the seconds where there are some.
    pub fn clock(self) -> String {
        let second = self.seconds_of_day();
        let end = if second % 60 == 0 { String::new() } else { format!(":{:02}", second % 60) };
        format!("{:02}:{:02}{end}", second / 3600, second / 60 % 60)
    }

    /// As calendars write it: `20260305T140300`.
    pub fn packed(self) -> String {
        let (year, month, day) = date_of(self.seconds.div_euclid(DAY));
        let second = self.seconds_of_day();
        let time =
            if self.is_day { String::new() } else { format!("T{:02}{:02}{:02}", second / 3600, second / 60 % 60, second % 60) };
        format!("{year:04}{month:02}{day:02}{time}")
    }

    /// As calendars write it, and whether it is the time of Greenwich.
    pub fn of_packed(text: &str) -> Option<(Self, bool)> {
        let text = text.trim();
        let (date, time) = text.split_once('T').map_or((text, None), |(date, time)| (date, Some(time)));
        let date: String = date.chars().filter(|&sign| sign != '-').collect();
        let part = |text: &str, from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
        let date = (date.len() == 8).then(|| Some((part(&date, 0, 4)?, part(&date, 4, 6)?, part(&date, 6, 8)?))).flatten()?;
        let is_greenwich = time.is_some_and(|time| time.ends_with('Z'));
        let time = match time {
            Some(time) => {
                let time: String = time.trim_end_matches('Z').chars().filter(|&sign| sign != ':').collect();
                Some((part(&time, 0, 2)?, part(&time, 2, 4)?, part(&time, 4, 6).unwrap_or(0)))
            }
            None => None,
        };
        Some((Self::new(date, time)?, is_greenwich))
    }

    /// The line `Date` of a letter, as it is at Greenwich: `Tue, 5 Mar 2024 14:03:22 +0300 (TRT)`.
    pub fn of_letter(text: &str) -> Option<Self> {
        let text = text.split('(').next()?.replace(',', " ");
        let mut words = text.split_whitespace().skip_while(|word| !word.starts_with(|sign: char| sign.is_ascii_digit()));
        let day = words.next()?.parse().ok()?;
        let month = words.next()?.get(..3)?.to_ascii_lowercase();
        let month = MONTHS.iter().position(|known| known.eq_ignore_ascii_case(&month))? as i64 + 1;
        let year: i64 = words.next()?.parse().ok()?;
        // Old programs wrote two digits.
        let year = match year {
            0..50 => year + 2000,
            50..100 => year + 1900,
            year => year,
        };
        let mut time = words.next()?.split(':').map(|part| part.parse::<i64>().ok());
        let time = (time.next()??, time.next()??, time.next().flatten().unwrap_or(0));
        let zone = words.next().unwrap_or("GMT");
        let ahead = match zone
            .strip_prefix(['+', '-'])
            .filter(|digits| digits.len() == 4)
            .and_then(|digits| digits.parse::<i64>().ok())
        {
            Some(digits) => (digits / 100 * 3600 + digits % 100 * 60) * if zone.starts_with('-') { -1 } else { 1 },
            None => [("EST", -5), ("EDT", -4), ("CST", -6), ("CDT", -5), ("MST", -7), ("MDT", -6), ("PST", -8), ("PDT", -7)]
                .iter()
                .find(|(name, _)| *name == zone)
                .map_or(0, |(_, hours)| hours * 3600),
        };
        Some(Self::new((year, month, day), Some(time))?.plus(-ahead))
    }

    /// As in the line `Date` of a letter, at Greenwich.
    pub fn shown(self) -> String {
        let days = self.seconds.div_euclid(DAY);
        let (year, month, day) = date_of(days);
        let second = self.seconds_of_day();
        let name = DAYS[(days + 3).rem_euclid(7) as usize];
        let month = MONTHS[month as usize - 1];
        format!("{name}, {day} {month} {year} {:02}:{:02}:{:02} +0000", second / 3600, second / 60 % 60, second % 60)
    }

    /// What the clocks of a place show at this moment at Greenwich. Without a name it is the place of this computer.
    pub fn there(self, zone: Option<&str>) -> Option<(Self, String)> {
        let clock = clock(zone)?;
        let ticks = (self.seconds + TO_1970 * DAY) * TICKS;
        clock.SetDateTime(DateTime { UniversalTime: ticks }).ok()?;
        let date = (clock.Year().ok()?.into(), clock.Month().ok()?.into(), clock.Day().ok()?.into());
        let time = (clock.Hour().ok()?.into(), clock.Minute().ok()?.into(), clock.Second().ok()?.into());
        Some((Self::new(date, Some(time))?, clock.GetTimeZone().ok()?.to_string()))
    }

    /// The moment at Greenwich when the clocks of a place show this.
    pub fn at_greenwich(self, zone: &str) -> Option<Self> {
        // The clocks there are at most a day ahead or behind, and change by an hour or two in between.
        let ahead = |at: Self| Some(at.there(Some(zone))?.0.seconds - at.seconds);
        let first = self.plus(-ahead(self)?);
        let second = self.plus(-ahead(first)?);
        Some(if second.there(Some(zone))?.0.seconds == self.seconds { second } else { first })
    }
}

/// The clocks of a place, by the name that calendars use, such as `Europe/Paris`.
fn clock(zone: Option<&str>) -> Option<Calendar> {
    let clock = Calendar::new().ok()?;
    clock.ChangeCalendarSystem(&HSTRING::from("GregorianCalendar")).ok()?;
    clock.ChangeClock(&HSTRING::from("24HourClock")).ok()?;
    if let Some(zone) = zone {
        clock.ChangeTimeZone(&HSTRING::from(zone)).ok()?;
    }
    Some(clock)
}

/// `P1DT2H30M`, in seconds.
pub fn length(text: &str) -> Option<i64> {
    let (sign, text) = text.strip_prefix('-').map_or((1, text), |rest| (-1, rest));
    let (mut total, mut digits) = (0i64, String::new());
    for letter in text.trim_start_matches('+').strip_prefix('P')?.chars() {
        let unit = match letter {
            '0'..='9' if digits.len() < 9 => {
                digits.push(letter);
                continue;
            }
            'T' => continue,
            'W' => 7 * DAY,
            'D' => DAY,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total += digits.parse::<i64>().ok()? * unit;
        digits.clear();
    }
    Some(sign * total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_counted_through_leap_years() {
        for (text, seconds) in
            [("19700101", 0), ("20000229", 951_782_400), ("20260305", 1_772_668_800), ("16010101", -TO_1970 * DAY)]
        {
            let (moment, _) = Moment::of_packed(text).unwrap();
            assert_eq!((moment.seconds, moment.packed().as_str()), (seconds, text));
        }
        assert!(Moment::of_packed("20250229").is_none());
        assert_eq!(Moment::of_packed("20260305").unwrap().0.in_sheets(), 46086.0);
    }

    #[test]
    fn the_date_of_a_letter_is_read() {
        let sent = Moment::of_letter("Tue, 5 Mar 2024 14:03:22 +0300 (TRT)").unwrap();
        assert_eq!((sent.iso(), sent.shown()), ("2024-03-05 11:03:22".into(), "Tue, 5 Mar 2024 11:03:22 +0000".into()));
        assert_eq!(Moment::of_letter("5 Mar 99 14:03 EST").unwrap().iso(), "1999-03-05 19:03");
        assert!(Moment::of_letter("yesterday").is_none());
    }

    #[test]
    fn the_clocks_of_other_places_are_known() {
        let (noon, _) = Moment::of_packed("20260705T120000Z").unwrap();
        let (there, name) = noon.there(Some("Europe/Paris")).unwrap();
        assert_eq!((there.iso(), name.as_str()), ("2026-07-05 14:00".into(), "Europe/Paris"));
        assert_eq!(there.at_greenwich("Europe/Paris"), Some(noon));
        let (winter, _) = Moment::of_packed("20260105T090000").unwrap();
        assert_eq!(winter.at_greenwich("America/New_York").unwrap().iso(), "2026-01-05 14:00");
    }

    #[test]
    fn lengths_are_read() {
        assert_eq!(length("P1DT2H30M"), Some(95_400));
        assert_eq!(length("-PT15M"), Some(-900));
        assert_eq!(length("1 hour"), None);
    }
}
