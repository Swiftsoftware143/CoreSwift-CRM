//! The two ANONYMOUS surfaces of the growth module: the prequalification form a prospect fills, and
//! the client report a shared link opens. Both are named in `auth::route_policy::PUBLIC_ROUTES`.
//!
//! The form is the only writer here. It resolves its workspace FROM THE FORM ROW (never from the
//! caller), writes a contact, applies the answer→tag map, and creates or moves the deal — so a
//! stranger can hand a workspace a lead and cannot name a different one.

use super::capture::{self, Attribution};
use super::report;
use crate::errors::AppError;
use crate::AppState;
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[derive(Debug, Deserialize)]
pub struct SubmitRequest {
    pub name: Option<String>,
    pub email: String,
    pub answers: Option<Value>,
    pub attribution: Option<Attribution>,
    /// The consent boxes (kanban t_7832c786): a ticked box is `true` (granted), a yes/no answered
    /// no is `false` (denied), an absent key is a box left empty (no event).
    #[serde(default)]
    pub consent: Option<crate::consent_capture::ConsentBoxes>,
}

fn answer_matches(answer: Option<&Value>, expected: &str) -> bool {
    match answer {
        Some(Value::String(s)) => s.eq_ignore_ascii_case(expected),
        Some(Value::Array(items)) => items.iter().any(|v| {
            v.as_str()
                .map(|s| s.eq_ignore_ascii_case(expected))
                .unwrap_or(false)
        }),
        _ => false,
    }
}

pub async fn prequal_get(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Response, AppError> {
    let row: Option<(Uuid, Uuid, String, Value, bool)> = sqlx::query_as(
        "SELECT id, tenant_id, title, questions, is_active FROM prequal_forms
         WHERE lower(slug) = lower($1)",
    )
    .bind(slug.trim())
    .fetch_optional(&state.db)
    .await?;
    let (form_id, tenant_id, title, questions, active) =
        row.ok_or_else(|| AppError::NotFound("This form does not exist".to_string()))?;
    if !active {
        return Err(AppError::NotFound("This form is switched off".to_string()));
    }
    if q.get("format").map(|v| v == "json").unwrap_or(false) {
        return Ok(Json(json!({"title": title, "questions": questions})).into_response());
    }

    // The form's legal text is INHERITED from the account legal library (fleet standard,
    // 2026-12-15): this row's override only (NULL = follow the account default). An admin /
    // portfolio account shows LINKs to the one shared page per document kind; every other account
    // opens the legal text as a POP-UP right here, so no page is generated per form/campaign.
    let overrides: Option<Value> =
        sqlx::query_scalar("SELECT legal_overrides FROM prequal_forms WHERE id = $1")
            .bind(form_id)
            .fetch_optional(&state.db)
            .await?
            .flatten();
    let legal_view =
        crate::legal_library::form_legal_view(&state.db, tenant_id, overrides.as_ref()).await?;
    let (legal_html, legal_script) =
        crate::legal_library::form_legal_html(&legal_view, slug.trim());
    // Landing-page footer + consent banner read the SAME resolver at request time (surface ->
    // item override -> account default -> sample), never a copy in this template.
    let landing_footer =
        crate::legal_library::landing_footer_html(&state.db, tenant_id, overrides.as_ref()).await?;
    let consent_banner =
        crate::legal_library::consent_banner_html(&state.db, tenant_id, overrides.as_ref()).await?;

    // CONSENT BOXES (kanban t_7832c786): the two sentences a person agrees to are the account's own
    // wording (one row per purpose, edited in one place). Both are UNTICKED: an unticked box sends
    // nothing at all (no event), only a tick is a grant.
    let mut consent_boxes = String::new();
    for purpose in crate::consent_capture::PURPOSES {
        let w = match crate::consent_capture::wording_for(&state.db, tenant_id, purpose).await {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e, purpose = %purpose, "prequal form: the consent wording could not be read; showing the starting sentence");
                crate::consent_capture::Wording {
                    purpose: purpose.to_string(),
                    text: crate::consent_capture::default_wording(purpose).to_string(),
                    version: crate::consent_capture::DEFAULT_VERSION.to_string(),
                    is_default: true,
                    updated_at: None,
                }
            }
        };
        consent_boxes.push_str(&format!(
            "<div class=\"consentbox\"><label class=\"cbx\" for=\"c_{p}\"><input type=\"checkbox\" id=\"c_{p}\" data-purpose=\"{p}\" data-wording-version=\"{v}\"><span>{t}</span></label></div>",
            p = purpose,
            v = esc(&w.version),
            t = esc(&w.text),
        ));
    }

    let mut body = String::new();
    if let Some(items) = questions.as_array() {
        for (i, item) in items.iter().enumerate() {
            let key = item.get("key").and_then(Value::as_str).unwrap_or("q");
            let label = item
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("Question");
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("text");
            body.push_str(&format!(
                "<div class=\"q\"><label for=\"a{key}\">{n}. {label}</label>",
                n = i + 1,
                key = esc(key),
                label = esc(label)
            ));
            if kind == "select" || kind == "multiselect" {
                let multiple = if kind == "multiselect" {
                    " multiple size=\"4\""
                } else {
                    ""
                };
                body.push_str(&format!("<select id=\"a{key}\" name=\"a{key}\"{multiple}>"));
                if kind == "select" {
                    body.push_str("<option value=\"\">Choose…</option>");
                }
                if let Some(options) = item.get("options").and_then(Value::as_array) {
                    for o in options {
                        if let Some(o) = o.as_str() {
                            body.push_str(&format!(
                                "<option value=\"{v}\">{v}</option>",
                                v = esc(o)
                            ));
                        }
                    }
                }
                body.push_str("</select>");
            } else {
                // Browser layer (contract §3, hint only): a phone question shows the number pad and
                // an email question offers the address keyboard, and the five standard fields carry
                // their autocomplete names — recognised from the LABEL, exactly as the server maps
                // them. The server rule is unchanged; this only helps the person typing.
                let builtin = crate::lead_capture::builtin_key(label).unwrap_or("");
                let (ty, mode, ac) = if kind == "email" || builtin == "email" {
                    ("email", "", "email")
                } else if kind == "tel" || builtin == "phone" {
                    ("tel", " inputmode=\"tel\"", "tel")
                } else if builtin == "first_name" {
                    ("text", "", "given-name")
                } else if builtin == "last_name" {
                    ("text", "", "family-name")
                } else if builtin == "company" {
                    // `lead_capture::builtin_key` maps the CONTRACT's business_name to CoreSwift's
                    // own column word `company`; matching on "business_name" here meant the company
                    // box rendered autocomplete="off" (measured live 2026-12-08).
                    ("text", "", "organization")
                } else {
                    ("text", "", "off")
                };
                body.push_str(&format!(
                    "<input id=\"a{key}\" name=\"a{key}\" type=\"{ty}\"{mode} autocomplete=\"{ac}\">"
                ));
            }
            body.push_str("</div>");
        }
    }

    let page = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title>
<style>
:root{{color-scheme:light}}
body{{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7fb;margin:0;padding:32px 16px;color:#111827}}
.card{{max-width:640px;margin:0 auto;background:#fff;border:1px solid #e5e7eb;border-radius:14px;padding:28px}}
h1{{font-size:22px;margin:0 0 4px}}
p.sub{{color:#6b7280;margin:0 0 20px;font-size:14px}}
.q{{margin-bottom:16px}}
label{{display:block;font-size:14px;font-weight:600;margin-bottom:6px}}
input,select{{width:100%;box-sizing:border-box;padding:10px;border:1px solid #d1d5db;border-radius:8px;font-size:14px;background:#fff}}
button{{margin-top:8px;width:100%;padding:12px;border:0;border-radius:9px;background:#4f46e5;color:#fff;font-size:15px;font-weight:600;cursor:pointer}}
.msg{{margin-top:14px;font-size:14px}}
.ok{{color:#047857}} .err{{color:#b91c1c}}
.ack{{font-size:12px;color:#4b5563;margin-top:10px;line-height:1.5}}
.consentbox{{margin:12px 0 0;padding:12px;border:1px solid #e5e7eb;border-radius:10px;background:#f9fafb}}
.cbx{{display:flex;gap:10px;align-items:flex-start;font-weight:500;font-size:14px;line-height:1.45;margin:0;cursor:pointer}}
.cbx input{{width:auto;margin-top:3px}}
.cbx span{{flex:1}}
.legal-footer{{margin-top:10px;font-size:13px;display:flex;gap:14px;flex-wrap:wrap;align-items:center}}
.legal-link{{color:#4f46e5;font-size:13px;text-decoration:underline}}
button.legal-link{{width:auto;margin:0;padding:0;background:none;border:0;font-weight:500;cursor:pointer}}
</style></head><body>
<div class="card">
<h1>{title}</h1>
<p class="sub">Eight quick questions. We will reply with the right next step.</p>
<form id="f">
<div class="q"><label for="nm">Your name</label><input id="nm" required autocomplete="name"></div>
<div class="q"><label for="em">Work email</label><input id="em" type="email" required autocomplete="email"></div>
{body}
{consent_boxes}
{legal_html}
<button type="submit">Send my answers</button>
<div class="msg" id="m"></div>
</form>
{landing_footer}
</div>
<script>
document.getElementById('f').addEventListener('submit', async function (ev) {{
  ev.preventDefault();
  var m = document.getElementById('m');
  m.className = 'msg'; m.textContent = 'Sending…';
  var answers = {{}};
  document.querySelectorAll('[name^="a"]').forEach(function (el) {{
    if (el.multiple) {{
      answers[el.id.slice(1)] = Array.from(el.selectedOptions).map(function (o) {{ return o.value; }}).filter(Boolean);
    }} else {{
      answers[el.id.slice(1)] = el.value;
    }}
  }});
  var params = new URLSearchParams(location.search);
  var attrib = {{}};
  ['utm_source','utm_medium','utm_campaign','utm_term','utm_content'].forEach(function (k) {{
    if (params.get(k)) attrib[k] = params.get(k);
  }});
  attrib.landing_url = location.href;
  if (document.referrer) attrib.referrer = document.referrer;
  // Only a TICKED consent box is sent. A box left empty is absent from `consent`, so no event is
  // recorded for it (kanban t_7832c786).
  var consent = {{}};
  ['newsletter', 'marketing'].forEach(function (p) {{
    var el = document.getElementById('c_' + p);
    if (el && el.checked) consent[p] = true;
  }});
  try {{
    var r = await fetch(location.pathname, {{
      method: 'POST', headers: {{'Content-Type': 'application/json'}},
      body: JSON.stringify({{ name: document.getElementById('nm').value, email: document.getElementById('em').value, answers: answers, attribution: attrib, consent: consent }})
    }});
    var j = await r.json();
    if (!r.ok) throw new Error(j.message || j.error || 'Could not send');
    m.className = 'msg ok'; m.textContent = 'Thank you — your answers are with us.';
    document.getElementById('f').reset();
  }} catch (e) {{
    m.className = 'msg err'; m.textContent = e.message;
  }}
}});
</script>
{legal_script}
{consent_banner}
</body></html>"#,
        title = esc(&title),
        body = body,
        consent_boxes = consent_boxes,
        legal_html = legal_html,
        legal_script = legal_script,
        landing_footer = landing_footer,
        consent_banner = consent_banner
    );
    Ok(Html(page).into_response())
}

pub async fn prequal_submit(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(req): Json<SubmitRequest>,
) -> Result<Response, AppError> {
    let form: Option<(Uuid, Uuid, String, Value, Option<Uuid>, Option<Uuid>, Value)> =
        sqlx::query_as(
            "SELECT id, tenant_id, title, answer_map, pipeline_id, stage_id, questions
               FROM prequal_forms
              WHERE lower(slug) = lower($1) AND is_active = true",
        )
        .bind(slug.trim())
        .fetch_optional(&state.db)
        .await?;
    let (form_id, tenant, title, answer_map, pipeline_id, stage_id, questions) =
        form.ok_or_else(|| AppError::NotFound("This form does not exist".to_string()))?;

    let answers = req.answers.unwrap_or_else(|| json!({}));

    // ── THE FLEET LEAD-CAPTURE CONTRACT (David, 2026-12-07) ─────────────────────────────────────
    // `/opt/swift/docs/lead-capture-contract.md` is a constant, not a per-app choice. The five
    // standard fields are recognised from the question LABELS alone — a form that asks "Mobile"
    // writes the phone and one that asks "Company" writes the business — and a question that is none
    // of the five is preserved under its own label in `custom_fields`, never dropped. Every value is
    // validated HERE, server-side, and refused with the contract's own sentence: this public door
    // used to accept any string containing `@` and stored it verbatim.
    let labelled: Vec<(String, String)> = questions
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|q| {
                    let key = q.get("key").and_then(Value::as_str)?;
                    let label = q
                        .get("label")
                        .and_then(Value::as_str)
                        .filter(|l| !l.trim().is_empty())
                        .unwrap_or(key);
                    let text = answers
                        .get(key)
                        .map(crate::lead_capture::answer_text)
                        .unwrap_or_default();
                    if text.is_empty() {
                        None
                    } else {
                        Some((label.trim().to_string(), text))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let mapped = crate::lead_capture::map_labelled(labelled);

    // Email: the request's own field wins; a question labelled "Work email" answers when it is blank.
    let raw_email = if req.email.trim().is_empty() {
        mapped.email.clone().unwrap_or_default()
    } else {
        req.email.clone()
    };
    let email = crate::lead_capture::email("Email", &raw_email)?;

    let submitted = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|n| crate::lead_capture::person_name("Name", n))
        .transpose()?;
    let (first_name, last_name) = match submitted.as_deref() {
        Some(name) => crate::lead_capture::split_name(name),
        None => match mapped.first_name.as_deref() {
            Some(name) => {
                let first = crate::lead_capture::person_name("First name", name)?;
                match mapped.last_name.as_deref() {
                    Some(last) => (first, crate::lead_capture::person_name("Last name", last)?),
                    None => crate::lead_capture::split_name(&first),
                }
            }
            None => (
                email.split('@').next().unwrap_or("lead").to_string(),
                String::new(),
            ),
        },
    };
    let phone = match mapped.phone.as_deref() {
        Some(p) => crate::lead_capture::phone("Phone", p)?,
        None => None,
    };
    let company = match mapped.business_name.as_deref() {
        Some(b) => crate::lead_capture::business_name(b)?,
        None => None,
    };

    let mut tx = state.db.begin().await?;

    // The person, by email, inside this workspace only.
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM contacts WHERE tenant_id = $1 AND email = $2")
            .bind(tenant)
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;
    let contact_id = match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE contacts SET
                    first_name = CASE WHEN btrim(first_name) = '' THEN $2 ELSE first_name END,
                    last_name = CASE WHEN btrim(last_name) = '' THEN $3 ELSE last_name END,
                    -- A valid stored value is never overwritten by an empty one (contract §2).
                    phone = COALESCE($6, phone),
                    company = COALESCE($7, company),
                    metadata = COALESCE(metadata, '{}'::jsonb) || $4::jsonb,
                    updated_at = NOW()
                 WHERE id = $1 AND tenant_id = $5",
            )
            .bind(id)
            .bind(&first_name)
            .bind(&last_name)
            .bind(json!({"prequal_form": slug.trim(), "prequal_answers": answers.clone()}))
            .bind(tenant)
            .bind(&phone)
            .bind(&company)
            .execute(&mut *tx)
            .await?;
            id
        }
        None => {
            // WARM-ELIGIBILITY (kanban t_651d821d, G4): a public prequal form is a contact from an
            // outside source. The consent layer answers first; in shadow the answer is logged,
            // in enforce a NO refuses the person and no contact row is written.
            let door = format!("prequal:{}", slug.trim());
            if let Some(sentence) = crate::consent_layer::warm_gate(
                &state.db,
                tenant,
                Some(&email),
                phone.as_deref(),
                &door,
            )
            .await
            {
                return Err(AppError::ForbiddenReason(sentence));
            }
            sqlx::query_scalar(
                "INSERT INTO contacts
                (id, tenant_id, email, first_name, last_name, phone, company, source, metadata)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
            )
            .bind(Uuid::new_v4())
            .bind(tenant)
            .bind(&email)
            .bind(&first_name)
            .bind(&last_name)
            .bind(&phone)
            .bind(&company)
            .bind(format!("prequal:{}", slug.trim()))
            .bind(json!({"prequal_form": slug.trim(), "prequal_answers": answers.clone()}))
            .fetch_one(&mut *tx)
            .await?
        }
    };

    // ── A CUSTOM ANSWER IS KEPT, NOT DROPPED (contract §4 check 5) ──────────────────────────────
    // "What's your goal?" is not one of the five standard fields, so it becomes a custom field on the
    // contact under the label the form printed, and its value is written beside it. Before this the
    // answer lived only in `prequal_submissions.answers`, so it never appeared on the contact card.
    for (label, value) in &mapped.custom {
        let key = crate::external_api::normalize_key(label);
        if key.is_empty() {
            continue;
        }
        let field_id: Uuid = sqlx::query_scalar(
            "INSERT INTO contact_custom_fields (id, tenant_id, key, label, field_type, source_app)
             VALUES ($1, $2, $3, $4, 'text', 'growth-prequal')
             ON CONFLICT (tenant_id, key) DO UPDATE SET updated_at = NOW()
             RETURNING id",
        )
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(&key)
        .bind(label)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO contact_field_values (id, contact_id, field_id, value)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (contact_id, field_id) DO UPDATE SET value = EXCLUDED.value, updated_at = NOW()",
        )
        .bind(Uuid::new_v4())
        .bind(contact_id)
        .bind(field_id)
        .bind(value)
        .execute(&mut *tx)
        .await?;
    }

    // Answer → tag map. Each entry is {question, equals, tag_id?, stage_id?}; a tag that does not
    // belong to this workspace is skipped rather than attached.
    let mut tags_applied = Vec::new();
    let mut stage_to_apply: Option<Uuid> = stage_id;
    if let Some(entries) = answer_map.as_array() {
        for entry in entries {
            let question = entry.get("question").and_then(Value::as_str).unwrap_or("");
            let expected = entry.get("equals").and_then(Value::as_str).unwrap_or("");
            if question.is_empty() || !answer_matches(answers.get(question), expected) {
                continue;
            }
            if let Some(tag_id) = entry
                .get("tag_id")
                .and_then(Value::as_str)
                .and_then(|v| Uuid::parse_str(v).ok())
            {
                let owned: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM tags WHERE id = $1 AND tenant_id = $2)",
                )
                .bind(tag_id)
                .bind(tenant)
                .fetch_one(&mut *tx)
                .await?;
                if owned {
                    let exists: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM tag_assignments WHERE tag_id = $1
                                       AND entity_type = 'contact' AND entity_id = $2
                                       AND tenant_id = $3)",
                    )
                    .bind(tag_id)
                    .bind(contact_id)
                    .bind(tenant)
                    .fetch_one(&mut *tx)
                    .await?;
                    if !exists {
                        sqlx::query(
                            "INSERT INTO tag_assignments (id, tag_id, entity_type, entity_id, tenant_id)
                             VALUES ($1, $2, 'contact', $3, $4)",
                        )
                        .bind(Uuid::new_v4())
                        .bind(tag_id)
                        .bind(contact_id)
                        .bind(tenant)
                        .execute(&mut *tx)
                        .await?;
                    }
                    tags_applied.push(json!(tag_id));
                }
            }
            if let Some(stage) = entry
                .get("stage_id")
                .and_then(Value::as_str)
                .and_then(|v| Uuid::parse_str(v).ok())
            {
                stage_to_apply = Some(stage);
            }
        }
    }

    // The deal: move the contact's open deal in this pipeline, or open one at the form's stage.
    let mut opportunity_id: Option<Uuid> = None;
    if let (Some(pipe), Some(stage)) = (pipeline_id, stage_to_apply) {
        let open: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM opportunities
             WHERE tenant_id = $1 AND contact_id = $2 AND pipeline_id = $3
               AND is_won = false AND is_lost = false
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(tenant)
        .bind(contact_id)
        .bind(pipe)
        .fetch_optional(&mut *tx)
        .await?;
        opportunity_id = Some(match open {
            Some(id) => {
                sqlx::query(
                    "UPDATE opportunities SET stage_id = $1, stage_entered_at = NOW(),
                                              last_activity_at = NOW(), updated_at = NOW()
                     WHERE id = $2 AND tenant_id = $3",
                )
                .bind(stage)
                .bind(id)
                .bind(tenant)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "INSERT INTO opportunity_stage_history (id, opportunity_id, to_stage_id)
                     VALUES ($1, $2, $3)",
                )
                .bind(Uuid::new_v4())
                .bind(id)
                .bind(stage)
                .execute(&mut *tx)
                .await?;
                id
            }
            None => {
                let name = format!("{} {} — {}", first_name, last_name, title.trim());
                sqlx::query_scalar(
                    "INSERT INTO opportunities
                        (id, tenant_id, pipeline_id, stage_id, contact_id, name, value, source)
                     VALUES ($1, $2, $3, $4, $5, $6, 0, $7) RETURNING id",
                )
                .bind(Uuid::new_v4())
                .bind(tenant)
                .bind(pipe)
                .bind(stage)
                .bind(contact_id)
                .bind(name.trim().to_string())
                .bind(format!("prequal:{}", slug.trim()))
                .fetch_one(&mut *tx)
                .await?
            }
        });
    }

    let submission_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO prequal_submissions
            (id, tenant_id, form_id, contact_id, opportunity_id, email, name, answers, tags_applied)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(submission_id)
    .bind(tenant)
    .bind(form_id)
    .bind(contact_id)
    .bind(opportunity_id)
    .bind(&email)
    .bind(req.name.as_deref())
    .bind(&answers)
    .bind(json!(tags_applied))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE prequal_forms SET submissions = submissions + 1, updated_at = NOW()
         WHERE id = $1 AND tenant_id = $2",
    )
    .bind(form_id)
    .bind(tenant)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    // CONSENT CAPTURE (kanban t_7832c786): one evidence row per answered box — granted for a ticked
    // box, denied for a yes/no answered no, nothing at all for a box left empty — then the shared
    // consent service hears of it off the request path. A refused or unreachable service leaves the
    // row queued and the lead exactly as it was.
    if let Some(boxes) = req.consent.as_ref() {
        let answers = boxes.answers();
        if !answers.is_empty() {
            let form_id = format!("prequal:{}", slug.trim());
            let sub = crate::consent_capture::Submission {
                tenant_id: tenant,
                submission_id,
                form_key: "prequal",
                form_id: &form_id,
                address: &email,
                contact_id: Some(contact_id),
            };
            let queued = crate::consent_capture::record_answers(&state.db, &sub, &answers).await;
            if !queued.is_empty() {
                let db = state.db.clone();
                crate::tenant_context::spawn_scoped(async move {
                    crate::consent_capture::deliver(&db, queued).await;
                });
            }
        }
    }

    // THE CANVAS HEARS THE FORM (Card 22, INSTALL.md step 5): the flow's `form_submitted` start
    // block, with the answers a person gave. The submission is already durable — a canvas that is
    // unhappy never fails the visitor's 201.
    crate::canvas_host::fire_form_submitted(tenant, contact_id, form_id, &answers).await;

    if let Some(a) = req.attribution.as_ref() {
        if let Err(e) = capture::record_attribution(&state.db, tenant, contact_id, a).await {
            tracing::warn!(error = %e, "prequal attribution could not be stored");
        }
    }
    // Enrichment and the city tag run AFTER the commit, exactly as they do for a console create.
    capture::after_contact_captured(&state.db, tenant, contact_id).await;

    // WHERE THE LEAD CAME FROM (kanban t_7da77ddf): the form's own utm_source when the visitor
    // brought one (a Facebook campaign lands as "Source: Facebook"), otherwise a web-to-lead capture.
    let channel = req
        .attribution
        .as_ref()
        .and_then(|a| a.utm_source.clone())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "Web-to-Lead".to_string());
    if let Err(e) =
        crate::contacts::source::record_lead_capture(&state.db, tenant, contact_id, &channel).await
    {
        tracing::warn!(error = %e, "prequal source could not be recorded");
    }

    // A FORM SUBMISSION MOVES THE LEAD'S SCORE (2026-12-04). A workspace can write a "Form submit"
    // scoring criterion in the Lead Scoring panel (+35 points here), and until now nothing ever fired
    // that event: `calculate_score` was called from bookings, tracked-link clicks, mail opens and
    // closed deals, but the ONE public door that means "a person filled a form" — this submission —
    // never told the engine. So the criterion sat at +35 over a contact whose score stayed 0, and the
    // operator's next-step rules (thresholds: assign a tag, move a stage) could not run on a form
    // lead. Fired fire-and-forget on the same pool: the visitor's 201 is already durable and must
    // never wait on, or fail because of, the scoring engine. Enrichment above has already run, so a
    // score rule that keys on a city tag sees the tag this submission applied.
    {
        let score_db = state.db.clone();
        crate::tenant_context::spawn_scoped(async move {
            if let Err(e) = crate::scoring::engine::calculate_score(
                &score_db,
                tenant,
                contact_id,
                "form_submit",
            )
            .await
            {
                tracing::warn!(
                    error = %e,
                    "a form submission could not update the contact's score"
                );
            }
        });
    }

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "submitted": true,
            "next_step": "The next step is on its way.",
        })),
    )
        .into_response())
}

pub async fn report_get(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let found = report::report_by_token(&state.db, token.trim()).await?;
    let Some(found) = found else {
        return Err(AppError::NotFound(
            "This report link is not valid, or it was withdrawn".to_string(),
        ));
    };
    let p = &found["payload"];
    let client = p
        .get("client")
        .and_then(|c| c.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("Your report");
    let month = p.get("month").and_then(Value::as_str).unwrap_or("");
    // ARCHITECTURE 4.18 — a shared report is a public page this business published, so it carries
    // the one derived badge. The token already names exactly one workspace; the plan decides whether
    // the badge is on the page, and the check is server-side.
    let badge = match found
        .get("tenant_id")
        .and_then(Value::as_str)
        .and_then(|raw| Uuid::parse_str(raw).ok())
    {
        Some(tenant_id) => {
            crate::badge::for_surface(&state.db, tenant_id, crate::badge::Surface::Report).await
        }
        None => None,
    };

    let num = |v: Option<&Value>| v.and_then(Value::as_i64).unwrap_or(0);
    let leads = num(p.get("leads").and_then(|v| v.get("total")));
    let calls = num(p.get("calls").and_then(|v| v.get("total")));
    let minutes = num(p.get("calls").and_then(|v| v.get("minutes")));
    let reviews = num(p.get("reviews").and_then(|v| v.get("asked")));

    let mut sources = String::new();
    if let Some(list) = p
        .get("leads")
        .and_then(|v| v.get("by_source"))
        .and_then(Value::as_array)
    {
        for row in list {
            sources.push_str(&format!(
                "<tr><td>{}</td><td>{}</td></tr>",
                esc(row.get("source").and_then(Value::as_str).unwrap_or("—")),
                num(row.get("count"))
            ));
        }
    }
    let mut deals = String::new();
    if let Some(list) = p
        .get("rankings")
        .and_then(|v| v.get("top_deals"))
        .and_then(Value::as_array)
    {
        for row in list {
            deals.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(row.get("deal").and_then(Value::as_str).unwrap_or("—")),
                row.get("value").and_then(Value::as_f64).unwrap_or(0.0),
                esc(row.get("stage").and_then(Value::as_str).unwrap_or("—")),
                esc(row.get("status").and_then(Value::as_str).unwrap_or("—"))
            ));
        }
    }
    let mut contacts = String::new();
    if let Some(list) = p
        .get("rankings")
        .and_then(|v| v.get("top_contacts"))
        .and_then(Value::as_array)
    {
        for row in list {
            contacts.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(row.get("name").and_then(Value::as_str).unwrap_or("—")),
                esc(row.get("email").and_then(Value::as_str).unwrap_or("—")),
                num(row.get("score"))
            ));
        }
    }

    let page = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex">
<title>{client} — {month}</title>
<!-- A blank favicon stays blank (ARCHITECTURE 4.18): no icon of ours on the business's page. -->
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'/%3E">
<style>
body{{font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;background:#f6f7fb;margin:0;padding:32px 16px;color:#111827}}
.wrap{{max-width:820px;margin:0 auto}}
h1{{font-size:24px;margin:0 0 2px}} .sub{{color:#6b7280;margin:0 0 22px;font-size:14px}}
.tiles{{display:flex;gap:12px;flex-wrap:wrap;margin-bottom:22px}}
.tile{{flex:1;min-width:150px;background:#fff;border:1px solid #e5e7eb;border-radius:12px;padding:16px}}
.tile b{{display:block;font-size:26px}} .tile span{{color:#6b7280;font-size:12px;text-transform:uppercase;letter-spacing:.04em}}
section{{background:#fff;border:1px solid #e5e7eb;border-radius:12px;padding:18px;margin-bottom:16px}}
h2{{font-size:16px;margin:0 0 10px}}
table{{width:100%;border-collapse:collapse;font-size:14px}} td,th{{text-align:left;padding:7px 4px;border-bottom:1px solid #f1f5f9}}
.note{{color:#6b7280;font-size:13px}}
</style></head><body><div class="wrap">
<h1>{client}</h1><p class="sub">Monthly report — {month}</p>
<div class="tiles">
<div class="tile"><b>{leads}</b><span>Leads</span></div>
<div class="tile"><b>{calls}</b><span>Calls</span></div>
<div class="tile"><b>{minutes}</b><span>Call minutes</span></div>
<div class="tile"><b>{reviews}</b><span>Reviews asked</span></div>
</div>
<section><h2>Leads by source</h2><table>{sources}</table>
<p class="note">{lead_note}</p></section>
<section><h2>Rankings — top deals</h2><table>
<tr><th>Deal</th><th>Value</th><th>Stage</th><th>Status</th></tr>{deals}</table></section>
<section><h2>Rankings — top contacts</h2><table>
<tr><th>Name</th><th>Email</th><th>Score</th></tr>{contacts}</table></section>
<section><h2>Calls and reviews</h2><p class="note">{call_note}</p><p class="note">{review_note}</p></section>
{badge}
</div></body></html>"#,
        client = esc(client),
        month = esc(month),
        leads = leads,
        calls = calls,
        minutes = minutes,
        reviews = reviews,
        sources = sources,
        deals = deals,
        contacts = contacts,
        lead_note = esc(p
            .get("leads")
            .and_then(|v| v.get("note"))
            .and_then(Value::as_str)
            .unwrap_or("")),
        call_note = esc(p
            .get("calls")
            .and_then(|v| v.get("note"))
            .and_then(Value::as_str)
            .unwrap_or("")),
        review_note = esc(p
            .get("reviews")
            .and_then(|v| v.get("note"))
            .and_then(Value::as_str)
            .unwrap_or("")),
        badge = crate::badge::footer_html(badge.as_ref()),
    );
    Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response())
}
