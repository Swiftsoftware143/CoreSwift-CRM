//! Postgres store (feature "postgres"). Uses the SQL in migrations/postgres.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};
use uuid::Uuid;

use crate::error::{CalError, Result};
use crate::model::*;
use crate::store::OptionsStore;
use crate::time::Interval;

/// Encrypts a webhook's signing secret at rest. The host app provides it (CoreSwift seals through
/// its own secret box, tenant-scoped, `key_version` beside it); without one the store keeps the
/// value as given (the crate's own tests).
pub trait SecretCipher: Send + Sync {
    fn seal(&self, tenant_id: &str, plaintext: &str) -> std::result::Result<String, String>;
    fn open(&self, tenant_id: &str, stored: &str) -> String;
}

pub struct PgStore {
    pool: PgPool,
    cipher: Option<Arc<dyn SecretCipher>>,
}

pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_calendar_options.sql",
        include_str!("../migrations/postgres/0001_calendar_options.sql"),
    ),
    (
        "0002_connect_apps.sql",
        include_str!("../migrations/postgres/0002_connect_apps.sql"),
    ),
];

fn db(e: sqlx::Error) -> CalError {
    CalError::Store(e.to_string())
}

fn to_json<T: Serialize>(v: &T) -> Result<Value> {
    serde_json::to_value(v).map_err(CalError::store)
}

fn from_json<T: DeserializeOwned>(row: &PgRow, col: &str) -> Result<T> {
    let v: Value = row.try_get(col).map_err(db)?;
    serde_json::from_value(v).map_err(CalError::store)
}

fn is_overlap(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("23P01"))
}

fn status_str<T: Serialize>(s: &T) -> String {
    serde_json::to_value(s)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

impl PgStore {
    pub fn new(pool: PgPool) -> Self {
        PgStore { pool, cipher: None }
    }

    /// The store CoreSwift uses: webhook signing secrets are sealed at rest by `cipher`.
    pub fn with_cipher(pool: PgPool, cipher: Arc<dyn SecretCipher>) -> Self {
        PgStore {
            pool,
            cipher: Some(cipher),
        }
    }

    /// Seal a webhook signing secret for storage (fails closed when the host's cipher refuses).
    fn seal_secret(&self, tenant_id: &str, plain: &str) -> Result<String> {
        match &self.cipher {
            Some(c) => c.seal(tenant_id, plain).map_err(CalError::Store),
            None => Ok(plain.to_string()),
        }
    }

    /// Runs both migrations. They use IF NOT EXISTS, so running again is harmless. If CoreSwift
    /// keeps its own sqlx migrations folder, copy the files there instead (see INSTALL.md).
    pub async fn migrate(&self) -> Result<()> {
        for (_, sql) in MIGRATIONS {
            sqlx::raw_sql(*sql).execute(&self.pool).await.map_err(db)?;
        }
        Ok(())
    }

    fn claim_row(r: &PgRow) -> Result<Claim> {
        let status: String = r.try_get("status").map_err(db)?;
        let slot: i32 = r.try_get("slot").map_err(db)?;
        Ok(Claim {
            id: r.try_get("id").map_err(db)?,
            hold_ref: r.try_get("hold_ref").map_err(db)?,
            slot: slot as u32,
            staff_id: r.try_get("staff_id").map_err(db)?,
            calendar_id: r.try_get("calendar_id").map_err(db)?,
            interval: Interval::new(r.try_get("s").map_err(db)?, r.try_get("e").map_err(db)?),
            status: if status == "booked" {
                ClaimStatus::Booked
            } else {
                ClaimStatus::Held
            },
            expires_at: r.try_get("expires_at").map_err(db)?,
            booking_id: r.try_get("booking_id").map_err(db)?,
        })
    }

    /// Take a per-staff advisory lock (in sorted order) for the rest of the transaction. Concurrent
    /// claims for the same person then queue up instead of deadlocking inside the gist index;
    /// the exclusion constraint is still what guarantees no overlap.
    async fn lock_staff(
        tx: &mut Transaction<'_, Postgres>,
        ids: &[String],
    ) -> std::result::Result<(), sqlx::Error> {
        let mut ids: Vec<&String> = ids.iter().collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 7317))")
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }

    async fn insert_claims(
        tx: &mut Transaction<'_, Postgres>,
        reqs: &[ClaimRequest],
        hold: Uuid,
        status: &str,
        expires: Option<DateTime<Utc>>,
        booking: Option<&str>,
    ) -> std::result::Result<Option<String>, sqlx::Error> {
        for r in reqs {
            let res = sqlx::query(
                "INSERT INTO cal_staff_claims (id, hold_ref, slot, staff_id, calendar_id, during, status, expires_at, booking_id)
                 VALUES ($1, $2, $3, $4, $5, tstzrange($6, $7, '[)'), $8, $9, $10)",
            )
            .bind(Uuid::new_v4())
            .bind(hold)
            .bind(r.slot as i32)
            .bind(&r.staff_id)
            .bind(&r.calendar_id)
            .bind(r.interval.start)
            .bind(r.interval.end)
            .bind(status)
            .bind(expires)
            .bind(booking)
            .execute(&mut **tx)
            .await;
            match res {
                Ok(_) => {}
                Err(e) if is_overlap(&e) => return Ok(Some(r.staff_id.clone())),
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    fn api_key_row(r: &PgRow) -> Result<ApiKey> {
        let scopes: Vec<String> = r.try_get("scopes").map_err(db)?;
        Ok(ApiKey {
            id: r.try_get("id").map_err(db)?,
            tenant_id: r.try_get("tenant_id").map_err(db)?,
            name: r.try_get("name").map_err(db)?,
            prefix: r.try_get("prefix").map_err(db)?,
            hash: r.try_get("key_hash").map_err(db)?,
            scopes: scopes
                .iter()
                .filter_map(|s| serde_json::from_value(Value::String(s.clone())).ok())
                .collect(),
            created_at: r.try_get("created_at").map_err(db)?,
            last_used_at: r.try_get("last_used_at").map_err(db)?,
            revoked_at: r.try_get("revoked_at").map_err(db)?,
        })
    }

    fn webhook_row(&self, r: &PgRow) -> Result<WebhookEndpoint> {
        let tenant_id: String = r.try_get("tenant_id").map_err(db)?;
        let stored: String = r.try_get("secret").map_err(db)?;
        let secret = match &self.cipher {
            Some(c) => c.open(&tenant_id, &stored),
            None => stored,
        };
        Ok(WebhookEndpoint {
            id: r.try_get("id").map_err(db)?,
            tenant_id,
            url: r.try_get("url").map_err(db)?,
            secret,
            events: r.try_get("events").map_err(db)?,
            active: r.try_get("active").map_err(db)?,
            created_at: r.try_get("created_at").map_err(db)?,
        })
    }

    fn delivery_row(r: &PgRow) -> Result<WebhookDelivery> {
        let status: String = r.try_get("status").map_err(db)?;
        let attempts: i32 = r.try_get("attempts").map_err(db)?;
        let last_status: Option<i32> = r.try_get("last_status").map_err(db)?;
        Ok(WebhookDelivery {
            id: r.try_get("id").map_err(db)?,
            endpoint_id: r.try_get("endpoint_id").map_err(db)?,
            tenant_id: r.try_get("tenant_id").map_err(db)?,
            event_id: r.try_get("event_id").map_err(db)?,
            event_type: r.try_get("event_type").map_err(db)?,
            payload: r.try_get("payload").map_err(db)?,
            status: match status.as_str() {
                "delivered" => DeliveryStatus::Delivered,
                "dead" => DeliveryStatus::Dead,
                _ => DeliveryStatus::Pending,
            },
            attempts: attempts as u32,
            next_attempt_at: r.try_get("next_attempt_at").map_err(db)?,
            last_status: last_status.map(|c| c as u16),
            last_error: r.try_get("last_error").map_err(db)?,
            created_at: r.try_get("created_at").map_err(db)?,
            delivered_at: r.try_get("delivered_at").map_err(db)?,
        })
    }

    fn feed_row(r: &PgRow) -> Result<FeedToken> {
        Ok(FeedToken {
            id: r.try_get("id").map_err(db)?,
            tenant_id: r.try_get("tenant_id").map_err(db)?,
            target: from_json(r, "target")?,
            token_hash: r.try_get("token_hash").map_err(db)?,
            created_at: r.try_get("created_at").map_err(db)?,
            revoked_at: r.try_get("revoked_at").map_err(db)?,
        })
    }
}

#[async_trait]
impl OptionsStore for PgStore {
    async fn get_options(&self, calendar_id: &str) -> Result<Option<CalendarOptions>> {
        let r = sqlx::query("SELECT data FROM cal_options WHERE calendar_id = $1")
            .bind(calendar_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }
    async fn put_options(&self, o: &CalendarOptions) -> Result<()> {
        sqlx::query("INSERT INTO cal_options (calendar_id, data, updated_at) VALUES ($1, $2, now()) ON CONFLICT (calendar_id) DO UPDATE SET data = EXCLUDED.data, updated_at = now()")
            .bind(&o.calendar_id)
            .bind(to_json(o)?)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn get_staff(&self, id: &str) -> Result<Option<StaffMember>> {
        let r = sqlx::query("SELECT data FROM cal_staff WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }
    async fn list_tenant_staff(&self, tenant_id: &str) -> Result<Vec<StaffMember>> {
        let rows =
            sqlx::query("SELECT data FROM cal_staff WHERE tenant_id = $1 ORDER BY data->>'name'")
                .bind(tenant_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter().map(|r| from_json(r, "data")).collect()
    }
    async fn upsert_staff(&self, s: &StaffMember) -> Result<()> {
        sqlx::query("INSERT INTO cal_staff (id, tenant_id, data, created_at) VALUES ($1, $2, $3, $4) ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data")
            .bind(&s.id)
            .bind(&s.tenant_id)
            .bind(to_json(s)?)
            .bind(s.created_at)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn link_staff(&self, l: &StaffLink) -> Result<()> {
        sqlx::query("INSERT INTO cal_staff_links (calendar_id, staff_id, priority, active) VALUES ($1, $2, $3, $4) ON CONFLICT (calendar_id, staff_id) DO UPDATE SET priority = EXCLUDED.priority, active = EXCLUDED.active")
            .bind(&l.calendar_id)
            .bind(&l.staff_id)
            .bind(l.priority)
            .bind(l.active)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn unlink_staff(&self, calendar_id: &str, staff_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM cal_staff_links WHERE calendar_id = $1 AND staff_id = $2")
            .bind(calendar_id)
            .bind(staff_id)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn list_calendar_staff(&self, calendar_id: &str) -> Result<Vec<CalendarStaff>> {
        let rows = sqlx::query(
            "SELECT s.data, l.calendar_id, l.staff_id, l.priority, l.active FROM cal_staff_links l JOIN cal_staff s ON s.id = l.staff_id
             WHERE l.calendar_id = $1 ORDER BY l.priority, l.staff_id",
        )
        .bind(calendar_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter()
            .map(|r| {
                Ok(CalendarStaff {
                    staff: from_json(r, "data")?,
                    link: StaffLink {
                        calendar_id: r.try_get("calendar_id").map_err(db)?,
                        staff_id: r.try_get("staff_id").map_err(db)?,
                        priority: r.try_get("priority").map_err(db)?,
                        active: r.try_get("active").map_err(db)?,
                    },
                })
            })
            .collect()
    }

    async fn list_services(&self, calendar_id: &str) -> Result<Vec<Service>> {
        let rows = sqlx::query("SELECT data FROM cal_services WHERE calendar_id = $1 ORDER BY (data->>'sort_order')::int, data->>'name'")
            .bind(calendar_id)
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        rows.iter().map(|r| from_json(r, "data")).collect()
    }
    async fn get_service(&self, id: &str) -> Result<Option<Service>> {
        let r = sqlx::query("SELECT data FROM cal_services WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }
    async fn upsert_service(&self, s: &Service) -> Result<()> {
        sqlx::query("INSERT INTO cal_services (id, calendar_id, data) VALUES ($1, $2, $3) ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data")
            .bind(&s.id)
            .bind(&s.calendar_id)
            .bind(to_json(s)?)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn delete_service(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM cal_services WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn staff_claims(
        &self,
        staff_ids: &[String],
        w: Interval,
        now: DateTime<Utc>,
    ) -> Result<Vec<Claim>> {
        let rows = sqlx::query(
            "SELECT id, hold_ref, slot, staff_id, calendar_id, lower(during) AS s, upper(during) AS e, status, expires_at, booking_id
             FROM cal_staff_claims
             WHERE staff_id = ANY($1) AND during && tstzrange($2, $3, '[)')
               AND (status = 'booked' OR expires_at IS NULL OR expires_at > $4)",
        )
        .bind(staff_ids)
        .bind(w.start)
        .bind(w.end)
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter().map(Self::claim_row).collect()
    }

    async fn claim(
        &self,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
        hold_until: DateTime<Utc>,
    ) -> Result<ClaimResult> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> = reqs.iter().map(|r| r.staff_id.clone()).collect();
        Self::lock_staff(&mut tx, &ids).await.map_err(db)?;
        sqlx::query("DELETE FROM cal_staff_claims WHERE status = 'held' AND expires_at <= $1 AND staff_id = ANY($2)")
            .bind(now)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let hold = Uuid::new_v4();
        match Self::insert_claims(&mut tx, reqs, hold, "held", Some(hold_until), None)
            .await
            .map_err(db)?
        {
            Some(staff_id) => {
                tx.rollback().await.map_err(db)?;
                Ok(ClaimResult::Conflict { staff_id })
            }
            None => {
                tx.commit().await.map_err(db)?;
                Ok(ClaimResult::Held(hold))
            }
        }
    }

    async fn confirm_claims(&self, hold_ref: Uuid, bookings: &[(u32, String)]) -> Result<()> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        // The status update re-checks the exclusion constraint, so it queues behind the same
        // per-staff locks as new claims.
        let staff: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT staff_id FROM cal_staff_claims WHERE hold_ref = $1",
        )
        .bind(hold_ref)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        Self::lock_staff(&mut tx, &staff).await.map_err(db)?;
        for (slot, booking) in bookings {
            sqlx::query("UPDATE cal_staff_claims SET status = 'booked', expires_at = NULL, booking_id = $3 WHERE hold_ref = $1 AND slot = $2")
                .bind(hold_ref)
                .bind(*slot as i32)
                .bind(booking)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        sqlx::query("DELETE FROM cal_staff_claims WHERE hold_ref = $1 AND status = 'held'")
            .bind(hold_ref)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    async fn release_hold(&self, hold_ref: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM cal_staff_claims WHERE hold_ref = $1 AND status = 'held'")
            .bind(hold_ref)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn release_booking(&self, booking_id: &str) -> Result<()> {
        sqlx::query("DELETE FROM cal_staff_claims WHERE booking_id = $1")
            .bind(booking_id)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn move_booking_claims(
        &self,
        booking_id: &str,
        reqs: &[ClaimRequest],
        now: DateTime<Utc>,
    ) -> Result<ClaimResult> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> = reqs.iter().map(|r| r.staff_id.clone()).collect();
        Self::lock_staff(&mut tx, &ids).await.map_err(db)?;
        sqlx::query("DELETE FROM cal_staff_claims WHERE status = 'held' AND expires_at <= $1 AND staff_id = ANY($2)")
            .bind(now)
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("DELETE FROM cal_staff_claims WHERE booking_id = $1")
            .bind(booking_id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let hold = Uuid::new_v4();
        match Self::insert_claims(&mut tx, reqs, hold, "booked", None, Some(booking_id))
            .await
            .map_err(db)?
        {
            Some(staff_id) => {
                tx.rollback().await.map_err(db)?;
                Ok(ClaimResult::Conflict { staff_id })
            }
            None => {
                tx.commit().await.map_err(db)?;
                Ok(ClaimResult::Held(hold))
            }
        }
    }

    async fn rr_last_assigned(&self, calendar_id: &str) -> Result<HashMap<String, DateTime<Utc>>> {
        let rows = sqlx::query(
            "SELECT staff_id, last_assigned_at FROM cal_rr_state WHERE calendar_id = $1",
        )
        .bind(calendar_id)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter()
            .map(|r| {
                Ok((
                    r.try_get("staff_id").map_err(db)?,
                    r.try_get("last_assigned_at").map_err(db)?,
                ))
            })
            .collect()
    }
    async fn rr_touch(&self, calendar_id: &str, staff_id: &str, at: DateTime<Utc>) -> Result<()> {
        sqlx::query(
            "INSERT INTO cal_rr_state (calendar_id, staff_id, last_assigned_at) VALUES ($1, $2, $3)
             ON CONFLICT (calendar_id, staff_id) DO UPDATE SET last_assigned_at = GREATEST(EXCLUDED.last_assigned_at, cal_rr_state.last_assigned_at + interval '1 microsecond')",
        )
        .bind(calendar_id)
        .bind(staff_id)
        .bind(at)
        .execute(&self.pool)
        .await
        .map_err(db)?;
        Ok(())
    }

    async fn put_booking(&self, b: &BookingRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO cal_bookings (id, tenant_id, calendar_id, status, starts_at, ends_at, start_date, end_date, staff_ids, series_id, data, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
             ON CONFLICT (id) DO UPDATE SET status = EXCLUDED.status, starts_at = EXCLUDED.starts_at, ends_at = EXCLUDED.ends_at,
               start_date = EXCLUDED.start_date, end_date = EXCLUDED.end_date, staff_ids = EXCLUDED.staff_ids, data = EXCLUDED.data, updated_at = EXCLUDED.updated_at",
        )
        .bind(&b.id)
        .bind(&b.tenant_id)
        .bind(&b.calendar_id)
        .bind(status_str(&b.status))
        .bind(b.starts_at)
        .bind(b.ends_at)
        .bind(b.start_date)
        .bind(b.end_date)
        .bind(&b.staff_ids)
        .bind(b.series_id)
        .bind(to_json(b)?)
        .bind(b.updated_at)
        .execute(&self.pool)
        .await
        .map_err(db)?;
        Ok(())
    }
    async fn get_booking(&self, id: &str) -> Result<Option<BookingRecord>> {
        let r = sqlx::query("SELECT data FROM cal_bookings WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }
    async fn bookings_for_calendar(
        &self,
        calendar_id: &str,
        w: Interval,
    ) -> Result<Vec<BookingRecord>> {
        let rows = sqlx::query(
            "SELECT data FROM cal_bookings WHERE calendar_id = $1 AND (
               (starts_at IS NOT NULL AND starts_at < $3 AND COALESCE(ends_at, starts_at) >= $2)
               OR (start_date IS NOT NULL AND start_date <= $3::date AND end_date >= $2::date))
             ORDER BY starts_at NULLS LAST, start_date",
        )
        .bind(calendar_id)
        .bind(w.start)
        .bind(w.end)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter().map(|r| from_json(r, "data")).collect()
    }
    async fn bookings_for_staff(&self, staff_id: &str, w: Interval) -> Result<Vec<BookingRecord>> {
        let rows = sqlx::query(
            "SELECT data FROM cal_bookings WHERE $1 = ANY(staff_ids) AND (
               (starts_at IS NOT NULL AND starts_at < $3 AND COALESCE(ends_at, starts_at) >= $2)
               OR (start_date IS NOT NULL AND start_date <= $3::date AND end_date >= $2::date))
             ORDER BY starts_at NULLS LAST, start_date",
        )
        .bind(staff_id)
        .bind(w.start)
        .bind(w.end)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter().map(|r| from_json(r, "data")).collect()
    }

    async fn put_series(&self, s: &Series) -> Result<()> {
        sqlx::query("INSERT INTO cal_series (id, tenant_id, calendar_id, data) VALUES ($1,$2,$3,$4) ON CONFLICT (id) DO UPDATE SET data = EXCLUDED.data")
            .bind(s.id)
            .bind(&s.tenant_id)
            .bind(&s.calendar_id)
            .bind(to_json(s)?)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn get_series(&self, id: Uuid) -> Result<Option<Series>> {
        let r = sqlx::query("SELECT data FROM cal_series WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }

    async fn put_unassigned(&self, u: &UnassignedRequest) -> Result<()> {
        sqlx::query("INSERT INTO cal_unassigned (id, tenant_id, calendar_id, status, created_at, data) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (id) DO UPDATE SET status = EXCLUDED.status, data = EXCLUDED.data")
            .bind(u.id)
            .bind(&u.tenant_id)
            .bind(&u.calendar_id)
            .bind(status_str(&u.status))
            .bind(u.created_at)
            .bind(to_json(u)?)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn get_unassigned(&self, id: Uuid) -> Result<Option<UnassignedRequest>> {
        let r = sqlx::query("SELECT data FROM cal_unassigned WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| from_json(&r, "data")).transpose()
    }
    async fn list_unassigned(
        &self,
        calendar_id: &str,
        open_only: bool,
    ) -> Result<Vec<UnassignedRequest>> {
        let rows = sqlx::query("SELECT data FROM cal_unassigned WHERE calendar_id = $1 AND ($2 = false OR status = 'open') ORDER BY created_at")
            .bind(calendar_id)
            .bind(open_only)
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        rows.iter().map(|r| from_json(r, "data")).collect()
    }

    async fn get_idempotent(&self, tenant_id: &str, key: &str) -> Result<Option<Value>> {
        let r =
            sqlx::query("SELECT response FROM cal_idempotency WHERE tenant_id = $1 AND key = $2")
                .bind(tenant_id)
                .bind(key)
                .fetch_optional(&self.pool)
                .await
                .map_err(db)?;
        r.map(|r| r.try_get("response").map_err(db)).transpose()
    }
    async fn put_idempotent(&self, tenant_id: &str, key: &str, v: &Value) -> Result<()> {
        sqlx::query("INSERT INTO cal_idempotency (tenant_id, key, response) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(tenant_id)
            .bind(key)
            .bind(v)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn put_api_key(&self, k: &ApiKey) -> Result<()> {
        let scopes: Vec<String> = k.scopes.iter().map(status_str).collect();
        sqlx::query(
            "INSERT INTO cal_api_keys (id, tenant_id, name, prefix, key_hash, scopes, created_at, last_used_at, revoked_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
             ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, scopes = EXCLUDED.scopes, last_used_at = EXCLUDED.last_used_at, revoked_at = EXCLUDED.revoked_at",
        )
        .bind(k.id)
        .bind(&k.tenant_id)
        .bind(&k.name)
        .bind(&k.prefix)
        .bind(&k.hash)
        .bind(&scopes)
        .bind(k.created_at)
        .bind(k.last_used_at)
        .bind(k.revoked_at)
        .execute(&self.pool)
        .await
        .map_err(db)?;
        Ok(())
    }
    async fn api_key_by_hash(&self, hash: &str) -> Result<Option<ApiKey>> {
        let r = sqlx::query("SELECT * FROM cal_api_keys WHERE key_hash = $1")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| Self::api_key_row(&r)).transpose()
    }
    async fn list_api_keys(&self, tenant_id: &str) -> Result<Vec<ApiKey>> {
        let rows =
            sqlx::query("SELECT * FROM cal_api_keys WHERE tenant_id = $1 ORDER BY created_at")
                .bind(tenant_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter().map(Self::api_key_row).collect()
    }
    async fn get_api_key(&self, id: Uuid) -> Result<Option<ApiKey>> {
        let r = sqlx::query("SELECT * FROM cal_api_keys WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| Self::api_key_row(&r)).transpose()
    }
    async fn touch_api_key(&self, id: Uuid, at: DateTime<Utc>) -> Result<()> {
        // At most one write a minute per key.
        sqlx::query("UPDATE cal_api_keys SET last_used_at = $2 WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < $2 - interval '1 minute')")
            .bind(id)
            .bind(at)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn put_webhook(&self, w: &WebhookEndpoint) -> Result<()> {
        sqlx::query(
            "INSERT INTO cal_webhooks (id, tenant_id, url, secret, events, active, created_at) VALUES ($1,$2,$3,$4,$5,$6,$7)
             ON CONFLICT (id) DO UPDATE SET url = EXCLUDED.url, events = EXCLUDED.events, active = EXCLUDED.active",
        )
        .bind(w.id)
        .bind(&w.tenant_id)
        .bind(&w.url)
        .bind(self.seal_secret(&w.tenant_id, &w.secret)?)
        .bind(&w.events)
        .bind(w.active)
        .bind(w.created_at)
        .execute(&self.pool)
        .await
        .map_err(db)?;
        Ok(())
    }
    async fn get_webhook(&self, id: Uuid) -> Result<Option<WebhookEndpoint>> {
        let r = sqlx::query("SELECT * FROM cal_webhooks WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.as_ref().map(|r| self.webhook_row(r)).transpose()
    }
    async fn list_webhooks(&self, tenant_id: &str) -> Result<Vec<WebhookEndpoint>> {
        let rows =
            sqlx::query("SELECT * FROM cal_webhooks WHERE tenant_id = $1 ORDER BY created_at")
                .bind(tenant_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter().map(|r| self.webhook_row(r)).collect()
    }
    async fn delete_webhook(&self, id: Uuid) -> Result<()> {
        sqlx::query("DELETE FROM cal_webhooks WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn put_delivery(&self, d: &WebhookDelivery) -> Result<()> {
        sqlx::query(
            "INSERT INTO cal_webhook_deliveries (id, endpoint_id, tenant_id, event_id, event_type, payload, status, attempts, next_attempt_at, last_status, last_error, created_at, delivered_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
             ON CONFLICT (id) DO UPDATE SET status = EXCLUDED.status, attempts = EXCLUDED.attempts, next_attempt_at = EXCLUDED.next_attempt_at,
               last_status = EXCLUDED.last_status, last_error = EXCLUDED.last_error, delivered_at = EXCLUDED.delivered_at",
        )
        .bind(d.id)
        .bind(d.endpoint_id)
        .bind(&d.tenant_id)
        .bind(d.event_id)
        .bind(&d.event_type)
        .bind(&d.payload)
        .bind(status_str(&d.status))
        .bind(d.attempts as i32)
        .bind(d.next_attempt_at)
        .bind(d.last_status.map(|c| c as i32))
        .bind(&d.last_error)
        .bind(d.created_at)
        .bind(d.delivered_at)
        .execute(&self.pool)
        .await
        .map_err(db)?;
        Ok(())
    }
    async fn get_delivery(&self, id: Uuid) -> Result<Option<WebhookDelivery>> {
        let r = sqlx::query("SELECT * FROM cal_webhook_deliveries WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| Self::delivery_row(&r)).transpose()
    }
    async fn take_due_deliveries(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<WebhookDelivery>> {
        // Lease the rows (push next_attempt_at out two minutes) so a second worker skips them.
        let rows = sqlx::query(
            "UPDATE cal_webhook_deliveries SET next_attempt_at = $2 WHERE id IN (
                SELECT id FROM cal_webhook_deliveries WHERE status = 'pending' AND next_attempt_at <= $1
                ORDER BY next_attempt_at LIMIT $3 FOR UPDATE SKIP LOCKED)
             RETURNING *",
        )
        .bind(now)
        .bind(now + Duration::minutes(2))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        rows.iter().map(Self::delivery_row).collect()
    }
    async fn list_deliveries(&self, endpoint_id: Uuid, limit: u32) -> Result<Vec<WebhookDelivery>> {
        let rows = sqlx::query("SELECT * FROM cal_webhook_deliveries WHERE endpoint_id = $1 ORDER BY created_at DESC LIMIT $2")
            .bind(endpoint_id)
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        rows.iter().map(Self::delivery_row).collect()
    }

    async fn put_feed(&self, f: &FeedToken) -> Result<()> {
        sqlx::query("INSERT INTO cal_feed_tokens (id, tenant_id, target, token_hash, created_at, revoked_at) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (id) DO UPDATE SET revoked_at = EXCLUDED.revoked_at")
            .bind(f.id)
            .bind(&f.tenant_id)
            .bind(to_json(&f.target)?)
            .bind(&f.token_hash)
            .bind(f.created_at)
            .bind(f.revoked_at)
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }
    async fn feed_by_hash(&self, hash: &str) -> Result<Option<FeedToken>> {
        let r = sqlx::query("SELECT * FROM cal_feed_tokens WHERE token_hash = $1")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| Self::feed_row(&r)).transpose()
    }
    async fn list_feeds(&self, tenant_id: &str) -> Result<Vec<FeedToken>> {
        let rows =
            sqlx::query("SELECT * FROM cal_feed_tokens WHERE tenant_id = $1 ORDER BY created_at")
                .bind(tenant_id)
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter().map(Self::feed_row).collect()
    }
    async fn get_feed(&self, id: Uuid) -> Result<Option<FeedToken>> {
        let r = sqlx::query("SELECT * FROM cal_feed_tokens WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        r.map(|r| Self::feed_row(&r)).transpose()
    }
}
