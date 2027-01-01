//! Localize measured fit issues on the material pattern, not the folded 3D surface.
use super::{CompiledGarment, DVec2, Value, brief, cm, json};

// A triage radius, not a physical limit or a claim that a seam caused the issue.
const NEAR_M: f64 = 0.02;
const MAX_PER_KIND: usize = 6;

fn material(g: &CompiledGarment, point: [(usize, f64); 2]) -> DVec2 {
    point.into_iter().map(|(i, w)| g.mesh.uv[i] * w).sum()
}

/// The two sides of each active stitch pair refer to the actual sewn intervals.
/// Never interpolate between pairs: a tear or a chain joint can separate them.
fn nearby(g: &CompiledGarment, location: &Value) -> Option<Value> {
    let id = location["piece"].as_str()?;
    let panel = g.panels.iter().find(|p| p.id == id)?;
    let uv = DVec2::new(
        location["at_cm"][0].as_f64()?,
        location["at_cm"][1].as_f64()?,
    ) / 100.;
    let mut hits = Vec::new();
    for seam in &g.seams {
        let nearest = seam
            .pairs
            .iter()
            .flat_map(|[a, b]| [(*a, *b), (*b, *a)])
            .filter(|(p, _)| panel.vertices.contains(&p[0].0))
            .map(|(p, q)| (uv.distance(material(g, p)), q))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, q)) = nearest
            && distance <= NEAR_M
        {
            hits.push((distance, seam, q));
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let rows: Vec<_> = hits
        .iter()
        .take(3)
        .map(|(distance, s, q)| {
            let partner = g.panels.iter().find(|p| p.vertices.contains(&q[0].0));
            let pos = material(g, *q);
            json!({"seam":s.id,"sample_distance_cm":cm(*distance),"partner":partner.map(|p|&p.id),
            "partner_at_cm":[cm(pos.x),cm(pos.y)]})
        })
        .collect();
    Some(json!({"count":hits.len(),"nearest":rows}))
}

fn local_issue(g: &CompiledGarment, kind: &str, spot: &Value, ready: bool) -> Value {
    // A pressure anchor lives on the body. A nearest cloth vertex without a
    // matching panel hint may belong to another layer, especially at a seam.
    let ambiguous = kind == "pressure"
        && (spot["cause_panel"].as_str().is_none()
            || spot["cause_panel"] != spot["where"]["piece"]);
    let location = if ambiguous {
        &Value::Null
    } else {
        &spot["where"]
    };
    let matches = nearby(g, location);
    let count = matches.as_ref().and_then(|v| v["count"].as_u64());
    let test = match count {
        _ if !ready || ambiguous => None,
        None => Some("Locate the affected cloth on the drape before choosing a pattern change."),
        Some(0) if spot["zone"] == "axilla" => Some(
            "Check sleeve rotation and underarm placement first. Compare a local width trial with shoulder, neck and sleeve lengths fixed. Do not infer a short side seam from the body zone.",
        ),
        Some(0) => Some(
            "Inspect grain, material stretch and local ease on this panel. Keep adjoining seam lengths fixed for the first comparison.",
        ),
        Some(1) => Some(
            "Walk the named join and its partner between notches. Check intended ease and orientation before testing one local adjustment.",
        ),
        _ => Some(
            "Compare each incident join separately with preview_refit. Hold the other lengths fixed; check the corner and nearby band before resizing a whole panel.",
        ),
    };
    let evidence = if kind == "strain" {
        json!({"peak_percent":spot["worst"],"limit_percent":spot["limit_percent"]})
    } else {
        json!({"zone":spot["zone"],"p95_kpa":spot["p95_kpa"],"peak_kpa":spot["peak_kpa"],"limit_kpa":spot["limit_kpa"],"source":spot["cause_kind"],"source_label":spot["cause"]})
    };
    let basis = if ambiguous {
        "unattributed_body_contact"
    } else if kind == "pressure" {
        "nearest_vertex_on_inferred_panel"
    } else {
        "vertex_of_peak_triangle"
    };
    json!({"kind":kind,"location_basis":basis,"measured":evidence,"piece":location["piece"],"at_cm":location["at_cm"],"stitches":matches,"suggested_test":test})
}

/// Snapshots can contain a transferred drape with zero velocity after edits.
/// Only a simulation response itself can attest to advancement through settling.
pub fn diagnose_fit(g: &CompiledGarment, report: &Value) -> Value {
    let mut result = diagnosis(g, report, false);
    result["check"] = brief(report);
    result
}

pub fn simulation_check(g: &CompiledGarment, report: &Value, advanced_to_rest: bool) -> Value {
    let mut check = brief(report);
    if check["review_required"] == true {
        check["diagnosis"] = diagnosis(g, report, advanced_to_rest);
    }
    check
}

fn diagnosis(g: &CompiledGarment, report: &Value, advanced_to_rest: bool) -> Value {
    let open = &report["seams"]["open"];
    let hotspots = report["comfort"]["hotspots"].as_array();
    let stage = if report["simulation_paused"] == true || report["simulated"] != true {
        "placement_or_simulation"
    } else if report["inside_body"]
        .as_array()
        .is_none_or(|a| !a.is_empty())
    {
        "body_contact"
    } else if report["settling"]["settled"] != true {
        "settling"
    } else if open.as_array().is_none_or(|a| !a.is_empty()) {
        "assembly"
    } else if report["pressure_measured"] != true || hotspots.is_none() {
        "missing_comfort"
    } else if !advanced_to_rest {
        "snapshot_only"
    } else {
        "local_review"
    };
    let ready = stage == "local_review";
    let mut issues = Vec::new();
    let mut total = 0;
    for (kind, rows) in [
        ("strain", report["strain_over_limit"].as_array()),
        ("pressure", hotspots),
    ] {
        let mut spots: Vec<_> = rows
            .into_iter()
            .flatten()
            .filter(|v| {
                kind == "strain"
                    || v["over_limit"] == true
                    || v["ratio"].as_f64().is_some_and(|r| r > 1.)
            })
            .collect();
        let ratio = |s: &Value| {
            if kind == "strain" {
                s["worst"].as_f64().unwrap_or(0.)
                    / s["limit_percent"].as_f64().unwrap_or(1.).max(1e-9)
            } else {
                s["ratio"].as_f64().unwrap_or(0.)
            }
        };
        spots.sort_by(|a, b| ratio(b).total_cmp(&ratio(a)));
        total += spots.len();
        issues.extend(
            spots
                .into_iter()
                .take(MAX_PER_KIND)
                .map(|spot| local_issue(g, kind, spot, ready)),
        );
    }
    json!({"stage":stage,"open_seams":open,"side_fins":report["side_fins"],
        "issue_count":total,"truncated":total>issues.len(),"issues":issues,"applied":false,
        "sample_radius_cm":cm(NEAR_M),"limitations":"Proximity is not causation. Distances use rounded material locations and discrete sewn samples, not continuous curves. Empty matches do not rule out transmitted load. Null means no location. Only a fresh simulate response reaching rest can suggest tests. Resolve blockers before changing the cut."})
}
