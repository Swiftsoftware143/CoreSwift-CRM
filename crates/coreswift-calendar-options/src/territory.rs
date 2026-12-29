//! Service-area routing: which staff or subcontractors cover a customer's address.

use crate::model::{CustomerLocation, ServiceArea};

fn norm(s: &str) -> String {
    s.trim().to_ascii_uppercase()
}

fn norm_county(s: &str) -> String {
    let s = norm(s);
    s.trim_end_matches(" COUNTY")
        .trim_end_matches(" PARISH")
        .trim()
        .to_string()
}

/// Five-digit zip from "33101-1234" or " 33101 ".
pub fn zip5(z: &str) -> String {
    z.trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .take(5)
        .collect()
}

/// Miles between two points (haversine).
pub fn miles_between(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 3958.8_f64;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

pub fn area_covers(area: &ServiceArea, loc: &CustomerLocation) -> bool {
    match area {
        ServiceArea::Nationwide => true,
        ServiceArea::Zips { zips } => {
            let Some(z) = loc.zip.as_deref().map(zip5).filter(|z| !z.is_empty()) else {
                return false;
            };
            zips.iter().any(|pat| {
                let pat = pat.trim();
                match pat.strip_suffix('*') {
                    Some(prefix) => !prefix.is_empty() && z.starts_with(prefix),
                    None => zip5(pat) == z,
                }
            })
        }
        ServiceArea::Radius { lat, lon, miles } => match (loc.lat, loc.lon) {
            (Some(a), Some(b)) => miles_between(*lat, *lon, a, b) <= *miles,
            _ => false,
        },
        ServiceArea::States { states } => {
            let Some(st) = loc.state.as_deref().map(norm) else {
                return false;
            };
            states.iter().any(|s| norm(s) == st)
        }
        ServiceArea::Counties { counties } => {
            let (Some(st), Some(co)) = (
                loc.state.as_deref().map(norm),
                loc.county.as_deref().map(norm_county),
            ) else {
                return false;
            };
            counties
                .iter()
                .any(|c| norm(&c.state) == st && norm_county(&c.county) == co)
        }
    }
}

pub fn covers(areas: &[ServiceArea], loc: &CustomerLocation) -> bool {
    areas.iter().any(|a| area_covers(a, loc))
}

pub fn needs_coordinates(areas: &[ServiceArea]) -> bool {
    areas
        .iter()
        .any(|a| matches!(a, ServiceArea::Radius { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CountyRef;

    fn loc(zip: &str, state: &str, county: &str) -> CustomerLocation {
        CustomerLocation {
            zip: Some(zip.into()),
            state: Some(state.into()),
            county: Some(county.into()),
            ..Default::default()
        }
    }

    #[test]
    fn zips_exact_and_prefix() {
        let a = ServiceArea::Zips {
            zips: vec!["33101".into(), "331*".into()],
        };
        assert!(area_covers(&a, &loc("33101-2222", "FL", "Miami-Dade")));
        assert!(area_covers(&a, &loc("33139", "FL", "Miami-Dade")));
        assert!(!area_covers(&a, &loc("32801", "FL", "Orange")));
        assert!(!area_covers(
            &ServiceArea::Zips {
                zips: vec!["*".into()]
            },
            &loc("32801", "FL", "Orange")
        ));
    }

    #[test]
    fn states_and_counties() {
        let st = ServiceArea::States {
            states: vec!["fl".into(), "GA".into()],
        };
        assert!(area_covers(&st, &loc("30301", "GA", "Fulton")));
        assert!(!area_covers(&st, &loc("10001", "NY", "New York")));
        let co = ServiceArea::Counties {
            counties: vec![CountyRef {
                state: "FL".into(),
                county: "Orange County".into(),
            }],
        };
        assert!(area_covers(&co, &loc("32801", "FL", "orange")));
        assert!(!area_covers(&co, &loc("33101", "FL", "Miami-Dade")));
    }

    #[test]
    fn radius_needs_coordinates() {
        // Miami to Fort Lauderdale is about 25 miles.
        let a = ServiceArea::Radius {
            lat: 25.7617,
            lon: -80.1918,
            miles: 30.0,
        };
        let mut l = CustomerLocation {
            lat: Some(26.1224),
            lon: Some(-80.1373),
            ..Default::default()
        };
        assert!(area_covers(&a, &l));
        l.lat = Some(28.5383); // Orlando
        l.lon = Some(-81.3792);
        assert!(!area_covers(&a, &l));
        assert!(!area_covers(
            &a,
            &CustomerLocation {
                zip: Some("33101".into()),
                ..Default::default()
            }
        ));
    }

    #[test]
    fn nationwide_covers_anything() {
        assert!(covers(
            &[ServiceArea::Nationwide],
            &CustomerLocation::default()
        ));
    }
}
