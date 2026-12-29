//! A fake CoreSwift for tests: calendars, slots with an atomic seat count, bookings, contacts.
#![allow(dead_code, clippy::type_complexity)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use tokio::sync::Mutex;

use coreswift_calendar_options::error::{CalError, Result};
use coreswift_calendar_options::host::*;
use coreswift_calendar_options::memory::InMemoryStore;
use coreswift_calendar_options::model::*;
use coreswift_calendar_options::time::{Interval, WeeklyHours};
use coreswift_calendar_options::webhooks::WebhookTransport;
use coreswift_calendar_options::{Engine, store::OptionsStore};

pub struct FakeCoreSwift {
    pub calendars: Mutex<HashMap<String, HostCalendar>>,
    pub slots: Mutex<HashMap<String, HostSlot>>,
    pub bookings: Mutex<HashMap<String, (HostBookingRequest, bool)>>,
    pub contacts: Mutex<Vec<String>>,
    pub events: Mutex<Vec<(BookingEvent, String)>>,
    pub now: std::sync::Mutex<DateTime<Utc>>,
    seq: AtomicU64,
}

impl FakeCoreSwift {
    pub fn new(now: &str) -> Self {
        FakeCoreSwift {
            calendars: Mutex::new(HashMap::new()),
            slots: Mutex::new(HashMap::new()),
            bookings: Mutex::new(HashMap::new()),
            contacts: Mutex::new(vec![]),
            events: Mutex::new(vec![]),
            now: std::sync::Mutex::new(now.parse().unwrap()),
            seq: AtomicU64::new(1),
        }
    }

    pub async fn add_calendar(&self, id: &str, tenant: &str, kind: CalendarKind) -> HostCalendar {
        let c = HostCalendar {
            id: id.into(),
            tenant_id: tenant.into(),
            name: format!("Calendar {id}"),
            kind,
            tz: "America/New_York".parse::<Tz>().unwrap(),
            weekly_hours: WeeklyHours::every_day("09:00", "17:00").unwrap(),
            default_duration_minutes: 60,
            price_cents: 10_000,
            per_day_price_cents: 5_000,
            min_notice_minutes: 0,
            max_days_ahead: 120,
        };
        self.calendars.lock().await.insert(id.into(), c.clone());
        c
    }

    pub async fn add_slot(&self, id: &str, cal: &str, start: &str, capacity: u32, price: i64) {
        let s: DateTime<Utc> = start.parse().unwrap();
        self.slots.lock().await.insert(
            id.into(),
            HostSlot {
                id: id.into(),
                calendar_id: cal.into(),
                starts_at: s,
                ends_at: s + chrono::Duration::hours(1),
                price_cents: price,
                capacity,
                remaining: capacity,
                label: None,
            },
        );
    }

    pub async fn live_bookings(&self) -> Vec<HostBookingRequest> {
        self.bookings
            .lock()
            .await
            .values()
            .filter(|(_, live)| *live)
            .map(|(b, _)| b.clone())
            .collect()
    }
}

#[async_trait]
impl CoreSwiftHost for FakeCoreSwift {
    async fn calendar(&self, id: &str) -> Result<Option<HostCalendar>> {
        Ok(self.calendars.lock().await.get(id).cloned())
    }
    async fn list_calendars(&self, tenant: &str) -> Result<Vec<HostCalendar>> {
        Ok(self
            .calendars
            .lock()
            .await
            .values()
            .filter(|c| c.tenant_id == tenant)
            .cloned()
            .collect())
    }
    async fn calendar_busy(&self, cal: &str, w: Interval) -> Result<Vec<Interval>> {
        let g = self.bookings.lock().await;
        let mut v = vec![];
        for (b, live) in g.values() {
            if !live || b.calendar_id != cal || !b.staff_ids.is_empty() {
                continue;
            }
            if let (Some(s), Some(e)) = (b.starts_at, b.ends_at) {
                let iv = Interval::new(s, e);
                if iv.overlaps(&w) {
                    v.push(iv);
                }
            }
        }
        Ok(v)
    }
    async fn list_slots(&self, cal: &str, w: Interval) -> Result<Vec<HostSlot>> {
        Ok(self
            .slots
            .lock()
            .await
            .values()
            .filter(|s| s.calendar_id == cal && s.starts_at >= w.start && s.starts_at < w.end)
            .cloned()
            .collect())
    }
    async fn slot(&self, id: &str) -> Result<Option<HostSlot>> {
        Ok(self.slots.lock().await.get(id).cloned())
    }
    async fn upsert_contact(
        &self,
        _t: &str,
        c: &Customer,
        _l: Option<&CustomerLocation>,
    ) -> Result<Option<String>> {
        let key = c
            .email
            .clone()
            .or(c.phone.clone())
            .unwrap_or_else(|| "anon".into());
        let mut g = self.contacts.lock().await;
        if !g.contains(&key) {
            g.push(key.clone());
        }
        Ok(Some(format!("ct_{key}")))
    }
    async fn create_booking(&self, req: &HostBookingRequest) -> Result<HostBooking> {
        // Like CoreSwift: slots take seats atomically; staff-less appointment times can't clash.
        if let Some(slot_id) = &req.slot_id {
            let mut slots = self.slots.lock().await;
            let s = slots
                .get_mut(slot_id)
                .ok_or_else(|| CalError::not_found("slot"))?;
            if s.remaining < req.seats {
                return Err(CalError::conflict("sold out"));
            }
            s.remaining -= req.seats;
        } else if req.staff_ids.is_empty() && req.kind == CalendarKind::Appointment {
            let iv = Interval::new(req.starts_at.unwrap(), req.ends_at.unwrap());
            let busy = self.calendar_busy(&req.calendar_id, iv).await?;
            if !busy.is_empty() {
                return Err(CalError::conflict("time taken"));
            }
        }
        let id = format!("bk_{}", self.seq.fetch_add(1, Ordering::SeqCst));
        self.bookings
            .lock()
            .await
            .insert(id.clone(), (req.clone(), true));
        Ok(HostBooking {
            id,
            price_cents: req.price_cents,
        })
    }
    async fn reschedule_booking(&self, id: &str, new: &HostReschedule) -> Result<()> {
        let mut g = self.bookings.lock().await;
        let (b, _) = g
            .get_mut(id)
            .ok_or_else(|| CalError::not_found("booking"))?;
        if new.starts_at.is_some() {
            b.starts_at = new.starts_at;
            b.ends_at = new.ends_at;
        }
        if new.start_date.is_some() {
            b.start_date = new.start_date;
            b.end_date = new.end_date;
        }
        b.staff_ids = new.staff_ids.clone();
        Ok(())
    }
    async fn cancel_booking(&self, id: &str) -> Result<()> {
        let mut g = self.bookings.lock().await;
        let entry = g
            .get_mut(id)
            .ok_or_else(|| CalError::not_found("booking"))?;
        entry.1 = false;
        if let Some(slot_id) = entry.0.slot_id.clone()
            && let Some(s) = self.slots.lock().await.get_mut(&slot_id)
        {
            s.remaining += entry.0.seats;
        }
        Ok(())
    }
    async fn on_booking_event(&self, ev: BookingEvent, b: &BookingRecord) -> Result<()> {
        self.events.lock().await.push((ev, b.id.clone()));
        Ok(())
    }
    async fn geocode(&self, loc: &CustomerLocation) -> Result<Option<(f64, f64)>> {
        // Fort Lauderdale
        Ok(if loc.zip.as_deref() == Some("33301") {
            Some((26.1224, -80.1373))
        } else {
            None
        })
    }
    async fn authorize(
        &self,
        ctx: Option<&AuthContext>,
        cal: Option<&str>,
        access: Access,
    ) -> Result<()> {
        match access {
            Access::PublicBook => Ok(()),
            Access::Manage => {
                let ctx = ctx.ok_or(CalError::Unauthorized)?;
                if let Some(c) = cal {
                    let t = self
                        .calendars
                        .lock()
                        .await
                        .get(c)
                        .map(|c| c.tenant_id.clone());
                    if t.as_deref() != Some(ctx.tenant_id.as_str()) {
                        return Err(CalError::Forbidden("not your calendar".into()));
                    }
                }
                Ok(())
            }
        }
    }
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().unwrap()
    }
}

#[derive(Default)]
pub struct FakeTransport {
    pub sent: Mutex<Vec<(String, Vec<(String, String)>, Vec<u8>)>>,
    pub answer: Mutex<Option<u16>>,
}

#[async_trait]
impl WebhookTransport for FakeTransport {
    async fn post(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> std::result::Result<u16, String> {
        self.sent
            .lock()
            .await
            .push((url.into(), headers.to_vec(), body));
        match *self.answer.lock().await {
            Some(code) => Ok(code),
            None => Err("connection refused".into()),
        }
    }
}

pub struct World {
    pub host: Arc<FakeCoreSwift>,
    pub store: Arc<InMemoryStore>,
    pub transport: Arc<FakeTransport>,
    pub engine: Arc<Engine>,
}

/// Monday Jan 4 2027, 00:00 UTC.
pub const NOW: &str = "2027-01-04T00:00:00Z";

pub fn world() -> World {
    world_with(FeatureSwitches::default())
}

pub fn world_with(features: FeatureSwitches) -> World {
    let host = Arc::new(FakeCoreSwift::new(NOW));
    let store = Arc::new(InMemoryStore::new());
    let transport = Arc::new(FakeTransport::default());
    *transport.answer.try_lock().unwrap() = Some(200);
    let engine = Arc::new(Engine::new(
        store.clone(),
        host.clone(),
        features,
        transport.clone(),
    ));
    World {
        host,
        store,
        transport,
        engine,
    }
}

pub async fn add_staff(w: &World, cal: &str, id: &str, areas: Vec<ServiceArea>) {
    let tenant = w.host.calendars.lock().await[cal].tenant_id.clone();
    w.store
        .upsert_staff(&StaffMember {
            id: id.into(),
            tenant_id: tenant,
            name: format!("Staff {id}"),
            email: None,
            phone: None,
            tz: None,
            weekly_hours: None,
            service_areas: areas,
            external_ref: None,
            active: true,
            created_at: Utc::now(),
        })
        .await
        .unwrap();
    w.store
        .link_staff(&StaffLink {
            calendar_id: cal.into(),
            staff_id: id.into(),
            priority: 100,
            active: true,
        })
        .await
        .unwrap();
}

pub fn t(s: &str) -> DateTime<Utc> {
    s.parse().unwrap()
}

pub fn customer(email: &str) -> Customer {
    Customer {
        name: Some("Pat".into()),
        email: Some(email.into()),
        phone: None,
    }
}
