// ----- dates -------------------------------------------------------------------

/// A calendar date (proleptic Gregorian), years 1 to 9999. The fields are
/// in order of significance, so the derived ordering is chronological.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub(crate) year: i32,
    pub(crate) month: u8,
    pub(crate) day: u8,
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        _ => 28,
    }
}

/// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The inverse of `days_from_civil`: (year, month, day) for a day count.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

impl Date {
    /// `Date.of(year, month, day)`: `None` unless it is a real date.
    pub fn of(year: i64, month: i64, day: i64) -> Option<Date> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        if day < 1 || day > days_in_month(year, month) {
            return None;
        }
        Some(Date {
            year: year as i32,
            month: month as u8,
            day: day as u8,
        })
    }

    pub fn year(&self) -> i64 {
        i64::from(self.year)
    }

    pub fn month(&self) -> i64 {
        i64::from(self.month)
    }

    pub fn day(&self) -> i64 {
        i64::from(self.day)
    }

    /// Monday is 0 and Sunday is 6, as in Python's `date.weekday()`.
    pub fn weekday(&self) -> i64 {
        let (y, m, d) = (
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        let days = days_from_civil(y, m, d);
        // 1970-01-01 was a Thursday (3).
        (days + 3).rem_euclid(7)
    }
}

/// A moment in time with the UTC offset it was written in. Equality,
/// ordering and hashing look at the moment only, so `09:30Z` equals
/// `10:30+01:00`.
#[derive(Clone, Copy, Debug)]
pub struct DateTime {
    /// Seconds since 1970-01-01T00:00:00Z.
    pub(crate) secs: i64,
    /// Minutes east of UTC, strictly between -1440 and 1440.
    pub(crate) offset: i16,
}

impl DateTime {
    /// `DateTime.of(year, month, day, hour, minute, second, offset)`:
    /// `None` unless the local date and time exist and the offset is under a day.
    pub fn of(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
        offset_minutes: i64,
    ) -> Option<DateTime> {
        Date::of(year, month, day)?;
        if !(0..=23).contains(&hour)
            || !(0..=59).contains(&minute)
            || !(0..=59).contains(&second)
            || offset_minutes <= -1440
            || offset_minutes >= 1440
        {
            return None;
        }
        let days = days_from_civil(year, month, day);
        Some(DateTime {
            secs: days * 86400 + hour * 3600 + minute * 60 + second - offset_minutes * 60,
            offset: offset_minutes as i16,
        })
    }

    /// `now()`: the current moment, in UTC (offset 0).
    pub fn now() -> DateTime {
        let secs = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        };
        DateTime { secs, offset: 0 }
    }

    /// Days since the epoch and seconds into the day, in the stored offset.
    fn local(&self) -> (i64, i64) {
        let local = self.secs + i64::from(self.offset) * 60;
        (local.div_euclid(86400), local.rem_euclid(86400))
    }

    /// ISO 8601 text in the stored offset.
    pub fn iso(&self) -> String {
        let (days, t) = self.local();
        let (y, m, d) = civil_from_days(days);
        let mut out = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            y,
            m,
            d,
            t / 3600,
            t % 3600 / 60,
            t % 60
        );
        if self.offset == 0 {
            out.push('Z');
        } else {
            let o = i64::from(self.offset).abs();
            let sign = if self.offset < 0 { '-' } else { '+' };
            out.push_str(&format!("{sign}{:02}:{:02}", o / 60, o % 60));
        }
        out
    }
}

impl PartialEq for DateTime {
    fn eq(&self, o: &Self) -> bool {
        self.secs == o.secs
    }
}

impl Eq for DateTime {}

impl PartialOrd for DateTime {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for DateTime {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.secs.cmp(&o.secs)
    }
}

impl std::hash::Hash for DateTime {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.secs.hash(state);
    }
}

pub(crate) fn num(s: &str) -> Option<i64> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

pub(crate) fn parse_date(s: &str) -> Option<Date> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    Date::of(num(&s[0..4])?, num(&s[5..7])?, num(&s[8..10])?)
}

pub(crate) fn parse_datetime(s: &str) -> Option<DateTime> {
    if !s.is_ascii() || s.len() < 20 {
        return None;
    }
    let b = s.as_bytes();
    if b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let date = parse_date(&s[..10])?;
    let tail = &s[19..];
    let offset = if tail == "Z" {
        0
    } else {
        let sign = match tail.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        if tail.len() != 6 || tail.as_bytes()[3] != b':' {
            return None;
        }
        sign * (num(&tail[1..3])? * 60 + num(&tail[4..6])?)
    };
    DateTime::of(
        date.year(),
        date.month(),
        date.day(),
        num(&s[11..13])?,
        num(&s[14..16])?,
        num(&s[17..19])?,
        offset,
    )
}

// ----- the functions `library/dates.ouro` declares with `extern def` ----------

use crate::Str;

pub fn date_of(year: i64, month: i64, day: i64) -> Option<Date> {
    Date::of(year, month, day)
}

pub fn date_parse(text: Str) -> Option<Date> {
    parse_date(&text)
}

pub fn date_year(d: Date) -> i64 {
    d.year()
}

pub fn date_month(d: Date) -> i64 {
    d.month()
}

pub fn date_day(d: Date) -> i64 {
    d.day()
}

pub fn date_weekday(d: Date) -> i64 {
    d.weekday()
}

pub fn datetime_of(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    offset_minutes: i64,
) -> Option<DateTime> {
    DateTime::of(year, month, day, hour, minute, second, offset_minutes)
}

pub fn datetime_parse(text: Str) -> Option<DateTime> {
    parse_datetime(&text)
}

pub fn datetime_date(t: DateTime) -> Date {
    let (y, m, d) = civil_from_days(t.local().0);
    Date {
        year: y as i32,
        month: m as u8,
        day: d as u8,
    }
}

pub fn datetime_hour(t: DateTime) -> i64 {
    t.local().1 / 3600
}

pub fn datetime_minute(t: DateTime) -> i64 {
    t.local().1 % 3600 / 60
}

pub fn datetime_second(t: DateTime) -> i64 {
    t.local().1 % 60
}

pub fn datetime_offset_minutes(t: DateTime) -> i64 {
    i64::from(t.offset)
}

pub fn now() -> DateTime {
    DateTime::now()
}

pub fn date_to_str(d: Date) -> Str {
    crate::to_str(&d)
}

pub fn datetime_to_str(t: DateTime) -> Str {
    crate::to_str(&t)
}
