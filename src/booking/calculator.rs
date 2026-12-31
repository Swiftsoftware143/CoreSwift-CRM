//! PER-CALENDAR PRICING MODES AND THE PRICE CALCULATOR (kanban t_e5e36ed6, David 2026-12-31).
//!
//! Pure logic, no database — the same function prices the public calculator, the owner's preview
//! and the re-check on a job that arrives with a quoted amount. ONE place decides what a job
//! costs, so the page, the owner and the directory can never disagree.
//!
//! Three ways an owner may price one booking calendar:
//!
//! * `fixed_bands` — a price per size band ("1–2 rooms $99, 3–5 $149, 6+ $199"). The question is
//!   the quantity; the band it lands in is the price.
//! * `computed`    — a base + a rate per unit + optional add-ons ("$49 + $25 a room, fridge $15").
//! * `bundles`     — a fixed-price package list ("Standard $129, Deep $249"). The customer picks one.
//!
//! Every refusal is a sentence a person can act on — never "invalid config".

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MODE_FIXED_BANDS: &str = "fixed_bands";
pub const MODE_COMPUTED: &str = "computed";
pub const MODE_BUNDLES: &str = "bundles";
pub const MODES: [&str; 3] = [MODE_FIXED_BANDS, MODE_COMPUTED, MODE_BUNDLES];

/// The answers a calculator takes. One shape for all three modes; a mode reads only its own.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Answers {
    /// How big the job is (rooms, hours — whatever the calendar's unit is).
    #[serde(default)]
    pub quantity: Option<i64>,
    /// Add-on keys the customer picked (computed mode only).
    #[serde(default)]
    pub addons: Vec<String>,
    /// The package key the customer picked (bundles mode only).
    #[serde(default)]
    pub bundle: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub label: String,
    pub cents: i64,
}

/// The price the SERVER computed, with its arithmetic so a person can see where it came from.
#[derive(Debug, Clone, Serialize)]
pub struct Priced {
    pub price_cents: i64,
    pub label: String,
    pub breakdown: Vec<Line>,
}

fn money(cents: i64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// A whole number of cents, 0 or more, from `field` of a JSON object.
fn cents_of(obj: &Value, field: &str, what: &str) -> Result<i64, String> {
    match obj.get(field).and_then(Value::as_i64) {
        Some(c) if c >= 0 => Ok(c),
        Some(_) => Err(format!(
            "{what} cannot be negative — give it in cents, 0 or more."
        )),
        None => Err(format!(
            "{what} needs a whole number of cents (for example 14900 for $149)."
        )),
    }
}

fn text_of(obj: &Value, field: &str) -> String {
    obj.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

fn question_of(config: &Value) -> String {
    let q = text_of(config, "question");
    if q.is_empty() {
        "How big is the job?".to_string()
    } else {
        q
    }
}

fn unit_of(config: &Value) -> String {
    let u = text_of(config, "unit");
    if u.is_empty() {
        "units".to_string()
    } else {
        u
    }
}

/// Check an owner's pricing config for a mode, and return it normalised (bands ordered, labels
/// trimmed). Refuses with a sentence that names the field a person has to fix.
pub fn validate(mode: &str, config: &Value) -> Result<Value, String> {
    if !config.is_object() {
        return Err(
            "The pricing settings must be a list of fields (bands, rates or bundles).".into(),
        );
    }
    match mode {
        MODE_FIXED_BANDS => validate_fixed_bands(config),
        MODE_COMPUTED => validate_computed(config),
        MODE_BUNDLES => validate_bundles(config),
        other => Err(format!(
            "'{other}' is not a pricing mode. Choose fixed bands, computed, or bundles."
        )),
    }
}

fn validate_fixed_bands(config: &Value) -> Result<Value, String> {
    let bands = config
        .get("bands")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| {
            "Fixed bands needs at least one band — for example 1 to 2 rooms at $99.".to_string()
        })?;
    let min = config.get("min").and_then(Value::as_i64).unwrap_or(1);
    if min < 1 {
        return Err("The smallest size a job can be is at least 1.".into());
    }
    let max = config.get("max").and_then(Value::as_i64);
    if let Some(m) = max {
        if m < min {
            return Err(format!(
                "The largest size ({m}) cannot be smaller than the smallest ({min})."
            ));
        }
    }
    let mut out: Vec<Value> = Vec::new();
    let mut prev_max: Option<i64> = None;
    for (i, b) in bands.iter().enumerate() {
        let n = i + 1;
        let lo = b
            .get("min")
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("Band {n} needs a 'min' — the smallest size it covers."))?;
        if lo < min {
            return Err(format!(
                "Band {n} starts at {lo}, below the smallest size this calendar takes ({min})."
            ));
        }
        let hi = b.get("max").and_then(Value::as_i64);
        if let Some(h) = hi {
            if h < lo {
                return Err(format!(
                    "Band {n} ends at {h}, before it starts ({lo}) — swap the two numbers."
                ));
            }
        }
        if let Some(p) = prev_max {
            if lo <= p {
                return Err(format!(
                    "Band {n} starts at {lo}, which is inside the band before it (up to {p}) — bands must not overlap."
                ));
            }
        }
        let price = cents_of(b, "price_cents", &format!("Band {n}'s price"))?;
        out.push(json!({ "min": lo, "max": hi, "price_cents": price }));
        // An open-ended band ends the list: nothing can start after "and up".
        if hi.is_none() && i + 1 != bands.len() {
            return Err(format!(
                "Band {n} has no upper limit, so it must be the last band."
            ));
        }
        prev_max = hi;
    }
    Ok(json!({
        "question": question_of(config),
        "unit": unit_of(config),
        "min": min,
        "max": max,
        "bands": out,
    }))
}

fn validate_computed(config: &Value) -> Result<Value, String> {
    let per_unit = cents_of(config, "per_unit_cents", "The price per unit")?;
    let base = match config.get("base_cents").and_then(Value::as_i64) {
        Some(b) if b >= 0 => b,
        Some(_) => {
            return Err("The base price cannot be negative — give it in cents, 0 or more.".into())
        }
        None => 0,
    };
    if per_unit == 0 && base == 0 {
        return Err("A computed price needs a base price, a price per unit, or both — all zero prices every job at nothing.".into());
    }
    let min = config.get("min").and_then(Value::as_i64).unwrap_or(1);
    if min < 1 {
        return Err("The smallest size a job can be is at least 1.".into());
    }
    let max = config.get("max").and_then(Value::as_i64);
    if let Some(m) = max {
        if m < min {
            return Err(format!(
                "The largest size ({m}) cannot be smaller than the smallest ({min})."
            ));
        }
    }
    let mut addons_out: Vec<Value> = Vec::new();
    if let Some(list) = config.get("addons").and_then(Value::as_array) {
        let mut seen: Vec<String> = Vec::new();
        for (i, a) in list.iter().enumerate() {
            let n = i + 1;
            let key = text_of(a, "key").to_lowercase();
            if key.is_empty() {
                return Err(format!(
                    "Add-on {n} needs a short key (for example fridge) so the page can send it back."
                ));
            }
            if seen.contains(&key) {
                return Err(format!(
                    "Two add-ons share the key '{key}' — give each one its own key."
                ));
            }
            let label = text_of(a, "label");
            if label.is_empty() {
                return Err(format!("Add-on {n} needs a label the customer reads."));
            }
            let price = cents_of(a, "price_cents", &format!("Add-on '{label}'"))
                .map_err(|e| format!("{e} (in add-on {n}, '{label}')"))?;
            seen.push(key.clone());
            addons_out.push(json!({ "key": key, "label": label, "price_cents": price }));
        }
    }
    Ok(json!({
        "question": question_of(config),
        "unit": unit_of(config),
        "min": min,
        "max": max,
        "base_cents": base,
        "per_unit_cents": per_unit,
        "addons": addons_out,
    }))
}

fn validate_bundles(config: &Value) -> Result<Value, String> {
    let bundles = config
        .get("bundles")
        .and_then(Value::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| "Bundles needs at least one package — a name and a price.".to_string())?;
    let mut out: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (i, b) in bundles.iter().enumerate() {
        let n = i + 1;
        let key = text_of(b, "key").to_lowercase();
        if key.is_empty() {
            return Err(format!(
                "Package {n} needs a short key (for example standard) so the page can send it back."
            ));
        }
        if seen.contains(&key) {
            return Err(format!(
                "Two packages share the key '{key}' — give each one its own key."
            ));
        }
        let label = text_of(b, "label");
        if label.is_empty() {
            return Err(format!("Package {n} needs a name the customer reads."));
        }
        let price = cents_of(b, "price_cents", &format!("Package '{label}'"))?;
        seen.push(key.clone());
        out.push(json!({ "key": key, "label": label, "price_cents": price }));
    }
    Ok(json!({
        "question": question_of(config),
        "bundles": out,
    }))
}

/// THE QUESTIONS THE CALCULATOR ASKS — the decision tree the page renders, derived from the mode
/// and the owner's own config. The page never invents a question and never computes a price.
pub fn questions(mode: &str, config: &Value) -> Value {
    match mode {
        MODE_FIXED_BANDS => json!({
            "question": question_of(config),
            "steps": [{
                "key": "quantity",
                "type": "number",
                "question": question_of(config),
                "unit": unit_of(config),
                "min": config.get("min").and_then(Value::as_i64).unwrap_or(1),
                "max": config.get("max").and_then(Value::as_i64),
            }],
            "bands": config.get("bands").cloned().unwrap_or_else(|| json!([])),
        }),
        MODE_COMPUTED => json!({
            "question": question_of(config),
            "steps": [
                {
                    "key": "quantity",
                    "type": "number",
                    "question": question_of(config),
                    "unit": unit_of(config),
                    "min": config.get("min").and_then(Value::as_i64).unwrap_or(1),
                    "max": config.get("max").and_then(Value::as_i64),
                },
                {
                    "key": "addons",
                    "type": "multi",
                    "question": "Anything extra?",
                    "options": config.get("addons").cloned().unwrap_or_else(|| json!([])),
                }
            ],
        }),
        MODE_BUNDLES => json!({
            "question": question_of(config),
            "steps": [{
                "key": "bundle",
                "type": "choose",
                "question": question_of(config),
                "options": config.get("bundles").cloned().unwrap_or_else(|| json!([])),
            }],
        }),
        _ => json!({ "question": "", "steps": [] }),
    }
}

/// PRICE THE JOB FROM THE ANSWERS — one place, server-side. The mode's config must already have
/// passed [`validate`] (which is what the owner's save and the public read both use).
pub fn price(mode: &str, config: &Value, answers: &Answers) -> Result<Priced, String> {
    match mode {
        MODE_FIXED_BANDS => price_fixed_bands(config, answers),
        MODE_COMPUTED => price_computed(config, answers),
        MODE_BUNDLES => price_bundles(config, answers),
        other => Err(format!(
            "'{other}' is not a pricing mode. Choose fixed bands, computed, or bundles."
        )),
    }
}

fn need_quantity(config: &Value, answers: &Answers) -> Result<i64, String> {
    let unit = unit_of(config);
    let min = config.get("min").and_then(Value::as_i64).unwrap_or(1);
    let max = config.get("max").and_then(Value::as_i64);
    let q = answers
        .quantity
        .ok_or_else(|| format!("Tell us how many {unit}, so we can price the job."))?;
    if q < min {
        return Err(format!(
            "A job is at least {min} {unit} — {q} cannot be priced."
        ));
    }
    if let Some(m) = max {
        if q > m {
            return Err(format!(
                "This calendar prices up to {m} {unit} — {q} would need a custom quote."
            ));
        }
    }
    Ok(q)
}

fn price_fixed_bands(config: &Value, answers: &Answers) -> Result<Priced, String> {
    let unit = unit_of(config);
    let q = need_quantity(config, answers)?;
    let bands = config
        .get("bands")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for b in bands {
        let lo = b.get("min").and_then(Value::as_i64).unwrap_or(0);
        let hi = b.get("max").and_then(Value::as_i64);
        let fits = q >= lo && hi.map(|h| q <= h).unwrap_or(true);
        if fits {
            let cents = b.get("price_cents").and_then(Value::as_i64).unwrap_or(0);
            let range = match hi {
                Some(h) => format!("{lo}–{h} {unit}"),
                None => format!("{lo}+ {unit}"),
            };
            return Ok(Priced {
                price_cents: cents,
                label: format!("{q} {unit} — {}", money(cents)),
                breakdown: vec![Line {
                    label: format!("{q} {unit} (our {range} band)"),
                    cents,
                }],
            });
        }
    }
    Err(format!(
        "We have no price for {q} {unit} — ask for a custom quote."
    ))
}

fn price_computed(config: &Value, answers: &Answers) -> Result<Priced, String> {
    let unit = unit_of(config);
    let q = need_quantity(config, answers)?;
    let base = config
        .get("base_cents")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let per_unit = config
        .get("per_unit_cents")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut lines: Vec<Line> = Vec::new();
    let mut total = 0i64;
    if base > 0 {
        lines.push(Line {
            label: "Base visit".to_string(),
            cents: base,
        });
        total += base;
    }
    if per_unit > 0 {
        let cents = per_unit * q;
        lines.push(Line {
            label: format!("{q} {unit} × {}", money(per_unit)),
            cents,
        });
        total += cents;
    }
    let addons = config
        .get("addons")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut picked: Vec<String> = Vec::new();
    for key in &answers.addons {
        let k = key.trim().to_lowercase();
        if picked.contains(&k) {
            continue;
        }
        let found = addons
            .iter()
            .find(|a| a.get("key").and_then(Value::as_str) == Some(k.as_str()))
            .ok_or_else(|| format!("We do not offer the extra '{key}' on this calendar."))?;
        let label = found
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("Extra")
            .to_string();
        let cents = found
            .get("price_cents")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        lines.push(Line {
            label: label.clone(),
            cents,
        });
        total += cents;
        picked.push(k);
    }
    Ok(Priced {
        price_cents: total,
        label: format!("{q} {unit} — {}", money(total)),
        breakdown: lines,
    })
}

fn price_bundles(config: &Value, answers: &Answers) -> Result<Priced, String> {
    let key = answers
        .bundle
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| "Choose a package so we can price the job.".to_string())?
        .to_lowercase();
    let bundles = config
        .get("bundles")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let found = bundles
        .iter()
        .find(|b| b.get("key").and_then(Value::as_str) == Some(key.as_str()))
        .ok_or_else(|| format!("We do not offer a package called '{key}' on this calendar."))?;
    let label = found
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("Package")
        .to_string();
    let cents = found
        .get("price_cents")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Ok(Priced {
        price_cents: cents,
        label: format!("{label} — {}", money(cents)),
        breakdown: vec![Line { label, cents }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bands_cfg() -> Value {
        json!({
            "question": "How many rooms?",
            "unit": "rooms",
            "min": 1,
            "max": 10,
            "bands": [
                { "min": 1, "max": 2, "price_cents": 9900 },
                { "min": 3, "max": 5, "price_cents": 14900 },
                { "min": 6, "max": null, "price_cents": 19900 }
            ]
        })
    }

    #[test]
    fn fixed_bands_price_the_band_the_job_lands_in() {
        let cfg = validate(MODE_FIXED_BANDS, &bands_cfg()).expect("valid bands");
        let p = price(
            MODE_FIXED_BANDS,
            &cfg,
            &Answers {
                quantity: Some(4),
                ..Default::default()
            },
        )
        .expect("priced");
        assert_eq!(p.price_cents, 14900);
        assert!(p.label.contains("4 rooms"));
        // the last band is open-ended
        let p = price(
            MODE_FIXED_BANDS,
            &cfg,
            &Answers {
                quantity: Some(9),
                ..Default::default()
            },
        )
        .expect("priced");
        assert_eq!(p.price_cents, 19900);
    }

    #[test]
    fn a_gap_in_the_bands_is_a_refusal_not_a_wrong_price() {
        let cfg = validate(MODE_FIXED_BANDS, &bands_cfg()).expect("valid bands");
        let err = price(
            MODE_FIXED_BANDS,
            &cfg,
            &Answers {
                quantity: Some(11),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("up to 10 rooms"), "{err}");
    }

    #[test]
    fn overlapping_bands_are_refused_when_the_owner_saves_them() {
        let bad = json!({
            "unit": "rooms",
            "min": 1,
            "bands": [
                { "min": 1, "max": 3, "price_cents": 9900 },
                { "min": 3, "max": 5, "price_cents": 14900 }
            ]
        });
        let err = validate(MODE_FIXED_BANDS, &bad).unwrap_err();
        assert!(err.contains("overlap"), "{err}");
    }

    #[test]
    fn computed_adds_base_rate_and_addons_once_each() {
        let cfg = validate(
            MODE_COMPUTED,
            &json!({
                "question": "How many rooms?",
                "unit": "rooms",
                "min": 1,
                "max": 20,
                "base_cents": 4900,
                "per_unit_cents": 2500,
                "addons": [
                    { "key": "Fridge", "label": "Inside the fridge", "price_cents": 1500 },
                    { "key": "oven", "label": "Inside the oven", "price_cents": 2000 }
                ]
            }),
        )
        .expect("valid computed");
        let p = price(
            MODE_COMPUTED,
            &cfg,
            &Answers {
                quantity: Some(3),
                addons: vec!["fridge".into(), "fridge".into(), "oven".into()],
                ..Default::default()
            },
        )
        .expect("priced");
        // 4900 + 3 * 2500 + 1500 + 2000 = 15900
        assert_eq!(p.price_cents, 15900);
        assert_eq!(p.breakdown.len(), 4);
    }

    #[test]
    fn computed_refuses_an_unknown_addon() {
        let cfg = validate(
            MODE_COMPUTED,
            &json!({ "unit": "rooms", "base_cents": 4900, "per_unit_cents": 2500 }),
        )
        .expect("valid computed");
        let err = price(
            MODE_COMPUTED,
            &cfg,
            &Answers {
                quantity: Some(2),
                addons: vec!["gold_plating".into()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("gold_plating"), "{err}");
    }

    #[test]
    fn bundles_price_the_chosen_package() {
        let cfg = validate(
            MODE_BUNDLES,
            &json!({
                "question": "Which package?",
                "bundles": [
                    { "key": "Standard", "label": "Standard clean", "price_cents": 12900 },
                    { "key": "deep", "label": "Deep clean", "price_cents": 24900 }
                ]
            }),
        )
        .expect("valid bundles");
        let p = price(
            MODE_BUNDLES,
            &cfg,
            &Answers {
                bundle: Some("DEEP".into()),
                ..Default::default()
            },
        )
        .expect("priced");
        assert_eq!(p.price_cents, 24900);
        let err = price(
            MODE_BUNDLES,
            &cfg,
            &Answers {
                bundle: Some("gold".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("gold"), "{err}");
    }

    #[test]
    fn an_unknown_mode_is_refused_and_the_modes_are_the_three() {
        let err = validate("hourly", &json!({})).unwrap_err();
        assert!(err.contains("fixed bands"), "{err}");
        assert_eq!(MODES.len(), 3);
    }

    #[test]
    fn the_questions_match_the_mode() {
        let cfg = validate(
            MODE_BUNDLES,
            &json!({ "bundles": [{ "key": "a", "label": "A", "price_cents": 100 }] }),
        )
        .expect("valid");
        let q = questions(MODE_BUNDLES, &cfg);
        assert_eq!(q["steps"][0]["key"], "bundle");
        assert_eq!(q["steps"][0]["options"][0]["label"], "A");
    }
}
