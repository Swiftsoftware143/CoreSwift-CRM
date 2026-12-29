#![allow(dead_code)]
//! Test doubles: a fake CoreSwift CRM that records every call, and a clock tests can move.

use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use flow_canvas::host::*;
use flow_canvas::model::*;
use flow_canvas::nodes::NodeKind;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct CrmState {
    pub contacts: HashMap<(String, String), Contact>,
    pub emails: Vec<(String, EmailRequest)>,
    pub tasks: Vec<TaskRequest>,
    pub notes: Vec<String>,
    pub fail_emails: u32,
    pub cap: Option<CapDecision>,
}

#[derive(Default, Clone)]
pub struct FakeCrm {
    pub s: Arc<Mutex<CrmState>>,
}

impl FakeCrm {
    pub fn with_contact(self, tenant: &str, c: Contact) -> Self {
        self.s.lock().unwrap().contacts.insert((tenant.into(), c.id.clone()), c);
        self
    }
    pub fn emails(&self) -> Vec<(String, EmailRequest)> {
        self.s.lock().unwrap().emails.clone()
    }
    pub fn contact_now(&self, tenant: &str, id: &str) -> Contact {
        self.s.lock().unwrap().contacts[&(tenant.to_string(), id.to_string())].clone()
    }
    fn edit(&self, tenant: &str, id: &str, f: impl FnOnce(&mut Contact)) -> HostResult<()> {
        let mut s = self.s.lock().unwrap();
        let c = s.contacts.get_mut(&(tenant.to_string(), id.to_string())).ok_or_else(|| HostError::fatal("no contact"))?;
        f(c);
        Ok(())
    }
}

#[async_trait]
impl CrmHost for FakeCrm {
    async fn contact(&self, tenant: &str, id: &str) -> HostResult<Option<Contact>> {
        Ok(self.s.lock().unwrap().contacts.get(&(tenant.to_string(), id.to_string())).cloned())
    }
    async fn add_tag(&self, tenant: &str, id: &str, tag: &str) -> HostResult<()> {
        self.edit(tenant, id, |c| {
            if !c.has_tag(tag) {
                c.tags.push(tag.into())
            }
        })
    }
    async fn remove_tag(&self, tenant: &str, id: &str, tag: &str) -> HostResult<()> {
        self.edit(tenant, id, |c| c.tags.retain(|t| t != tag))
    }
    async fn set_field(&self, tenant: &str, id: &str, field: &str, value: &str) -> HostResult<()> {
        self.edit(tenant, id, |c| {
            c.fields.insert(field.into(), serde_json::Value::String(value.into()));
        })
    }
    async fn move_deal_stage(&self, _: &str, _: &str, _: &str, _: &str) -> HostResult<()> {
        Ok(())
    }
    async fn create_task(&self, _: &str, req: TaskRequest) -> HostResult<String> {
        self.s.lock().unwrap().tasks.push(req);
        Ok("task1".into())
    }
    async fn assign_owner(&self, tenant: &str, id: &str, user: Option<&str>, _group: Option<&str>) -> HostResult<String> {
        let o = user.unwrap_or("rr-user").to_string();
        let o2 = o.clone();
        self.edit(tenant, id, |c| c.owner_id = Some(o2))?;
        Ok(o)
    }
    async fn notify(&self, _: &str, _: &[String], _: &str, msg: &str) -> HostResult<()> {
        self.s.lock().unwrap().notes.push(msg.into());
        Ok(())
    }
    async fn send_email(&self, tenant: &str, req: EmailRequest) -> HostResult<String> {
        let mut s = self.s.lock().unwrap();
        if s.fail_emails > 0 {
            s.fail_emails -= 1;
            return Err(HostError::retryable("mailer timeout"));
        }
        s.emails.push((tenant.into(), req));
        Ok(format!("m{}", s.emails.len()))
    }
    async fn message_cap(&self, _: &str, _: &str, _: Channel, _: bool) -> HostResult<CapDecision> {
        Ok(self.s.lock().unwrap().cap.clone().unwrap_or(CapDecision::Allow))
    }
    async fn calendar_link(&self, _: &str, id: &str) -> HostResult<Option<String>> {
        Ok(Some(format!("https://book.example.com/{id}")))
    }
    async fn contacts_with_date(&self, tenant: &str, field: &str, date: NaiveDate, yearly: bool) -> HostResult<Vec<String>> {
        let s = self.s.lock().unwrap();
        Ok(s.contacts
            .iter()
            .filter(|((t, _), _)| t == tenant)
            .filter(|(_, c)| {
                c.fields.get(field).and_then(|v| v.as_str()).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|d| {
                    if yearly {
                        chrono::Datelike::month(&d) == chrono::Datelike::month(&date) && chrono::Datelike::day(&d) == chrono::Datelike::day(&date)
                    } else {
                        d == date
                    }
                }) == Some(true)
            })
            .map(|((_, id), _)| id.clone())
            .collect())
    }
    async fn lookup(&self, _: &str, kind: LookupKind, _: Option<&str>) -> HostResult<Vec<LookupItem>> {
        Ok(match kind {
            LookupKind::Tags => vec![LookupItem { id: "vip".into(), name: "vip".into(), hint: None }],
            LookupKind::Calendars => vec![LookupItem { id: "cal1".into(), name: "Consults".into(), hint: None }],
            _ => vec![],
        })
    }
    async fn tenant_timezone(&self, _: &str) -> HostResult<Option<String>> {
        Ok(Some("America/New_York".into()))
    }
}

pub struct ManualClock(pub Mutex<DateTime<Utc>>);
impl ManualClock {
    pub fn at(y: i32, m: u32, d: u32, h: u32) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap())))
    }
    pub fn advance(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
}
impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

pub fn contact(id: &str) -> Contact {
    Contact { id: id.into(), first_name: Some("Ana".into()), email: Some(format!("{id}@example.com")), phone: Some("+15555550101".into()), ..Default::default() }
}

pub fn node(id: &str, config: NodeKind) -> Node {
    Node { id: id.into(), label: None, position: Position::default(), note: None, config }
}

pub fn edge(from: &str, port: &str, to: &str) -> Edge {
    Edge { id: format!("{from}-{port}-{to}"), from: from.into(), port: port.into(), to: to.into() }
}
