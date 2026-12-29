//! Repeating visits: turn a first visit and a rule into the list of visit start times.
//! Times repeat on the wall clock of the given time zone (9:00 stays 9:00 across DST).

use chrono::{DateTime, Datelike, Duration, NaiveDate, Timelike, Utc, Weekday};
use chrono_tz::Tz;

use crate::error::{CalError, Result};
use crate::model::{FrequencyKind, Recurrence};
use crate::time::{days_in_month, local_to_utc};

fn add_months(year: i32, month: u32, add: u32) -> (i32, u32) {
    let total = (year * 12 + (month as i32 - 1)) + add as i32;
    (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32)
}

fn nth_weekday(year: i32, month: u32, wd: Weekday, nth: u32, last: bool) -> NaiveDate {
    let dim = days_in_month(year, month);
    if last {
        let mut d = NaiveDate::from_ymd_opt(year, month, dim).expect("date");
        while d.weekday() != wd {
            d -= Duration::days(1);
        }
        return d;
    }
    let mut d = NaiveDate::from_ymd_opt(year, month, 1).expect("date");
    while d.weekday() != wd {
        d += Duration::days(1);
    }
    let target = d + Duration::weeks((nth - 1) as i64);
    if target.month() != month {
        nth_weekday(year, month, wd, nth, true)
    } else {
        target
    }
}

/// All visit start times, first visit included, capped at `cap` visits and one year.
pub fn occurrences(
    first: DateTime<Utc>,
    tz: Tz,
    rec: &Recurrence,
    cap: u32,
) -> Result<Vec<DateTime<Utc>>> {
    if rec.every == 0 {
        return Err(CalError::bad("every must be 1 or more"));
    }
    if rec.count.is_none() && rec.until.is_none() {
        return Err(CalError::bad("a repeating booking needs count or until"));
    }
    if rec.count == Some(0) {
        return Err(CalError::bad("count must be 1 or more"));
    }
    let local = first.with_timezone(&tz);
    let d0 = local.date_naive();
    let minutes = local.hour() * 60 + local.minute();
    let max = rec.count.unwrap_or(cap).min(cap).max(1);
    let year_limit = d0 + Duration::days(366);
    let until = rec.until.map(|u| u.min(year_limit)).unwrap_or(year_limit);
    if until < d0 {
        return Err(CalError::bad("until must be on or after the first visit"));
    }

    let nth = (d0.day() - 1) / 7 + 1;

    let mut out = Vec::new();
    let mut k: u32 = 0;
    while (out.len() as u32) < max {
        let date = match rec.frequency {
            FrequencyKind::Weekly => d0 + Duration::weeks((k * rec.every) as i64),
            FrequencyKind::MonthlyDate => {
                let (y, m) = add_months(d0.year(), d0.month(), k * rec.every);
                NaiveDate::from_ymd_opt(y, m, d0.day().min(days_in_month(y, m))).expect("date")
            }
            FrequencyKind::MonthlyWeekday => {
                let (y, m) = add_months(d0.year(), d0.month(), k * rec.every);
                nth_weekday(y, m, d0.weekday(), nth, nth >= 5)
            }
        };
        if date > until {
            break;
        }
        out.push(local_to_utc(tz, date, minutes));
        k += 1;
        if k > 2000 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> Tz {
        "America/New_York".parse().unwrap()
    }

    fn rec(f: FrequencyKind, every: u32, count: u32) -> Recurrence {
        Recurrence {
            frequency: f,
            every,
            count: Some(count),
            until: None,
        }
    }

    #[test]
    fn weekly_keeps_local_time_over_dst() {
        // Tue Mar 2 2027 9:00 EST -> following Tuesdays; DST starts Mar 14.
        let first: DateTime<Utc> = "2027-03-02T14:00:00Z".parse().unwrap();
        let v = occurrences(first, tz(), &rec(FrequencyKind::Weekly, 1, 4), 12).unwrap();
        assert_eq!(v.len(), 4);
        assert_eq!(
            v[1],
            "2027-03-09T14:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(
            v[2],
            "2027-03-16T13:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }

    #[test]
    fn every_two_weeks() {
        let first: DateTime<Utc> = "2027-01-05T15:00:00Z".parse().unwrap();
        let v = occurrences(first, tz(), &rec(FrequencyKind::Weekly, 2, 3), 12).unwrap();
        assert_eq!(v[2] - v[0], Duration::weeks(4));
    }

    #[test]
    fn monthly_date_clamps_to_month_end() {
        let first: DateTime<Utc> = "2027-01-31T15:00:00Z".parse().unwrap();
        let v = occurrences(first, tz(), &rec(FrequencyKind::MonthlyDate, 1, 3), 12).unwrap();
        assert_eq!(
            v[1].with_timezone(&tz()).date_naive(),
            NaiveDate::from_ymd_opt(2027, 2, 28).unwrap()
        );
        assert_eq!(
            v[2].with_timezone(&tz()).date_naive(),
            NaiveDate::from_ymd_opt(2027, 3, 31).unwrap()
        );
    }

    #[test]
    fn monthly_second_tuesday() {
        // Jan 12 2027 is the 2nd Tuesday.
        let first: DateTime<Utc> = "2027-01-12T15:00:00Z".parse().unwrap();
        let v = occurrences(first, tz(), &rec(FrequencyKind::MonthlyWeekday, 1, 3), 12).unwrap();
        assert_eq!(
            v[1].with_timezone(&tz()).date_naive(),
            NaiveDate::from_ymd_opt(2027, 2, 9).unwrap()
        );
        assert_eq!(
            v[2].with_timezone(&tz()).date_naive(),
            NaiveDate::from_ymd_opt(2027, 3, 9).unwrap()
        );
    }

    #[test]
    fn cap_and_until_and_errors() {
        let first: DateTime<Utc> = "2027-01-05T15:00:00Z".parse().unwrap();
        assert_eq!(
            occurrences(first, tz(), &rec(FrequencyKind::Weekly, 1, 50), 12)
                .unwrap()
                .len(),
            12
        );
        let r = Recurrence {
            frequency: FrequencyKind::Weekly,
            every: 1,
            count: None,
            until: Some(NaiveDate::from_ymd_opt(2027, 1, 26).unwrap()),
        };
        assert_eq!(occurrences(first, tz(), &r, 12).unwrap().len(), 4);
        let none = Recurrence {
            frequency: FrequencyKind::Weekly,
            every: 1,
            count: None,
            until: None,
        };
        assert!(occurrences(first, tz(), &none, 12).is_err());
    }
}
