//! iCalendar (.ics) feed so bookings show in Google Calendar, Apple Calendar or Outlook.
//! Read-only: subscribing apps can't change anything.

use chrono::{DateTime, Duration, Utc};

use crate::model::{BookingRecord, BookingStatus};

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\r', "")
}

/// Lines longer than 75 bytes continue on the next line after a space (RFC 5545).
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in line.chars() {
        let len = ch.len_utf8();
        if count + len > 75 {
            out.push_str("\r\n ");
            count = 1;
        }
        out.push(ch);
        count += len;
    }
    out.push_str("\r\n");
    out
}

fn stamp(t: DateTime<Utc>) -> String {
    t.format("%Y%m%dT%H%M%SZ").to_string()
}

pub struct FeedEvent<'a> {
    pub booking: &'a BookingRecord,
    /// e.g. the service name, else the calendar name.
    pub title: String,
}

pub fn render(feed_name: &str, events: &[FeedEvent<'_>], now: DateTime<Utc>) -> String {
    let mut s = String::new();
    s.push_str("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//CoreSwift//Calendar Options//EN\r\nCALSCALE:GREGORIAN\r\nMETHOD:PUBLISH\r\n");
    s.push_str(&fold(&format!("X-WR-CALNAME:{}", escape(feed_name))));
    for ev in events {
        let b = ev.booking;
        if b.status != BookingStatus::Booked {
            continue;
        }
        s.push_str("BEGIN:VEVENT\r\n");
        s.push_str(&fold(&format!("UID:{}@coreswift-calendar", escape(&b.id))));
        s.push_str(&format!("DTSTAMP:{}\r\n", stamp(now)));
        match (b.starts_at, b.ends_at, b.start_date, b.end_date) {
            (Some(st), Some(en), _, _) => {
                s.push_str(&format!("DTSTART:{}\r\nDTEND:{}\r\n", stamp(st), stamp(en)));
            }
            (_, _, Some(sd), Some(ed)) => {
                // All-day events; DTEND is the day after the last day.
                s.push_str(&format!(
                    "DTSTART;VALUE=DATE:{}\r\nDTEND;VALUE=DATE:{}\r\n",
                    sd.format("%Y%m%d"),
                    (ed + Duration::days(1)).format("%Y%m%d")
                ));
            }
            _ => {}
        }
        let who = b.customer.name.clone().unwrap_or_else(|| "Customer".into());
        s.push_str(&fold(&format!(
            "SUMMARY:{}",
            escape(&format!("{} - {}", ev.title, who))
        )));
        if let Some(loc) = &b.location {
            let text = loc.address.clone().or_else(|| loc.zip.clone());
            if let Some(t) = text {
                s.push_str(&fold(&format!("LOCATION:{}", escape(&t))));
            }
        }
        if b.seats > 1 {
            s.push_str(&fold(&format!(
                "DESCRIPTION:{}",
                escape(&format!("{} seats", b.seats))
            )));
        }
        s.push_str("STATUS:CONFIRMED\r\nTRANSP:OPAQUE\r\nEND:VEVENT\r\n");
    }
    s.push_str("END:VCALENDAR\r\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn rec() -> BookingRecord {
        let now = Utc::now();
        BookingRecord {
            id: "bk_1".into(),
            tenant_id: "t".into(),
            calendar_id: "c".into(),
            kind: CalendarKind::Appointment,
            status: BookingStatus::Booked,
            starts_at: Some("2027-01-05T14:00:00Z".parse().unwrap()),
            ends_at: Some("2027-01-05T15:00:00Z".parse().unwrap()),
            start_date: None,
            end_date: None,
            slot_id: None,
            seats: 1,
            attendees: vec![],
            staff_ids: vec![],
            service_id: None,
            contact_id: None,
            series_id: None,
            customer: Customer {
                name: Some("Ana, Jr.".into()),
                ..Default::default()
            },
            location: None,
            price_cents: 0,
            source: "widget".into(),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn renders_and_escapes() {
        let r = rec();
        let mut cancelled = rec();
        cancelled.id = "bk_2".into();
        cancelled.status = BookingStatus::Cancelled;
        let out = render(
            "Pool route",
            &[
                FeedEvent {
                    booking: &r,
                    title: "Pool clean".into(),
                },
                FeedEvent {
                    booking: &cancelled,
                    title: "x".into(),
                },
            ],
            Utc::now(),
        );
        assert!(out.contains("DTSTART:20270105T140000Z"));
        assert!(out.contains("SUMMARY:Pool clean - Ana\\, Jr."));
        assert!(!out.contains("bk_2"));
        assert!(out.ends_with("END:VCALENDAR\r\n"));
    }

    #[test]
    fn folds_long_lines() {
        let long = "x".repeat(200);
        let f = fold(&format!("SUMMARY:{long}"));
        assert!(f.split("\r\n").all(|l| l.len() <= 75));
    }
}
