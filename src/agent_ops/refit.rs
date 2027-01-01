//! Authored stitch lines, independent of placement, mesh resolution and drape gaps.
use super::{Command, GarmentTemplate, Value, authoring, json, label, reference_length};

// Same review threshold as walk_seams, but compare before rounding.
const REVIEW_MM: f64 = 2.;

fn mm(v: f64) -> f64 {
    (v * 10.).round() / 10.
}

fn measurements(t: &GarmentTemplate, index: usize) -> Option<Value> {
    let seam = &t.seams[index];
    let side = |b| {
        seam.side(b)
            .map(|r| {
                let panel = t.panels.iter().find(|p| p.id == r.panel)?;
                let [lo, hi] = r.range;
                if panel.polygon.is_some() != r.edge.is_some()
                    || !(lo >= 0. && hi <= 1. && hi - lo >= 1e-9)
                {
                    return None;
                }
                reference_length(t, r).filter(|v| v.is_finite() && *v > 0.)
            })
            .sum::<Option<f64>>()
    };
    let (a, b) = (1000. * side(false)?, 1000. * side(true)?);
    if !(a.is_finite() && b.is_finite() && a > 0. && b > 0.) {
        return None;
    }
    let mut start = [0., 0.];
    let mut intervals = Vec::new();
    for (i, end) in seam.notches.iter().copied().chain([[1., 1.]]).enumerate() {
        if !(end[0] > start[0] && end[1] > start[1] && end[0] <= 1. && end[1] <= 1.) {
            return None;
        }
        let delta = a * (end[0] - start[0]) - b * (end[1] - start[1]);
        if !seam.notches.is_empty() && delta.abs() > REVIEW_MM + 1e-8 {
            intervals.push(json!({"interval":i+1,"a_minus_b_mm":mm(delta)}));
        }
        start = end;
    }
    Some(json!({"a_mm":mm(a),"b_mm":mm(b),"a_minus_b_mm":mm(a-b),
        "ease_allowed":seam.allow_ease,"intervals_to_review":intervals,
        "review":(a-b).abs() > REVIEW_MM + 1e-8 || !intervals.is_empty()}))
}

fn review(t: &GarmentTemplate, before: Option<&GarmentTemplate>, full: bool) -> Value {
    let mut rows = vec![];
    let mut flagged = 0;
    let mut skipped = 0;
    let unsewn: std::collections::BTreeSet<_> = t
        .deactivated_panels
        .iter()
        .filter(|p| p.sewing)
        .map(|p| p.panel.as_str())
        .collect();
    let mut open_zippers = 0;
    for (i, s) in t.seams.iter().enumerate() {
        if t.inactive_seams.contains(&s.id)
            || s.references().any(|r| unsewn.contains(r.panel.as_str()))
        {
            skipped += 1;
            continue;
        }
        // A fully open zipper does not sew today, but its complete tracks still need to match.
        let open = t.seam_zippers.get(&s.id).is_some_and(|z| z.closed <= 1e-9);
        open_zippers += usize::from(open);
        let m = measurements(t, i);
        let needs_review = m.as_ref().is_none_or(|v| v["review"] == true);
        flagged += usize::from(needs_review);
        if !full && (!needs_review || rows.len() >= 5) {
            continue;
        }
        let mut row = json!({"id":s.id,"rest":m,"review":needs_review});
        if open {
            row["fully_open_zipper"] = json!(true);
        }
        if full {
            row["a"] = json!(s.side(false).map(label).collect::<Vec<_>>());
            row["b"] = json!(s.side(true).map(label).collect::<Vec<_>>());
            row["reverse_b"] = json!(s.reverse_b);
            // FitPieces changes geometry and ease permissions, not seam order or IDs.
            if let Some(old) = before {
                row["before"] = json!(measurements(old, i));
            }
        }
        rows.push(row);
    }
    json!({"active":t.seams.len()-skipped-open_zippers,"open_zippers_reviewed":open_zippers,"inactive_skipped":skipped,
        "review_count":flagged,"threshold_mm":REVIEW_MM,"truncated":!full && flagged>rows.len(),
        "seams":rows,"note":"Full rest paths, including open zipper lengths. Null means unmeasured. Ease permission is not intent; review excess, stretch and gathers separately from 3D closure."})
}

pub fn rest_review(t: &GarmentTemplate) -> Value {
    review(t, None, false)
}

pub fn refit_feedback(mut message: String, fit: &[String], t: &GarmentTemplate) -> String {
    if !fit.is_empty() {
        message.push_str("\n2D review (preview_refit {} for all): ");
        message.push_str(&rest_review(t).to_string());
    }
    message
}

/// The ordinary authoring transaction on a private candidate. Never install or simulate it.
pub fn preview_refit(t: &GarmentTemplate, args: &Value) -> Result<Value, String> {
    let fields = args.as_object().ok_or("Expected an object")?;
    if fields.keys().any(|k| k != "scales") {
        return Err("Only scales is accepted; omit it to inspect the current project".into());
    }
    let candidate = if fields.contains_key("scales") {
        let cmd = crate::agent_edit::parse("FitPieces", args)?;
        let Command::FitPieces { scales } = &cmd else {
            unreachable!()
        };
        let mut seen = std::collections::HashSet::new();
        for (id, _) in scales {
            if !seen.insert(id) {
                return Err(format!("Duplicate scale for {id}"));
            }
        }
        Some(authoring::apply(t, cmd)?.template)
    } else {
        None
    };
    let mut result = match &candidate {
        Some(after) => review(after, Some(t), true),
        None => review(t, None, true),
    };
    result["candidate"] = json!(candidate.is_some());
    result["applied"] = json!(false);
    result["simulated"] = json!(false);
    result["fit_verified"] = json!(false);
    Ok(result)
}
