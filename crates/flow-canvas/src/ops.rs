//! Flow lifecycle shared by the API and the importer: save, publish, switch on/off, delete.

use chrono::Utc;
use uuid::Uuid;

use crate::model::*;
use crate::store::{FlowStore, StoreError};
use crate::templates::never_say;
use crate::validate::{validate, Report, ValidateOptions};

#[derive(Debug, thiserror::Error)]
pub enum OpError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("This automation has problems to fix before it can be published.")]
    Invalid(Report),
    #[error("{0}")]
    Refused(String),
}

pub async fn check(store: &dyn FlowStore, tenant: &str, graph: &Graph) -> Result<Report, OpError> {
    let profile = store.brand_profile(tenant).await?;
    let ns = never_say(&profile);
    Ok(validate(graph, &ValidateOptions { never_say: &ns, ..Default::default() }))
}

/// Copies the draft into a new version. Does not switch the flow on.
pub async fn publish(store: &dyn FlowStore, tenant: &str, id: Uuid, user: Option<String>) -> Result<(Flow, Report), OpError> {
    let mut flow = store.get_flow(tenant, id).await?;
    if flow.status == FlowStatus::Archived {
        return Err(OpError::Refused("This automation was deleted.".into()));
    }
    let report = check(store, tenant, &flow.draft).await?;
    if !report.ok {
        return Err(OpError::Invalid(report));
    }
    let next = flow.published_version.unwrap_or(0) + 1;
    store
        .insert_version(&FlowVersion {
            flow_id: flow.id,
            tenant_id: tenant.into(),
            version: next,
            graph: flow.draft.clone(),
            settings: flow.settings.clone(),
            published_by: user,
            published_at: Utc::now(),
        })
        .await?;
    flow.status = FlowStatus::Published;
    flow.published_version = Some(next);
    let rev = flow.revision;
    let flow = store.save_flow(&flow, rev).await?;
    Ok((flow, report))
}

/// Switches a published flow on or off. Contacts already in it pause while it's off.
pub async fn set_enabled(store: &dyn FlowStore, tenant: &str, id: Uuid, on: bool) -> Result<Flow, OpError> {
    let mut flow = store.get_flow(tenant, id).await?;
    if on && (flow.status != FlowStatus::Published || flow.published_version.is_none()) {
        return Err(OpError::Refused("Publish this automation before turning it on.".into()));
    }
    if flow.enabled == on {
        return Ok(flow);
    }
    flow.enabled = on;
    let rev = flow.revision;
    Ok(store.save_flow(&flow, rev).await?)
}

/// Deletes (archives) a flow and ends every open run in it.
pub async fn archive(store: &dyn FlowStore, tenant: &str, id: Uuid) -> Result<u64, OpError> {
    let mut flow = store.get_flow(tenant, id).await?;
    flow.enabled = false;
    flow.status = FlowStatus::Archived;
    let rev = flow.revision;
    store.save_flow(&flow, rev).await?;
    Ok(store.exit_open_enrollments(tenant, id, Utc::now()).await?)
}

pub async fn duplicate(store: &dyn FlowStore, tenant: &str, id: Uuid, user: Option<String>) -> Result<Flow, OpError> {
    let src = store.get_flow(tenant, id).await?;
    let mut f = Flow::new(tenant, &format!("{} (copy)", src.name), &src.automation_type, user);
    f.description = src.description.clone();
    f.draft = src.draft.clone();
    f.settings = src.settings.clone();
    f.template_key = src.template_key.clone();
    store.insert_flow(&f).await?;
    Ok(f)
}

/// Puts an older published version back into the draft (publish again to use it).
pub async fn restore_version(store: &dyn FlowStore, tenant: &str, id: Uuid, version: i32) -> Result<Flow, OpError> {
    let mut flow = store.get_flow(tenant, id).await?;
    let v = store.get_version(tenant, id, version).await?;
    flow.draft = v.graph;
    flow.settings = v.settings;
    let rev = flow.revision;
    Ok(store.save_flow(&flow, rev).await?)
}
