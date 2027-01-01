//! Paired side darts on a simple front. All geometry is in the material plane.
use super::{
    DVec2, GarmentTemplate, Notch, NotchKind, SeamSpec, freeze_layouts, markings, panel_index,
    unused_id,
};
use crate::garment::seam::DEFAULT_SEAM_STIFFNESS;

// The lower mouth must be one leg length from the tip and one remaining
// side length from the new hem. Keep the solution continuous with zero intake.
fn lower_mouth(tip: DVec2, upper: DVec2, hem: DVec2, remaining: f64) -> Result<DVec2, String> {
    let r = tip.distance(upper);
    let d = tip.distance(hem);
    let x = (r * r + d * d - remaining * remaining) / (2. * d);
    let h = (r * r - x * x).sqrt();
    if !(d > 0.01 && h.is_finite() && h > 0.001 && (0.03..=0.5).contains(&r)) {
        return Err("No safe equal-leg solution: check dart tips and front length".into());
    }
    let axis = (hem - tip) / d;
    let base = tip + x * axis;
    let lower = base + axis.perp() * h * (upper - base).dot(axis.perp()).signum();
    if lower.y <= upper.y || !(0.003..=0.15).contains(&upper.distance(lower)) {
        return Err("Dart intake is outside the supported range".into());
    }
    Ok(lower)
}

pub(super) fn insert(
    t: &mut GarmentTemplate,
    front: &str,
    back: &str,
    extra: f64,
    spacing: f64,
    tip_y: f64,
    drop: f64,
) -> Result<(), String> {
    if front == back
        || !(0.5..=5.).contains(&extra)
        || !(6. ..=50.).contains(&spacing)
        || !(5. ..=65.).contains(&tip_y)
        || !(2. ..=25.).contains(&drop)
    {
        return Err("Use distinct panels and check bust dart dimensions in cm".into());
    }
    if t.grading.is_some()
        || !t.archive.is_empty()
        || !t.mirror_links.is_empty()
        || !t.trims.is_empty()
        || !t.graphics.is_empty()
        || !t.steam.is_empty()
        || !t.line_springs.is_empty()
        || !t.line_folds.is_empty()
        || !t.tacks.is_empty()
        || !t.pin_targets.is_empty()
        || !t.frozen_panels.is_empty()
        || !t.locked_panels.is_empty()
        || !t.solidified_panels.is_empty()
        || !t.deactivated_panels.is_empty()
        || t.panels
            .iter()
            .any(|p| !p.pins.is_empty() || !p.pin_points.is_empty())
        || t.panel_wraps
            .get(front)
            .is_some_and(|w| w.taper_per_m.is_some())
    {
        return Err("Bust darts require a simple ungraded project without holds, links, surface attachments or a tapered front".into());
    }
    let k = panel_index(t, front)?;
    let back_panel = &t.panels[panel_index(t, back)?];
    let rear = back_panel
        .polygon
        .as_ref()
        .ok_or("Expected a polygon back")?;
    rear.validate_outer_structure()?;
    for (name, direction) in [("side-left", -1.), ("side-right", 1.)] {
        let i = rear
            .edges
            .iter()
            .position(|e| e == name)
            .ok_or("Back sides must be outer edges")?;
        let j = (i + 1) % rear.points.len();
        let adjacent = if direction > 0. {
            (i + rear.points.len() - 1) % rear.points.len()
        } else {
            j
        };
        if (rear.points[j].y - rear.points[i].y) * direction <= 0.
            || !rear.edges[adjacent].starts_with("armhole-")
        {
            return Err("Expected matching underarm-to-hem directions on the back".into());
        }
    }
    freeze_layouts(t);
    let panel = &mut t.panels[k];
    let p = panel
        .polygon
        .as_mut()
        .ok_or("Bust darts require a polygon front")?;
    p.validate_outer_structure()?;
    let original_outline = p.validate_geometry()?;
    if matches!(
        panel.cutting.fold_edge.as_deref(),
        Some("side-left" | "side-right")
    ) {
        return Err("A cut-on-fold side cannot be split by a dart".into());
    }
    if !p.lines.is_empty() || !p.holes.is_empty() {
        return Err("Internal details need manual remapping".into());
    }
    let index = |name: &str| {
        p.edges
            .iter()
            .position(|e| e == name)
            .ok_or_else(|| format!("Missing {name} on front"))
    };
    let l = index("side-left")?;
    let r = index("side-right")?;
    let n = p.points.len();
    let left = p.points[(l + 1) % n];
    let right = p.points[r];
    if right.x - left.x < spacing / 100. + 0.06
        || (right.y - left.y).abs() > 0.002
        || !p.edges[(l + 1) % n].starts_with("armhole-")
        || !p.edges[(r + n - 1) % n].starts_with("armhole-")
    {
        return Err("Expected level underarms on a full front with separate sleeve joins".into());
    }
    let centre = (left.x + right.x) / 2.;
    let y = p.points.iter().map(|q| q.y).fold(f64::INFINITY, f64::min) + tip_y / 100.;
    let shift = DVec2::Y * (extra / 100.);
    // Translate the entire hem as a unit, including its handles, not the upper torso.
    let mut i = (r + 1) % n;
    if i == l {
        return Err("Missing hem between sides".into());
    }
    loop {
        p.points[i] += shift;
        if i == l {
            break;
        }
        let e = &p.edges[i];
        if e != "hem" && !e.starts_with("hem-") {
            return Err("Expected a continuous hem between the sides".into());
        }
        if let Some(handles) = p.curves.get_mut(e) {
            for h in handles {
                *h += shift;
            }
        }
        i = (i + 1) % n;
    }
    panel.pattern.height += shift.y;
    for (edge, sign, underarm) in [("side-right", 1., right), ("side-left", -1., left)] {
        if p.curves.contains_key(edge)
            || p.target_lengths.contains_key(edge)
            || p.notches.contains_key(edge)
            || p.corner_treatments.contains_key(edge)
        {
            return Err(format!("{edge} must be a straight unmarked edge"));
        }
        let idx = p
            .edges
            .iter()
            .position(|e| e == edge)
            .ok_or("Missing side")?;
        let hem = p.points[if sign > 0. {
            (idx + 1) % p.points.len()
        } else {
            idx
        }];
        let side = hem - shift - underarm;
        if side.y < drop / 100. + 0.05 {
            return Err("Dart mouth too close to hem".into());
        }
        let upper = underarm + side.normalize() * (drop / 100.);
        let tip = DVec2::new(centre + sign * spacing / 200., y);
        let lower = lower_mouth(tip, upper, hem, side.length() - drop / 100.)?;
        if (lower.x - upper.x) * sign > 1e-9 {
            return Err(
                "Lower mouth would spread outward; place the tip higher or mouth lower".into(),
            );
        }
        if !crate::garment::arrangement::point_in_outline(&original_outline, tip)
            || (upper.x - tip.x) * sign < 0.02
            || (lower.x - tip.x) * sign < 0.02
        {
            return Err("Dart tips must lie inside the front".into());
        }
        let id = unused_id("dart", t.seams.iter().map(|s| s.id.clone()));
        let names = [
            format!("{id}_leg_a"),
            format!("{id}_leg_b"),
            format!("{edge}-2"),
        ];
        // Never revive an orphaned marking or seam reference on a newly named edge.
        if names.iter().any(|name| {
            p.edges.contains(name)
                || panel.cutting.fold_edge.as_ref() == Some(name)
                || p.curves.contains_key(name)
                || p.target_lengths.contains_key(name)
                || p.notches.contains_key(name)
                || p.seam_allowances.contains_key(name)
                || p.corner_treatments.contains_key(name)
                || t.seams.iter().any(|s| {
                    s.references()
                        .any(|r| r.panel == front && r.edge.as_ref() == Some(name))
                })
        }) || t.inactive_seams.contains(&id)
            || t.seam_tears.contains_key(&id)
            || t.seam_zippers.contains_key(&id)
            || t.seam_folds.contains_key(&id)
            || t.seam_strengths.contains_key(&id)
        {
            return Err("Dart ID collision with existing geometry or metadata".into());
        }
        let mut joins = t.seams.iter_mut().filter(|s| {
            s.references()
                .any(|b| (b.panel == front || b.panel == back) && b.edge.as_deref() == Some(edge))
        });
        let s = joins.next().ok_or("Missing side seam")?;
        if joins.next().is_some()
            || !s.a_tail.is_empty()
            || !s.b_tail.is_empty()
            || !s.notches.is_empty()
            || t.inactive_seams.contains(&s.id)
            || t.seam_tears.contains_key(&s.id)
            || t.seam_zippers.contains_key(&s.id)
            || t.seam_folds.contains_key(&s.id)
            || t.seam_strengths.contains_key(&s.id)
        {
            return Err("Expected one active plain seam on each side".into());
        }
        let (head, tail, opposite) = if s.a.panel == front {
            (&mut s.a, &mut s.a_tail, &s.b)
        } else {
            (&mut s.b, &mut s.b_tail, &s.a)
        };
        if head.panel != front
            || opposite.panel != back
            || (head.reversed ^ opposite.reversed ^ s.reverse_b)
            || [head as &_, opposite]
                .iter()
                .any(|b| b.edge.as_deref() != Some(edge) || b.range != [0., 1.])
        {
            return Err("Both sides must join full matching front and back edges".into());
        }
        // B reversal applies to the whole chain. Per-reference reversal also
        // reverses the order of the two new portions of the original edge.
        let mut after = head.clone();
        after.edge = Some(names[2].clone());
        if head.reversed {
            std::mem::swap(head, &mut after);
        }
        tail.push(after);
        let leg = |name: &String| {
            let mut b = head.clone();
            b.edge = Some(name.clone());
            b.reversed = false;
            b
        };
        let dart = SeamSpec {
            id,
            a: leg(&names[0]),
            b: leg(&names[1]),
            a_tail: vec![],
            b_tail: vec![],
            reverse_b: true,
            notches: vec![],
            allow_ease: false,
            stiffness: DEFAULT_SEAM_STIFFNESS,
        };
        let offset = markings::DART_MOUTH_NOTCH_OFFSET_M / upper.distance(tip);
        for (name, at) in [(&names[0], offset), (&names[1], 1. - offset)] {
            p.notches.insert(
                name.clone(),
                vec![Notch::new(
                    at,
                    markings::DART_MOUTH_NOTCH_LENGTH_M,
                    NotchKind::Slit,
                )],
            );
        }
        if let Some(width) = p.seam_allowances.get(edge).copied() {
            for name in &names {
                p.seam_allowances.insert(name.clone(), width);
            }
        }
        let cut = if sign > 0. {
            [upper, tip, lower]
        } else {
            [lower, tip, upper]
        };
        p.points.splice(idx + 1..idx + 1, cut);
        p.edges.splice(idx + 1..idx + 1, names);
        t.seams.push(dart);
    }
    Ok(())
}
