//! Time helpers: intervals, weekly hours in a time zone, open-time generation.
//! Everything is stored in UTC; weekly hours are wall-clock times in the owner's (or staff
//! member's) own time zone, so 9:00 stays 9:00 across daylight-saving changes.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::{CalError, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Interval {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl Interval {
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Self {
        debug_assert!(start <= end, "interval start after end");
        Interval { start, end }
    }
    pub fn overlaps(&self, other: &Interval) -> bool {
        self.start < other.end && other.start < self.end
    }
    pub fn contains(&self, other: &Interval) -> bool {
        self.start <= other.start && other.end <= self.end
    }
    pub fn minutes(&self) -> i64 {
        (self.end - self.start).num_minutes()
    }
}

pub fn any_overlap(busy: &[Interval], iv: &Interval) -> bool {
    busy.iter().any(|b| b.overlaps(iv))
}

/// Sort and join touching or overlapping intervals.
pub fn merge(mut v: Vec<Interval>) -> Vec<Interval> {
    v.sort();
    let mut out: Vec<Interval> = Vec::with_capacity(v.len());
    for iv in v {
        if let Some(last) = out.last_mut()
            && iv.start <= last.end
        {
            if iv.end > last.end {
                last.end = iv.end;
            }
            continue;
        }
        out.push(iv);
    }
    out
}

/// A wall-clock time "HH:MM", minutes after midnight. "24:00" is allowed as an end time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hm(pub u32);

impl Hm {
    pub fn parse(s: &str) -> Result<Hm> {
        let bad = || CalError::bad(format!("'{s}' is not a time like 09:00"));
        let mut parts = s.trim().split(':');
        let h: u32 = parts.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
        let m: u32 = parts.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
        if let Some(sec) = parts.next()
            && sec != "00"
        {
            return Err(bad());
        }
        if m > 59 || h > 24 || (h == 24 && m != 0) {
            return Err(bad());
        }
        Ok(Hm(h * 60 + m))
    }
}

impl Serialize for Hm {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{:02}:{:02}", self.0 / 60, self.0 % 60))
    }
}
impl<'de> Deserialize<'de> for Hm {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Hm::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HourRange {
    pub start: Hm,
    pub end: Hm,
}

/// Open hours per weekday, e.g. `{"mon":[{"start":"09:00","end":"11:00"}]}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeeklyHours {
    pub mon: Vec<HourRange>,
    pub tue: Vec<HourRange>,
    pub wed: Vec<HourRange>,
    pub thu: Vec<HourRange>,
    pub fri: Vec<HourRange>,
    pub sat: Vec<HourRange>,
    pub sun: Vec<HourRange>,
}

impl WeeklyHours {
    pub fn for_day(&self, wd: Weekday) -> &[HourRange] {
        match wd {
            Weekday::Mon => &self.mon,
            Weekday::Tue => &self.tue,
            Weekday::Wed => &self.wed,
            Weekday::Thu => &self.thu,
            Weekday::Fri => &self.fri,
            Weekday::Sat => &self.sat,
            Weekday::Sun => &self.sun,
        }
    }

    /// The same hours every day of the week.
    pub fn every_day(start: &str, end: &str) -> Result<WeeklyHours> {
        let r = vec![HourRange {
            start: Hm::parse(start)?,
            end: Hm::parse(end)?,
        }];
        Ok(WeeklyHours {
            mon: r.clone(),
            tue: r.clone(),
            wed: r.clone(),
            thu: r.clone(),
            fri: r.clone(),
            sat: r.clone(),
            sun: r,
        })
    }

    pub fn validate(&self) -> Result<()> {
        for wd in [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
            Weekday::Sat,
            Weekday::Sun,
        ] {
            for r in self.for_day(wd) {
                if r.end <= r.start {
                    return Err(CalError::bad("each set of hours must end after it starts"));
                }
            }
        }
        Ok(())
    }
}

/// Wall-clock `minutes` after midnight on `date` in `tz`, as UTC. In the spring-forward gap the
/// first valid minute after it is used; in the fall-back overlap the earlier one.
pub fn local_to_utc(tz: Tz, date: NaiveDate, minutes: u32) -> DateTime<Utc> {
    let base = date.and_hms_opt(0, 0, 0).expect("midnight") + Duration::minutes(minutes as i64);
    match tz.from_local_datetime(&base) {
        LocalResult::Single(t) => t.with_timezone(&Utc),
        LocalResult::Ambiguous(a, _) => a.with_timezone(&Utc),
        LocalResult::None => {
            let mut t = base;
            for _ in 0..180 {
                t += Duration::minutes(1);
                if let Some(x) = tz.from_local_datetime(&t).earliest() {
                    return x.with_timezone(&Utc);
                }
            }
            Utc.from_utc_datetime(&base)
        }
    }
}

/// Midnight starting `date` in `tz`, as UTC.
pub fn day_start(tz: Tz, date: NaiveDate) -> DateTime<Utc> {
    local_to_utc(tz, date, 0)
}

/// Open windows from weekly hours that fall inside `window`.
pub fn open_windows(tz: Tz, hours: &WeeklyHours, window: Interval) -> Vec<Interval> {
    let mut out = Vec::new();
    let first = window.start.with_timezone(&tz).date_naive() - Duration::days(1);
    let last = window.end.with_timezone(&tz).date_naive();
    let mut d = first;
    while d <= last {
        for r in hours.for_day(d.weekday()) {
            let s = local_to_utc(tz, d, r.start.0);
            let e = local_to_utc(tz, d, r.end.0);
            if e <= s {
                continue;
            }
            let s = s.max(window.start);
            let e = e.min(window.end);
            if s < e {
                out.push(Interval::new(s, e));
            }
        }
        d += Duration::days(1);
    }
    merge(out)
}

/// Start times every `step` minutes inside each window where `duration` fits.
pub fn starts_in(windows: &[Interval], duration_min: u32, step_min: u32) -> Vec<DateTime<Utc>> {
    let dur = Duration::minutes(duration_min.max(1) as i64);
    let step = Duration::minutes(step_min.max(5) as i64);
    let mut out = Vec::new();
    for w in windows {
        let mut t = w.start;
        while t + dur <= w.end {
            out.push(t);
            t += step;
        }
    }
    out
}

/// "Tue Jan 5, 9:00 AM EST"
pub fn local_label(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz)
        .format("%a %b %-d, %-I:%M %p %Z")
        .to_string()
}

pub fn parse_tz(s: &str) -> Result<Tz> {
    s.parse::<Tz>()
        .map_err(|_| CalError::bad(format!("'{s}' is not a time zone like America/New_York")))
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first_next = NaiveDate::from_ymd_opt(ny, nm, 1).expect("valid date");
    (first_next - Duration::days(1)).day()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn hm_parses_and_rejects() {
        assert_eq!(Hm::parse("09:30").unwrap(), Hm(570));
        assert_eq!(Hm::parse("24:00").unwrap(), Hm(1440));
        assert!(Hm::parse("24:30").is_err());
        assert!(Hm::parse("9").is_err());
    }

    #[test]
    fn nine_to_eleven_for_14_days_gives_28_hour_slots() {
        // Mirrors the developer bot's live check: a 9-11 window every day, 60-minute times.
        let hours = WeeklyHours::every_day("09:00", "11:00").unwrap();
        let tz: Tz = "America/New_York".parse().unwrap();
        let from = local_to_utc(tz, NaiveDate::from_ymd_opt(2027, 1, 4).unwrap(), 0);
        let w = Interval::new(from, from + Duration::days(14));
        let starts = starts_in(&open_windows(tz, &hours, w), 60, 60);
        assert_eq!(starts.len(), 28);
    }

    #[test]
    fn hours_keep_wall_clock_across_dst() {
        let hours = WeeklyHours::every_day("09:00", "10:00").unwrap();
        let tz: Tz = "America/New_York".parse().unwrap();
        let w = Interval::new(utc("2027-03-13T00:00:00Z"), utc("2027-03-16T00:00:00Z"));
        let wins = open_windows(tz, &hours, w);
        // Before DST: 14:00Z. After DST: 13:00Z.
        assert_eq!(wins[0].start, utc("2027-03-13T14:00:00Z"));
        assert_eq!(wins.last().unwrap().start, utc("2027-03-15T13:00:00Z"));
    }

    #[test]
    fn merge_joins() {
        let a = Interval::new(utc("2027-01-01T09:00:00Z"), utc("2027-01-01T10:00:00Z"));
        let b = Interval::new(utc("2027-01-01T10:00:00Z"), utc("2027-01-01T11:00:00Z"));
        assert_eq!(merge(vec![b, a]), vec![Interval::new(a.start, b.end)]);
    }

    #[test]
    fn month_lengths() {
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2027, 2), 28);
        assert_eq!(days_in_month(2027, 12), 31);
    }
}
