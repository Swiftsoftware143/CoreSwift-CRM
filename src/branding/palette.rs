//! The booking page's STYLE SYSTEM (David, 2026-12-05): a tenant chooses ONE colour and a scheme
//! model, and this module derives every other colour the public booking page paints. Nobody
//! hand-picks six swatches, and no stored value can produce an unreadable button.
//!
//! The three treatments, in the order they are generated:
//!
//! * **scheme model** — `monochromatic` (one hue, stepped lightness) or `analogous` (the accent is
//!   the neighbouring hue). Both are generated from the one base colour.
//! * **gradient** — a light-to-lighter blend of the same scheme, for section backgrounds/headers.
//! * **pattern** — a subtle low-contrast texture for the page background.
//!
//! The cap is structural: these are the only three treatments, so "scheme + gradient + pattern" is
//! the maximum by construction.
//!
//! READABILITY IS ENFORCED HERE, NOT PROMISED. Every text/background pair is measured with the
//! WCAG relative-luminance contrast ratio: the button's label and the accent's label take whichever
//! of white / ink reads better, and a background that cannot reach 4.5:1 with EITHER is stepped in
//! lightness until it can (the hue is kept). If even that cannot settle, the whole palette falls
//! back to the app's own indigo rather than painting white-on-white.
//!
//! Everything is returned as ready-to-use CSS colour strings, so the page interpolates nothing and
//! the console can show the exact same swatches the public page will paint.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The app's own accent — the palette of record when a workspace has chosen nothing, and the
/// fallback when a chosen colour cannot be made readable.
pub const DEFAULT_BASE: &str = "#6366f1";
const WHITE: &str = "#ffffff";
/// The same slate the booking page already uses for body ink.
const INK: &str = "#0f172a";
const MIN_CONTRAST: f64 = 4.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Monochromatic,
    Analogous,
}

impl Default for Scheme {
    fn default() -> Self {
        Scheme::Monochromatic
    }
}

impl Scheme {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "monochromatic" | "mono" => Some(Scheme::Monochromatic),
            "analogous" => Some(Scheme::Analogous),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pattern {
    None,
    Dots,
    Grid,
    Diagonal,
}

impl Default for Pattern {
    fn default() -> Self {
        Pattern::None
    }
}

impl Pattern {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Pattern::None),
            "dots" => Some(Pattern::Dots),
            "grid" => Some(Pattern::Grid),
            "diagonal" => Some(Pattern::Diagonal),
            _ => None,
        }
    }
}

/// What a workspace (or one calendar) asked for.
#[derive(Clone, Debug)]
pub struct StyleSpec {
    /// The ONE chosen colour. Invalid/absent means the app default.
    pub base: String,
    pub scheme: Scheme,
    pub gradient: bool,
    pub pattern: Pattern,
    /// An explicit highlight colour (a per-calendar override); when absent the scheme generates it.
    pub accent_override: Option<String>,
    pub ink_override: Option<String>,
    pub bg_override: Option<String>,
}

impl Default for StyleSpec {
    fn default() -> Self {
        StyleSpec {
            base: DEFAULT_BASE.to_string(),
            scheme: Scheme::default(),
            gradient: false,
            pattern: Pattern::None,
            accent_override: None,
            ink_override: None,
            bg_override: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Hsl {
    h: f64,
    s: f64,
    l: f64,
}

fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let t = s.trim();
    let body = t.strip_prefix('#')?;
    let expand = |c: char| -> Option<u8> {
        let v = c.to_digit(16)? as u8;
        Some(v * 16 + v)
    };
    match body.len() {
        3 => {
            let mut it = body.chars();
            Some((
                expand(it.next()?)?,
                expand(it.next()?)?,
                expand(it.next()?)?,
            ))
        }
        6 => {
            let r = u8::from_str_radix(&body[0..2], 16).ok()?;
            let g = u8::from_str_radix(&body[2..4], 16).ok()?;
            let b = u8::from_str_radix(&body[4..6], 16).ok()?;
            Some((r, g, b))
        }
        _ => None,
    }
}

fn hex_of(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

fn rgb_to_hsl(rgb: (u8, u8, u8)) -> Hsl {
    let r = rgb.0 as f64 / 255.0;
    let g = rgb.1 as f64 / 255.0;
    let b = rgb.2 as f64 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return Hsl { h: 0.0, s: 0.0, l };
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) * 60.0
    } else if max == g {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    Hsl { h, s, l }
}

fn hue_to_rgb(p: f64, q: f64, mut t: f64) -> f64 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 1.0 / 2.0 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

fn hsl_to_hex(hsl: Hsl) -> String {
    let l = hsl.l.clamp(0.0, 1.0);
    let s = hsl.s.clamp(0.0, 1.0);
    if s <= f64::EPSILON {
        let v = (l * 255.0).round() as u8;
        return hex_of((v, v, v));
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let h = hsl.h.rem_euclid(360.0) / 360.0;
    let r = hue_to_rgb(p, q, h + 1.0 / 3.0);
    let g = hue_to_rgb(p, q, h);
    let b = hue_to_rgb(p, q, h - 1.0 / 3.0);
    hex_of((
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    ))
}

/// WCAG relative luminance, 0.0 (black) .. 1.0 (white).
fn luminance(hex: &str) -> f64 {
    let (r, g, b) = parse_hex(hex).unwrap_or((0, 0, 0));
    let ch = |v: u8| -> f64 {
        let c = v as f64 / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
}

/// WCAG contrast ratio, 1.0 .. 21.0.
fn contrast(a: &str, b: &str) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn better_text(bg: &str) -> &'static str {
    if contrast(bg, WHITE) >= contrast(bg, INK) {
        WHITE
    } else {
        INK
    }
}

/// The WCAG contrast ratio between two colours — exported so a WRITER can refuse a stored pair
/// that would paint an unreadable page instead of saving it and hoping.
pub fn contrast_ratio(a: &str, b: &str) -> f64 {
    contrast(a, b)
}

/// The label that reads on `hex` TODAY, with the colour unchanged. `None` means neither white nor ink
/// clears 4.5:1, so the colour itself cannot carry a label and a writer must refuse it in words.
pub fn readable_label(hex: &str) -> Option<&'static str> {
    let on = better_text(hex);
    if contrast(hex, on) >= MIN_CONTRAST {
        Some(on)
    } else {
        None
    }
}

/// A background plus a label that is genuinely readable on it. Steps the background's LIGHTNESS
/// (never its hue) away from the stronger label colour until the pair clears 4.5:1; if no lightness
/// on that hue can settle it, the app's own indigo is used rather than an unreadable pair.
fn settle(hex: &str) -> (String, String) {
    let Some(rgb) = parse_hex(hex) else {
        return (DEFAULT_BASE.to_string(), WHITE.to_string());
    };
    let mut hsl = rgb_to_hsl(rgb);
    for _ in 0..60 {
        let bg = hsl_to_hex(hsl);
        let on = better_text(&bg);
        if contrast(&bg, on) >= MIN_CONTRAST {
            return (bg, on.to_string());
        }
        // Move AWAY from the label that is currently winning: darken under white text, lighten
        // under ink, so the pair separates instead of chasing itself.
        if on == WHITE {
            hsl.l = (hsl.l - 0.02).max(0.0);
        } else {
            hsl.l = (hsl.l + 0.02).min(1.0);
        }
    }
    (DEFAULT_BASE.to_string(), WHITE.to_string())
}

/// The generated palette, ready to be painted. Returned as JSON so the public handler can merge it
/// into its branding object and the console can show the same swatches.
pub fn resolve(spec: &StyleSpec) -> Value {
    let base_hex = if parse_hex(&spec.base).is_some() {
        spec.base.trim().to_lowercase()
    } else {
        DEFAULT_BASE.to_string()
    };
    let base_hsl = rgb_to_hsl(parse_hex(&base_hex).unwrap_or((99, 102, 241)));

    // 1. The action colour: the base itself whenever its best label clears 4.5:1 (the common case),
    //    repaired in lightness only when it does not.
    let (primary, on_primary) = settle(&base_hex);
    let primary_hsl = rgb_to_hsl(parse_hex(&primary).unwrap_or((99, 102, 241)));

    // 2. The highlight colour: the scheme's second step.
    let accent_seed = match spec
        .accent_override
        .as_deref()
        .filter(|s| parse_hex(s).is_some())
    {
        Some(explicit) => explicit.trim().to_lowercase(),
        None => match spec.scheme {
            Scheme::Monochromatic => {
                // Same hue, one step darker — visible as a distinct swatch while staying readable
                // as text on white (the repair below has the last word).
                let l = (primary_hsl.l - 0.14).clamp(0.22, 0.52);
                hsl_to_hex(Hsl {
                    h: primary_hsl.h,
                    s: primary_hsl.s.max(0.42),
                    l,
                })
            }
            Scheme::Analogous => {
                // The neighbouring hue: a real second colour that still belongs to the family.
                let l = primary_hsl.l.clamp(0.24, 0.50);
                hsl_to_hex(Hsl {
                    h: primary_hsl.h + 28.0,
                    s: primary_hsl.s.max(0.40),
                    l,
                })
            }
        },
    };
    let (accent, on_accent) = settle(&accent_seed);
    let accent_hsl = rgb_to_hsl(parse_hex(&accent).unwrap_or((99, 102, 241)));

    // 3. The soft tints and the page ground: the same hue at high lightness, so the page reads as
    //    one family instead of a coloured button on an unrelated grey.
    let soft = hsl_to_hex(Hsl {
        h: base_hsl.h,
        s: (base_hsl.s * 0.55).min(0.55),
        l: 0.955,
    });
    let accent_soft = hsl_to_hex(Hsl {
        h: accent_hsl.h,
        s: (accent_hsl.s * 0.50).min(0.55),
        l: 0.945,
    });
    let bg = match spec
        .bg_override
        .as_deref()
        .filter(|s| parse_hex(s).is_some())
    {
        Some(v) => v.trim().to_lowercase(),
        None => hsl_to_hex(Hsl {
            h: base_hsl.h,
            s: (base_hsl.s * 0.35).min(0.35),
            l: 0.985,
        }),
    };
    let ink = match spec
        .ink_override
        .as_deref()
        .filter(|s| parse_hex(s).is_some())
    {
        Some(v) => v.trim().to_lowercase(),
        None => INK.to_string(),
    };

    // 4. The gradient, when asked for: two light stops of the same scheme, so any text the page
    //    already paints in ink stays readable over it.
    let gradient = if spec.gradient {
        let from = hsl_to_hex(Hsl {
            h: base_hsl.h,
            s: (base_hsl.s * 0.50).min(0.55),
            l: 0.975,
        });
        let to = hsl_to_hex(Hsl {
            h: accent_hsl.h,
            s: (accent_hsl.s * 0.48).min(0.52),
            l: 0.90,
        });
        json!({ "from": from, "to": to, "angle": 135 })
    } else {
        Value::Null
    };

    let pattern = match spec.pattern {
        Pattern::None => "none",
        Pattern::Dots => "dots",
        Pattern::Grid => "grid",
        Pattern::Diagonal => "diagonal",
    };

    json!({
        "base": base_hex,
        "scheme": match spec.scheme { Scheme::Monochromatic => "monochromatic", Scheme::Analogous => "analogous" },
        "primary": primary,
        "on_primary": on_primary,
        "accent": accent,
        "on_accent": on_accent,
        "soft": soft,
        "accent_soft": accent_soft,
        "bg": bg,
        "ink": ink,
        "gradient": gradient,
        "pattern": pattern,
        // Low by construction: a texture, never a competing image behind the copy.
        "pattern_opacity": 0.055,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair_ok(bg: &str, on: &str) -> bool {
        contrast(bg, on) >= MIN_CONTRAST
    }

    #[test]
    fn red_keeps_its_identity_and_white_reads_on_it() {
        let v = resolve(&StyleSpec {
            base: "#de0a07".into(),
            ..Default::default()
        });
        assert_eq!(v["primary"], "#de0a07");
        assert_eq!(v["on_primary"], WHITE);
        assert!(pair_ok("#de0a07", WHITE));
        assert!(pair_ok(
            v["accent"].as_str().unwrap(),
            v["on_accent"].as_str().unwrap()
        ));
    }

    #[test]
    fn a_light_colour_gets_dark_text_instead_of_a_washed_out_button() {
        let v = resolve(&StyleSpec {
            base: "#ffdd00".into(),
            ..Default::default()
        });
        let on = v["on_primary"].as_str().unwrap();
        assert_eq!(on, INK, "a bright yellow must take ink, not white");
        assert!(pair_ok(v["primary"].as_str().unwrap(), on));
    }

    #[test]
    fn every_generated_pair_clears_the_contrast_floor() {
        for base in [
            "#de0a07", "#157d97", "#3b82f6", "#0f766e", "#ffdd00", "#808080", "#f8fafc", "#050505",
        ] {
            for scheme in [Scheme::Monochromatic, Scheme::Analogous] {
                let v = resolve(&StyleSpec {
                    base: base.into(),
                    scheme,
                    gradient: true,
                    pattern: Pattern::Dots,
                    ..Default::default()
                });
                for (bg, on) in [("primary", "on_primary"), ("accent", "on_accent")] {
                    let b = v[bg].as_str().unwrap();
                    let o = v[on].as_str().unwrap();
                    assert!(
                        pair_ok(b, o),
                        "{base}/{scheme:?}: {bg} {b} on {o} is unreadable"
                    );
                }
            }
        }
    }

    #[test]
    fn analogous_moves_the_hue_and_monochromatic_does_not() {
        let mono = resolve(&StyleSpec {
            base: "#de0a07".into(),
            scheme: Scheme::Monochromatic,
            ..Default::default()
        });
        let ana = resolve(&StyleSpec {
            base: "#de0a07".into(),
            scheme: Scheme::Analogous,
            ..Default::default()
        });
        let h = |v: &Value| rgb_to_hsl(parse_hex(v["accent"].as_str().unwrap()).unwrap()).h;
        assert!((h(&mono) - rgb_to_hsl((222, 10, 7)).h).abs() < 3.0);
        assert!(
            (h(&ana) - (rgb_to_hsl((222, 10, 7)).h + 28.0)).abs() < 4.0
                || (h(&ana) - (rgb_to_hsl((222, 10, 7)).h - 332.0)).abs() < 4.0
        );
    }

    #[test]
    fn invalid_input_falls_back_to_the_app_palette() {
        let v = resolve(&StyleSpec {
            base: "not-a-colour".into(),
            ..Default::default()
        });
        assert_eq!(v["base"], DEFAULT_BASE);
        // The default indigo is itself stepped by ~1% to clear the 4.5:1 floor with a white label —
        // today's look, now measurable rather than assumed.
        assert!(pair_ok(
            v["primary"].as_str().unwrap(),
            v["on_primary"].as_str().unwrap()
        ));
    }

    #[test]
    fn gradient_and_pattern_are_off_by_default_and_capped_to_the_three_treatments() {
        let v = resolve(&StyleSpec::default());
        assert!(v["gradient"].is_null());
        assert_eq!(v["pattern"], "none");
        let on = resolve(&StyleSpec {
            gradient: true,
            pattern: Pattern::Grid,
            ..Default::default()
        });
        assert!(on["gradient"].is_object());
        assert_eq!(on["pattern"], "grid");
        assert!(on["pattern_opacity"].as_f64().unwrap() <= 0.08);
    }
}
