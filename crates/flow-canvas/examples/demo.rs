//! Try the canvas on your own machine with no database and no real sending:
//!   cargo run --example demo   then open http://127.0.0.1:3900/automations/canvas
//! Uses the in-memory store and a pretend CRM that only prints what it would do.

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use axum::Router;
use chrono::NaiveDate;
use flow_canvas::api::CanvasUser;
use flow_canvas::host::*;
use flow_canvas::store::MemoryStore;
use flow_canvas::templates::TemplateLibrary;
use flow_canvas::{Canvas, EngineConfig, Integrations};
use std::sync::Arc;

struct DemoCrm;

fn item(id: &str, name: &str) -> LookupItem {
    LookupItem { id: id.into(), name: name.into(), hint: None }
}

#[async_trait]
impl CrmHost for DemoCrm {
    async fn contact(&self, _: &str, id: &str) -> HostResult<Option<Contact>> {
        Ok(Some(Contact { id: id.into(), first_name: Some("Demo".into()), email: Some("demo@example.invalid".into()), phone: Some("+15555550100".into()), ..Default::default() }))
    }
    async fn add_tag(&self, _: &str, c: &str, t: &str) -> HostResult<()> {
        println!("[demo] tag {t} on {c}");
        Ok(())
    }
    async fn remove_tag(&self, _: &str, c: &str, t: &str) -> HostResult<()> {
        println!("[demo] untag {t} on {c}");
        Ok(())
    }
    async fn set_field(&self, _: &str, c: &str, f: &str, v: &str) -> HostResult<()> {
        println!("[demo] {c}.{f} = {v}");
        Ok(())
    }
    async fn move_deal_stage(&self, _: &str, _: &str, _: &str, _: &str) -> HostResult<()> {
        Ok(())
    }
    async fn create_task(&self, _: &str, r: TaskRequest) -> HostResult<String> {
        println!("[demo] task {}", r.title);
        Ok("t".into())
    }
    async fn assign_owner(&self, _: &str, _: &str, u: Option<&str>, _: Option<&str>) -> HostResult<String> {
        Ok(u.unwrap_or("u1").into())
    }
    async fn notify(&self, _: &str, _: &[String], _: &str, m: &str) -> HostResult<()> {
        println!("[demo] notify {m}");
        Ok(())
    }
    async fn send_email(&self, _: &str, r: EmailRequest) -> HostResult<String> {
        println!("[demo] would email: {}", r.subject);
        Ok("m".into())
    }
    async fn message_cap(&self, _: &str, _: &str, _: Channel, _: bool) -> HostResult<CapDecision> {
        Ok(CapDecision::Allow)
    }
    async fn calendar_link(&self, _: &str, id: &str) -> HostResult<Option<String>> {
        Ok(Some(format!("https://example.invalid/book/{id}")))
    }
    async fn contacts_with_date(&self, _: &str, _: &str, _: NaiveDate, _: bool) -> HostResult<Vec<String>> {
        Ok(vec![])
    }
    async fn lookup(&self, _: &str, kind: LookupKind, _: Option<&str>) -> HostResult<Vec<LookupItem>> {
        Ok(match kind {
            LookupKind::Tags => vec![item("new lead", "new lead"), item("customer", "customer"), item("vip", "vip")],
            LookupKind::Calendars => vec![item("cal_consult", "Free consultation"), item("cal_cleaning", "Cleaning")],
            LookupKind::Forms => vec![item("form_contact", "Contact us")],
            LookupKind::Users => vec![item("u1", "Alex"), item("u2", "Jordan")],
            LookupKind::Groups => vec![item("g_front", "Front desk")],
            LookupKind::DateFields => vec![item("birthday", "Birthday"), item("last_activity_at", "Last activity")],
            LookupKind::Pipelines => vec![item("p_sales", "Sales")],
            LookupKind::Stages => vec![item("s_quote", "Quote sent"), item("s_won", "Won")],
            _ => vec![],
        })
    }
    async fn tenant_timezone(&self, _: &str) -> HostResult<Option<String>> {
        Ok(Some("America/New_York".into()))
    }
}

#[tokio::main]
async fn main() {
    let canvas = Canvas::new(Arc::new(MemoryStore::new()), Integrations::new(Arc::new(DemoCrm)), EngineConfig::default(), TemplateLibrary::builtin().expect("templates"));
    let _worker = canvas.spawn_worker(std::time::Duration::from_secs(5));
    let app = Router::new()
        .nest("/api/automations", canvas.api_router())
        .nest("/automations/canvas", canvas.ui_router("/api/automations", "/automations/canvas"))
        // Stands in for CoreSwift's sign-in: every request is the demo account.
        .layer(axum::middleware::from_fn(|mut req: Request<Body>, next: axum::middleware::Next| async move {
            req.extensions_mut().insert(CanvasUser { tenant_id: "demo".into(), user_id: "u1".into(), can_edit: true, is_admin: true });
            next.run(req).await
        }));
    let addr = std::env::var("DEMO_ADDR").unwrap_or_else(|_| "127.0.0.1:3900".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    println!("Open http://{addr}/automations/canvas");
    axum::serve(listener, app).await.expect("serve");
}
