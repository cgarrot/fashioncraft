//! Authored stitch lines, independent of placement, mesh resolution and drape gaps.
mod shoulder;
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
            if s.references().any(|r| r.reversed) {
                row["a_reversed"] = json!(s.side(false).map(|r| r.reversed).collect::<Vec<_>>());
                row["b_reversed"] = json!(s.side(true).map(|r| r.reversed).collect::<Vec<_>>());
            }
            // Existing seams stay in order. New dart legs have no previous measurement.
            if let Some(old) = before {
                row["before"] = json!(
                    old.seams
                        .get(i)
                        .filter(|prev| prev.id == s.id)
                        .and_then(|_| measurements(old, i))
                );
            }
        }
        rows.push(row);
    }
    json!({"active":t.seams.len()-skipped-open_zippers,"open_zippers_reviewed":open_zippers,"inactive_skipped":skipped,
        "review_count":flagged,"threshold_mm":REVIEW_MM,"truncated":!full && flagged>rows.len(),
        "seams":rows,"note":"Full rest paths, including open zipper lengths. Null means unmeasured. Ease permission is not intent; review excess, stretch and gathers separately from 3D closure."})
}

// Use the same size selection as compilation. Never fall back to the base
// pattern on a grading error: a null count also triggers review in brief().
fn sized_review(t: &GarmentTemplate, full: bool) -> Result<Value, String> {
    if let Some(grading) = &t.grading {
        grading.validate()?;
    }
    let sized = crate::garment::grading::apply::view(t)?;
    let mut report = review(sized.as_ref().unwrap_or(t), None, full);
    report["graded_view"] = json!(sized.is_some());
    Ok(report)
}

pub fn rest_review(t: &GarmentTemplate) -> Value {
    sized_review(t, false).unwrap_or_else(|e| json!({"review_count":null,"error":e}))
}

pub fn refit_feedback(mut message: String, fit: &[String], t: &GarmentTemplate) -> String {
    if !fit.is_empty() {
        message.push_str("\n2D review (preview_refit {} for all): ");
        message.push_str(&rest_review(t).to_string());
    }
    message
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SideShape {
    front: String,
    back: String,
    front_cm: f64,
    back_cm: f64,
    zone: Zone,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Zone {
    MidSide,
    Underarm,
    ArmholePivot,
}

/// Move the lower endpoint along a circle about the shoulder, keeping the
/// downward branch. A curved armhole would need its handles rotated as well.
fn pivot_dy(span: glam::DVec2, dx: f64) -> Result<f64, String> {
    let x = span.x + dx;
    let y = (span.length_squared() - x * x).sqrt();
    if !(span.y >= 0.05 && y >= 0.05 && (y - span.y).abs() <= 0.03) {
        return Err("Armhole pivot requires at least 5 cm drop and at most 3 cm vertical travel; try a smaller change".into());
    }
    Ok(y - span.y)
}

/// Positive widths add cloth, half at each side. The two panels need not receive equal shares.
fn shape_edit(t: &GarmentTemplate, input: &Value) -> Result<Value, String> {
    let shape: SideShape =
        serde_json::from_value(input.clone()).map_err(|e| format!("side_shape: {e}"))?;
    if shape.front == shape.back || (shape.front_cm == 0. && shape.back_cm == 0.) {
        return Err(
            "Choose distinct front and back panels and at least one nonzero width change".into(),
        );
    }
    if !super::can_separate_refit(t) || !t.trims.is_empty() {
        return Err(
            "Use manual review for constrained or trimmed projects; do not remove holds or trims"
                .into(),
        );
    }
    let mut moves = Vec::new();
    let mut bends = Vec::new();
    for (id, cm) in [(&shape.front, shape.front_cm), (&shape.back, shape.back_cm)] {
        let panel = t
            .panels
            .iter()
            .find(|p| &p.id == id)
            .ok_or_else(|| format!("Unknown panel {id}"))?;
        if t.mirror_links
            .iter()
            .any(|link| &link.a == id || &link.b == id)
        {
            return Err(format!(
                "{id} is mirror-linked; review both members manually"
            ));
        }
        let poly = super::polygon_of(panel)?;
        if !cm.is_finite()
            || cm.abs() > 6.
            || t.panel_wraps
                .get(id)
                .is_some_and(|w| w.taper_per_m.is_some())
        {
            return Err(format!(
                "{id}: use a bodice without a tapered wrap and change its width by at most 6 cm"
            ));
        }
        let mut left = None;
        for (edge, sign) in [("side-left", -1.), ("side-right", 1.)] {
            let i = super::segment_index(panel, edge)?;
            let n = poly.points.len();
            let j = (i + 1) % n;
            let (top, bottom, adjacent) = if poly.points[i].y < poly.points[j].y {
                (i, j, (i + n - 1) % n)
            } else {
                (j, i, j)
            };
            let (a, b) = (poly.points[top], poly.points[bottom]);
            let neighbour = &poly.edges[adjacent];
            if b.y - a.y < 0.10
                || !(neighbour.starts_with("armhole-") || neighbour.starts_with("sleeve-under-"))
            {
                return Err(format!(
                    "{id}.{edge} must run from an underarm toward the hem"
                ));
            }
            if let Some((x, y)) = left {
                if a.x <= x || b.x <= y {
                    return Err(format!(
                        "{id}: expected left and right in local pattern coordinates"
                    ));
                }
            } else {
                left = Some((a.x, b.x));
            }
            if cm == 0. {
                continue;
            }
            let dx = sign * cm / 200.;
            match shape.zone {
                Zone::Underarm => moves.push(json!([id, [top], [dx, 0.]])),
                Zone::ArmholePivot => {
                    let shoulder = if adjacent == top {
                        (top + 1) % n
                    } else {
                        adjacent
                    };
                    let suffix = edge.strip_prefix("side-").unwrap();
                    let beyond = if adjacent == top {
                        shoulder
                    } else {
                        (shoulder + n - 1) % n
                    };
                    if neighbour != &format!("armhole-{suffix}")
                        || poly.edges[beyond] != format!("shoulder-{suffix}")
                        || poly.curves.contains_key(neighbour)
                    {
                        return Err(format!(
                            "{id}: pivot requires a single straight armhole-{suffix} between shoulder and side"
                        ));
                    }
                    let dy = pivot_dy(a - poly.points[shoulder], dx)?;
                    if b.y - a.y - dy < 0.10 {
                        return Err(format!("{id}: pivot leaves too little side length"));
                    }
                    moves.push(json!([id, [top], [dx, dy]]));
                }
                // At t=1/2 the cubic's two interior Bernstein weights sum to 3/4.
                Zone::MidSide => bends.push(json!([id, edge, [dx * 4. / 3., 0.]])),
            }
        }
    }
    for edge in ["side-left", "side-right"] {
        let touches = |r: &crate::garment::seam::BoundaryRef| {
            (r.panel == shape.front || r.panel == shape.back) && r.edge.as_deref() == Some(edge)
        };
        let mut seams = t.seams.iter().filter(|s| s.references().any(touches));
        let Some(s) = seams.next() else {
            return Err(format!("Missing side seam for {edge}"));
        };
        if seams.next().is_some()
            || !s.a_tail.is_empty()
            || !s.b_tail.is_empty()
            || !touches(&s.a)
            || !touches(&s.b)
            || s.a.panel == s.b.panel
            || s.a.range != [0., 1.]
            || s.b.range != [0., 1.]
            || t.inactive_seams.contains(&s.id)
            || t.seam_tears
                .get(&s.id)
                .is_some_and(|tears| !tears.is_empty())
            || t.seam_zippers.contains_key(&s.id)
        {
            return Err(format!(
                "{edge} requires one active full side seam between these panels, without a zipper"
            ));
        }
    }
    Ok(json!({"op":"StyleLine","fields":{"moves":moves,"bends":bends,"scales":[]}}))
}

/// The ordinary authoring transaction on a private candidate. Never install or simulate it.
pub fn preview_refit(t: &GarmentTemplate, args: &Value) -> Result<Value, String> {
    let fields = args.as_object().ok_or("Expected an object")?;
    if fields.len() > 1
        || fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "scales" | "side_shape" | "bust_darts" | "shoulder_slope" | "sleeve_pitch"
            )
        })
    {
        return Err(
            "Choose only one of scales, side_shape, shoulder_slope, sleeve_pitch or bust_darts; pass {} to inspect the project"
                .into(),
        );
    }
    if !fields.is_empty() && t.grading.is_some() {
        return Err("Inspect the active size only; review graded alterations manually".into());
    }
    if !t.steam.is_empty()
        && (fields.contains_key("side_shape") || fields.contains_key("shoulder_slope"))
    {
        return Err("Review steamed cloth manually; reshaping can move material treatments".into());
    }
    let mut sleeves = None;
    let mut pitch = None;
    let local = if let Some(v) = fields.get("sleeve_pitch") {
        let (edit, motion) = shoulder::pitch(t, v)?;
        pitch = Some(motion);
        Some(edit)
    } else if let Some(v) = fields.get("shoulder_slope") {
        let (edit, changes) = shoulder::edit(t, v)?;
        sleeves = Some(changes);
        Some(edit)
    } else if let Some(v) = fields.get("bust_darts") {
        let params = v.as_object().ok_or("bust_darts requires an object")?;
        if params.keys().any(|k| {
            !matches!(
                k.as_str(),
                "front" | "back" | "extra_cm" | "tip_spacing_cm" | "tip_y_cm" | "mouth_drop_cm"
            )
        }) {
            return Err("Unknown bust_darts field".into());
        }
        Some(json!({"op":"BustDarts","fields":v}))
    } else {
        fields
            .get("side_shape")
            .map(|v| shape_edit(t, v))
            .transpose()?
    };
    let candidate = if let Some(edit) = &local {
        let cmd = crate::agent_edit::parse(
            edit["op"].as_str().ok_or("Missing operation")?,
            &edit["fields"],
        )?;
        Some(authoring::apply(t, cmd)?.template)
    } else if fields.contains_key("scales") {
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
        None => sized_review(t, true)?,
    };
    if let Some(edit) = local {
        result["edit_if_accepted"] = edit;
        result["scope"] = if let Some(motion) = pitch {
            result["placement_trial"] = motion;
            json!(
                "One sleeve's initial 3D placement only, around its wrapped crown. Positive turns its longitudinal axis toward world +Z. Not a pattern or draped pose change. No collision check here. Discard after any edit; inspect placement and simulate afresh."
            )
        } else if let Some(changes) = sleeves {
            result["sleeves"] = changes;
            json!(
                "Straight shoulder slope and paired sleeve crowns only; not a 3D sleeve rotation. Tapered wraps can change placement after normalization. Check placement, grain, stripes and drape. Discard after any edit."
            )
        } else if fields.contains_key("bust_darts") {
            json!(
                "Length only, with two real cut-and-sewn darts. No automatic apex inference, width gain or fit guarantee. Review new seams (before: null); discard after any edit."
            )
        } else {
            json!(
                "Flat panel width, not body girth. Review adjoining arcs before editing. Discard this payload after any change to the project."
            )
        };
    }
    result["candidate"] = json!(candidate.is_some());
    result["applied"] = json!(false);
    result["simulated"] = json!(false);
    result["fit_verified"] = json!(false);
    Ok(result)
}
