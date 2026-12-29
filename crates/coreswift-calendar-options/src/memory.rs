//! In-memory store, used by the tests and handy for a dry run. One mutex makes every claim
//! atomic, which mirrors the exclusion constraint in the Postgres schema.

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::error::Result;
use crate::model::*;
use crate::store::OptionsStore;
use crate::time::Interval;

#[derive(Default)]
struct Inner {
    options: HashMap<String, CalendarOptions>,
    staff: HashMap<String, StaffMember>,
    links: Vec<StaffLink>,
    services: HashMap<String, Service>,
    claims: Vec<Claim>,
    rr: HashMap<(String, String), DateTime<Utc>>,
    bookings: HashMap<String, BookingRecord>,
    series: HashMap<Uuid, Series>,
    unassigned: HashMap<Uuid, UnassignedRequest>,
    idem: HashMap<(String, String), serde_json::Value>,
    keys: HashMap<Uuid, ApiKey>,
    webhooks: HashMap<Uuid, WebhookEndpoint>,
    deliveries: HashMap<Uuid, WebhookDelivery>,
    feeds: HashMap<Uuid, FeedToken>,
}

#[derive(Default)]
pub struct InMemoryStore {
    inner: Mutex<Inner>,
}

impl InMemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

fn live(c: &Claim, now: DateTime<Utc>) -> bool {
    match c.status {
        ClaimStatus::Booked => true,
        ClaimStatus::Held => c.expires_at.map(|e| e > now).unwrap_or(true),
    }
}

fn clashes(
    claims: &[Claim],
    reqs: &[ClaimRequest],
    now: DateTime<Utc>,
    ignore_booking: Option<&str>,
) -> Option<String> {
    for (i, r) in reqs.iter().enumerate() {
        // Two parts of the same request may not overlap each other either.
        for r2 in &reqs[..i] {
            if r2.staff_id == r.staff_id && r2.interval.overlaps(&r.interval) {
                return Some(r.staff_id.clone());
            }
        }
        for c in claims {
            if c.staff_id == r.staff_id
                && live(c, now)
                && c.interval.overlaps(&r.interval)
                && !(ignore_booking.is_some() && c.booking_id.as_deref() == ignore_booking)
            {
                return Some(r.staff_id.clone());
            }
        }
    }
    None
}

#[async_trait]
impl OptionsStore for InMemoryStore {
    async fn get_options(&self, calendar_id: &str) -> Result<Option<CalendarOptions>> {
        Ok(self.inner.lock().await.options.get(calendar_id).cloned())
    }
    async fn put_options(&self, opts: &CalendarOptions) -> Result<()> {
        self.inner
            .lock()
            .await
            .options
            .insert(opts.calendar_id.clone(), opts.clone());
        Ok(())
    }

    async fn get_staff(&self, staff_id: &str) -> Result<Option<StaffMember>> {
        Ok(self.inner.lock().await.staff.get(staff_id).cloned())
    }
    async fn list_tenant_staff(&self, tenant_id: &str) -> Result<Vec<StaffMember>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .staff
            .values()
            .filter(|s| s.tenant_id == tenant_id)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(v)
    }
    async fn upsert_staff(&self, staff: &StaffMember) -> Result<()> {
        self.inner
            .lock()
            .await
            .staff
            .insert(staff.id.clone(), staff.clone());
        Ok(())
    }
    async fn link_staff(&self, link: &StaffLink) -> Result<()> {
        let mut g = self.inner.lock().await;
        g.links
            .retain(|l| !(l.calendar_id == link.calendar_id && l.staff_id == link.staff_id));
        g.links.push(link.clone());
        Ok(())
    }
    async fn unlink_staff(&self, calendar_id: &str, staff_id: &str) -> Result<()> {
        self.inner
            .lock()
            .await
            .links
            .retain(|l| !(l.calendar_id == calendar_id && l.staff_id == staff_id));
        Ok(())
    }
    async fn list_calendar_staff(&self, calendar_id: &str) -> Result<Vec<CalendarStaff>> {
        let g = self.inner.lock().await;
        let mut v: Vec<CalendarStaff> = g
            .links
            .iter()
            .filter(|l| l.calendar_id == calendar_id)
            .filter_map(|l| {
                g.staff.get(&l.staff_id).map(|s| CalendarStaff {
                    staff: s.clone(),
                    link: l.clone(),
                })
            })
            .collect();
        v.sort_by(|a, b| {
            a.link
                .priority
                .cmp(&b.link.priority)
                .then(a.staff.id.cmp(&b.staff.id))
        });
        Ok(v)
    }

    async fn list_services(&self, calendar_id: &str) -> Result<Vec<Service>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .services
            .values()
            .filter(|s| s.calendar_id == calendar_id)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then(a.name.cmp(&b.name)));
        Ok(v)
    }
    async fn get_service(&self, service_id: &str) -> Result<Option<Service>> {
        Ok(self.inner.lock().await.services.get(service_id).cloned())
    }
    async fn upsert_service(&self, service: &Service) -> Result<()> {
        self.inner
            .lock()
            .await
            .services
            .insert(service.id.clone(), service.clone());
        Ok(())
    }
    async fn delete_service(&self, service_id: &str) -> Result<()> {
        self.inner.lock().await.services.remove(service_id);
        Ok(())
    }

    async fn staff_claims(
        &self,
        staff_ids: &[String],
        window: Interval,
        now: DateTime<Utc>,
    ) -> Result<Vec<Claim>> {
        let g = self.inner.lock().await;
        Ok(g.claims
            .iter()
            .filter(|c| {
                staff_ids.contains(&c.staff_id) && live(c, now) && c.interval.overlaps(&window)
            })
            .cloned()
            .collect())
    }

    async fn claim(
        &self,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
        hold_until: DateTime<Utc>,
    ) -> Result<ClaimResult> {
        let mut g = self.inner.lock().await;
        g.claims.retain(|c| live(c, now));
        if let Some(staff_id) = clashes(&g.claims, reqs, now, None) {
            return Ok(ClaimResult::Conflict { staff_id });
        }
        let hold = Uuid::new_v4();
        for r in reqs {
            g.claims.push(Claim {
                id: Uuid::new_v4(),
                hold_ref: hold,
                slot: r.slot,
                staff_id: r.staff_id.clone(),
                calendar_id: r.calendar_id.clone(),
                interval: r.interval,
                status: ClaimStatus::Held,
                expires_at: Some(hold_until),
                booking_id: None,
            });
        }
        Ok(ClaimResult::Held(hold))
    }

    async fn confirm_claims(&self, hold_ref: Uuid, bookings: &[(u32, String)]) -> Result<()> {
        let mut g = self.inner.lock().await;
        let map: HashMap<u32, &String> = bookings.iter().map(|(s, b)| (*s, b)).collect();
        for c in g.claims.iter_mut().filter(|c| c.hold_ref == hold_ref) {
            if let Some(b) = map.get(&c.slot) {
                c.status = ClaimStatus::Booked;
                c.expires_at = None;
                c.booking_id = Some((*b).clone());
            }
        }
        // Parts of the hold that didn't become bookings are released.
        g.claims
            .retain(|c| !(c.hold_ref == hold_ref && c.status == ClaimStatus::Held));
        Ok(())
    }

    async fn release_hold(&self, hold_ref: Uuid) -> Result<()> {
        self.inner
            .lock()
            .await
            .claims
            .retain(|c| !(c.hold_ref == hold_ref && c.status == ClaimStatus::Held));
        Ok(())
    }

    async fn release_booking(&self, booking_id: &str) -> Result<()> {
        self.inner
            .lock()
            .await
            .claims
            .retain(|c| c.booking_id.as_deref() != Some(booking_id));
        Ok(())
    }

    async fn move_booking_claims(
        &self,
        booking_id: &str,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
    ) -> Result<ClaimResult> {
        let mut g = self.inner.lock().await;
        if let Some(staff_id) = clashes(&g.claims, reqs, now, Some(booking_id)) {
            return Ok(ClaimResult::Conflict { staff_id });
        }
        g.claims
            .retain(|c| c.booking_id.as_deref() != Some(booking_id));
        let hold = Uuid::new_v4();
        for r in reqs {
            g.claims.push(Claim {
                id: Uuid::new_v4(),
                hold_ref: hold,
                slot: r.slot,
                staff_id: r.staff_id.clone(),
                calendar_id: r.calendar_id.clone(),
                interval: r.interval,
                status: ClaimStatus::Booked,
                expires_at: None,
                booking_id: Some(booking_id.to_string()),
            });
        }
        Ok(ClaimResult::Held(hold))
    }

    async fn rr_last_assigned(&self, calendar_id: &str) -> Result<HashMap<String, DateTime<Utc>>> {
        let g = self.inner.lock().await;
        Ok(g.rr
            .iter()
            .filter(|((c, _), _)| c == calendar_id)
            .map(|((_, s), t)| (s.clone(), *t))
            .collect())
    }
    async fn rr_touch(&self, calendar_id: &str, staff_id: &str, at: DateTime<Utc>) -> Result<()> {
        self.inner
            .lock()
            .await
            .rr
            .insert((calendar_id.to_string(), staff_id.to_string()), at);
        Ok(())
    }

    async fn put_booking(&self, rec: &BookingRecord) -> Result<()> {
        self.inner
            .lock()
            .await
            .bookings
            .insert(rec.id.clone(), rec.clone());
        Ok(())
    }
    async fn get_booking(&self, booking_id: &str) -> Result<Option<BookingRecord>> {
        Ok(self.inner.lock().await.bookings.get(booking_id).cloned())
    }
    async fn bookings_for_calendar(
        &self,
        calendar_id: &str,
        window: Interval,
    ) -> Result<Vec<BookingRecord>> {
        let g = self.inner.lock().await;
        Ok(g.bookings
            .values()
            .filter(|b| b.calendar_id == calendar_id && in_window(b, &window))
            .cloned()
            .collect())
    }
    async fn bookings_for_staff(
        &self,
        staff_id: &str,
        window: Interval,
    ) -> Result<Vec<BookingRecord>> {
        let g = self.inner.lock().await;
        Ok(g.bookings
            .values()
            .filter(|b| b.staff_ids.iter().any(|s| s == staff_id) && in_window(b, &window))
            .cloned()
            .collect())
    }

    async fn put_series(&self, s: &Series) -> Result<()> {
        self.inner.lock().await.series.insert(s.id, s.clone());
        Ok(())
    }
    async fn get_series(&self, id: Uuid) -> Result<Option<Series>> {
        Ok(self.inner.lock().await.series.get(&id).cloned())
    }

    async fn put_unassigned(&self, r: &UnassignedRequest) -> Result<()> {
        self.inner.lock().await.unassigned.insert(r.id, r.clone());
        Ok(())
    }
    async fn get_unassigned(&self, id: Uuid) -> Result<Option<UnassignedRequest>> {
        Ok(self.inner.lock().await.unassigned.get(&id).cloned())
    }
    async fn list_unassigned(
        &self,
        calendar_id: &str,
        open_only: bool,
    ) -> Result<Vec<UnassignedRequest>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .unassigned
            .values()
            .filter(|r| {
                r.calendar_id == calendar_id && (!open_only || r.status == UnassignedStatus::Open)
            })
            .cloned()
            .collect();
        v.sort_by_key(|r| r.created_at);
        Ok(v)
    }

    async fn get_idempotent(
        &self,
        tenant_id: &str,
        key: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(self
            .inner
            .lock()
            .await
            .idem
            .get(&(tenant_id.to_string(), key.to_string()))
            .cloned())
    }
    async fn put_idempotent(
        &self,
        tenant_id: &str,
        key: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        self.inner
            .lock()
            .await
            .idem
            .insert((tenant_id.to_string(), key.to_string()), value.clone());
        Ok(())
    }

    async fn put_api_key(&self, k: &ApiKey) -> Result<()> {
        self.inner.lock().await.keys.insert(k.id, k.clone());
        Ok(())
    }
    async fn api_key_by_hash(&self, hash: &str) -> Result<Option<ApiKey>> {
        Ok(self
            .inner
            .lock()
            .await
            .keys
            .values()
            .find(|k| k.hash == hash)
            .cloned())
    }
    async fn list_api_keys(&self, tenant_id: &str) -> Result<Vec<ApiKey>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .keys
            .values()
            .filter(|k| k.tenant_id == tenant_id)
            .cloned()
            .collect();
        v.sort_by_key(|k| k.created_at);
        Ok(v)
    }
    async fn get_api_key(&self, id: Uuid) -> Result<Option<ApiKey>> {
        Ok(self.inner.lock().await.keys.get(&id).cloned())
    }
    async fn touch_api_key(&self, id: Uuid, at: DateTime<Utc>) -> Result<()> {
        if let Some(k) = self.inner.lock().await.keys.get_mut(&id) {
            k.last_used_at = Some(at);
        }
        Ok(())
    }

    async fn put_webhook(&self, w: &WebhookEndpoint) -> Result<()> {
        self.inner.lock().await.webhooks.insert(w.id, w.clone());
        Ok(())
    }
    async fn get_webhook(&self, id: Uuid) -> Result<Option<WebhookEndpoint>> {
        Ok(self.inner.lock().await.webhooks.get(&id).cloned())
    }
    async fn list_webhooks(&self, tenant_id: &str) -> Result<Vec<WebhookEndpoint>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .webhooks
            .values()
            .filter(|w| w.tenant_id == tenant_id)
            .cloned()
            .collect();
        v.sort_by_key(|w| w.created_at);
        Ok(v)
    }
    async fn delete_webhook(&self, id: Uuid) -> Result<()> {
        self.inner.lock().await.webhooks.remove(&id);
        Ok(())
    }
    async fn put_delivery(&self, d: &WebhookDelivery) -> Result<()> {
        self.inner.lock().await.deliveries.insert(d.id, d.clone());
        Ok(())
    }
    async fn get_delivery(&self, id: Uuid) -> Result<Option<WebhookDelivery>> {
        Ok(self.inner.lock().await.deliveries.get(&id).cloned())
    }
    async fn take_due_deliveries(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<WebhookDelivery>> {
        let mut g = self.inner.lock().await;
        let mut due: Vec<_> = g
            .deliveries
            .values()
            .filter(|d| d.status == DeliveryStatus::Pending && d.next_attempt_at <= now)
            .cloned()
            .collect();
        due.sort_by_key(|d| d.next_attempt_at);
        due.truncate(limit as usize);
        for d in &due {
            if let Some(x) = g.deliveries.get_mut(&d.id) {
                x.next_attempt_at = now + Duration::minutes(2); // lease
            }
        }
        Ok(due)
    }
    async fn list_deliveries(&self, endpoint_id: Uuid, limit: u32) -> Result<Vec<WebhookDelivery>> {
        let g = self.inner.lock().await;
        let mut v: Vec<_> = g
            .deliveries
            .values()
            .filter(|d| d.endpoint_id == endpoint_id)
            .cloned()
            .collect();
        v.sort_by_key(|d| std::cmp::Reverse(d.created_at));
        v.truncate(limit as usize);
        Ok(v)
    }

    async fn put_feed(&self, f: &FeedToken) -> Result<()> {
        self.inner.lock().await.feeds.insert(f.id, f.clone());
        Ok(())
    }
    async fn feed_by_hash(&self, hash: &str) -> Result<Option<FeedToken>> {
        Ok(self
            .inner
            .lock()
            .await
            .feeds
            .values()
            .find(|f| f.token_hash == hash)
            .cloned())
    }
    async fn list_feeds(&self, tenant_id: &str) -> Result<Vec<FeedToken>> {
        let g = self.inner.lock().await;
        Ok(g.feeds
            .values()
            .filter(|f| f.tenant_id == tenant_id)
            .cloned()
            .collect())
    }
    async fn get_feed(&self, id: Uuid) -> Result<Option<FeedToken>> {
        Ok(self.inner.lock().await.feeds.get(&id).cloned())
    }
}

/// A booking falls in a window by its time, or by its dates for date-range bookings.
pub(crate) fn in_window(b: &BookingRecord, w: &Interval) -> bool {
    if let (Some(s), Some(e)) = (b.starts_at, b.ends_at) {
        return Interval::new(s, e.max(s)).overlaps(w) || (s == e && s >= w.start && s < w.end);
    }
    if let (Some(sd), Some(ed)) = (b.start_date, b.end_date) {
        let s = sd.and_hms_opt(0, 0, 0).unwrap().and_utc();
        let e = ed.and_hms_opt(23, 59, 59).unwrap().and_utc();
        return s < w.end && w.start < e;
    }
    false
}
