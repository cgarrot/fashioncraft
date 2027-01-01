//! A bounded slope trial for straight armholes and two straight cap edges.
use super::super::{Panel, can_separate_refit, polygon_of, segment_index};
use super::{GarmentTemplate, Value, json};
use glam::DVec2;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    front: String,
    back: String,
    drop_cm: f64,
}

// Follow the sewn endpoint, not the side implied by the sleeve name.
fn partner<'a>(
    t: &'a GarmentTemplate,
    id: &str,
    edge: &str,
    start: bool,
) -> Result<(&'a str, &'a str, bool), String> {
    let matches =
        |r: &crate::garment::seam::BoundaryRef| r.panel == id && r.edge.as_deref() == Some(edge);
    let mut seams = t.seams.iter().filter(|s| s.references().any(matches));
    let err =
        || format!("{id}.{edge}: expected one full active join without tears, notches or zipper");
    let s = seams.next().ok_or_else(err)?;
    if seams.next().is_some()
        || !s.a_tail.is_empty()
        || !s.b_tail.is_empty()
        || !s.notches.is_empty()
        || s.a.range != [0., 1.]
        || s.b.range != [0., 1.]
        || t.inactive_seams.contains(&s.id)
        || t.seam_zippers.contains_key(&s.id)
        || t.seam_tears.get(&s.id).is_some_and(|v| !v.is_empty())
    {
        return Err(err());
    }
    let other = if matches(&s.a) { &s.b } else { &s.a };
    Ok((
        &other.panel,
        other.edge.as_deref().ok_or_else(err)?,
        start ^ s.reverse_b ^ s.a.reversed ^ s.b.reversed,
    ))
}

fn panel<'a>(t: &'a GarmentTemplate, id: &str) -> Result<&'a Panel, String> {
    // Both trials operate on authored base anchors; compilation can instead use graded points.
    if t.grading.is_some() {
        return Err("Review graded patterns manually before shoulder or placement trials".into());
    }
    if t.mirror_links.iter().any(|m| m.a == id || m.b == id) {
        return Err(format!("Review mirror-linked {id} manually"));
    }
    let p = t
        .panels
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Unknown panel {id}"))?;
    let poly = polygon_of(p)?;
    if !poly.lines.is_empty()
        || !poly.holes.is_empty()
        || !poly.target_lengths.is_empty()
        || !poly.notches.is_empty()
    {
        return Err(format!(
            "Review internal features, targets or notches on {id} manually"
        ));
    }
    Ok(p)
}

// Apex above a horizontal base, with independently specified cap lengths.
fn crown(l: DVec2, r: DVec2, a: f64, b: f64) -> Result<DVec2, String> {
    let span = r.x - l.x;
    let x = (span * span + a * a - b * b) / (2. * span);
    let h = (a * a - x * x).sqrt();
    if !((l.y - r.y).abs() < 1e-9
        && span > 0.08
        && x >= 0.02
        && span - x >= 0.02
        && h >= 0.025
        && h.is_finite())
    {
        return Err(
            "Cannot true this sleeve cap on a level base; reduce the drop or review manually"
                .into(),
        );
    }
    Ok(l + DVec2::new(x, -h))
}

pub(super) fn edit(t: &GarmentTemplate, v: &Value) -> Result<(Value, Value), String> {
    let trial: Trial =
        serde_json::from_value(v.clone()).map_err(|e| format!("shoulder_slope: {e}"))?;
    let dy = trial.drop_cm / 100.;
    if trial.front == trial.back
        || !(0.001..=0.015).contains(&dy.abs())
        || !can_separate_refit(t)
        || !t.trims.is_empty()
    {
        return Err(
            "Choose separate front/back, absolute drop 0.1–1.5 cm, no holds or trims".into(),
        );
    }
    let mut moves = vec![];
    let mut changes = vec![];
    let mut seen = std::collections::BTreeSet::from([trial.front.as_str(), trial.back.as_str()]);
    for (side, sign) in [("left", -1.), ("right", 1.)] {
        let shoulder = format!("shoulder-{side}");
        let arm = format!("armhole-{side}");
        let mut sleeve = None;
        let mut lengths = [0.; 2];
        for (id, mate) in [(&trial.front, &trial.back), (&trial.back, &trial.front)] {
            let p = panel(t, id)?;
            let poly = polygon_of(p)?;
            let pts = &poly.points;
            let n = pts.len();
            let i = segment_index(p, &shoulder)?;
            let j = segment_index(p, &arm)?;
            let right = sign > 0.;
            let outer = if right { (i + 1) % n } else { i };
            let neck = if right { i } else { (i + 1) % n };
            let pit = if right { (j + 1) % n } else { j };
            if outer != if right { j } else { (j + 1) % n }
                || poly.edges[if right { pit } else { (j + n - 1) % n }] != format!("side-{side}")
                || !poly.edges[if right { (i + n - 1) % n } else { neck }].starts_with("neck-")
                || poly.curves.contains_key(&arm)
                || poly.curves.contains_key(&shoulder)
                || partner(t, id, &shoulder, !right)? != (mate.as_str(), shoulder.as_str(), !right)
            {
                return Err(format!(
                    "{id}: need matching straight shoulders from neck to straight armholes in clockwise board order"
                ));
            }
            let span = pts[outer] - pts[neck];
            let y = span.y + dy;
            let x = (span.length_squared() - y * y).sqrt();
            let next = pts[neck] + DVec2::new(sign * x, y);
            let delta = next - pts[outer];
            if !(sign * span.x >= 0.04
                && x >= 0.04
                && y >= 0.
                && delta.length() <= 0.025
                && pts[pit].y - next.y >= 0.05)
            {
                return Err(format!("Unsafe shoulder travel or armhole depth on {id}"));
            }
            let (sid, cap, at_start) = partner(t, id, &arm, right)?;
            let idx = match (cap, at_start) {
                ("cap-left", false) => 0,
                ("cap-right", true) => 1,
                _ => return Err("Armhole must sew shoulder to sleeve crown".into()),
            };
            if sleeve.replace(sid).is_some_and(|s| s != sid)
                || lengths[idx] != 0.
                || partner(t, sid, cap, at_start)? != (id.as_str(), arm.as_str(), right)
            {
                return Err(
                    "Both armholes must meet opposite edges of one dedicated sleeve".into(),
                );
            }
            let sp = panel(t, sid)?;
            let outline = polygon_of(sp)?;
            if outline.edges
                != [
                    "cap-right",
                    "underarm-right",
                    "hem",
                    "underarm-left",
                    "cap-left",
                ]
                || !outline.curves.is_empty()
            {
                return Err("Expected a straight five-edge sleeve starting at its crown".into());
            }
            let base = outline.points[if idx == 0 { 4 } else { 1 }];
            let gain = next.distance(pts[pit]) - pts[outer].distance(pts[pit]);
            let old = base.distance(outline.points[0]);
            if (old - pts[outer].distance(pts[pit])).abs() > 0.002 {
                return Err("Resolve cap ease above 2 mm before this trial".into());
            }
            lengths[idx] = old + gain;
            moves.push(json!([id, [outer], delta.to_array()]));
        }
        let sid = sleeve.ok_or("Missing sleeve")?;
        if !seen.insert(sid)
            || partner(t, sid, "underarm-right", true)? != (sid, "underarm-left", false)
            || partner(t, sid, "underarm-left", false)? != (sid, "underarm-right", true)
        {
            return Err("Expected two distinct sleeves with closed underarm joins".into());
        }
        let pts = &polygon_of(panel(t, sid)?)?.points;
        let next = crown(pts[4], pts[1], lengths[0], lengths[1])?;
        let delta = next - pts[0];
        if pts[4].y - pts[0].y < 0.025 || delta.length() > 0.04 {
            return Err("Cap travel exceeds 4 cm or original crown is too low".into());
        }
        moves.push(json!([sid, [0], delta.to_array()]));
        changes.push(json!({"side":side,"sleeve":sid,"crown_delta_cm":(delta*100.).to_array(),"tapered_wrap":t.panel_wraps.get(sid).is_some_and(|w|w.taper_per_m.is_some())}));
    }
    Ok((
        json!({"op":"StyleLine","fields":{"moves":moves,"bends":[],"scales":[]}}),
        json!(changes),
    ))
}

/// Swing one authored sleeve, independently of any transferred or saved drape.
pub(super) fn pitch(t: &GarmentTemplate, v: &Value) -> Result<(Value, Value), String> {
    use glam::{DQuat, DVec3};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Pitch {
        panel: String,
        degrees: f64,
    }
    let Pitch { panel: id, degrees } =
        serde_json::from_value(v.clone()).map_err(|e| format!("sleeve_pitch: {e}"))?;
    if !(0.1..=5.).contains(&degrees.abs()) || !can_separate_refit(t) || !t.trims.is_empty() {
        return Err(
            "Use 0.1–5 degrees in either direction on an unconstrained project without trims"
                .into(),
        );
    }
    let sleeve = panel(t, &id)?;
    let poly = polygon_of(sleeve)?;
    if poly.edges
        != [
            "cap-right",
            "underarm-right",
            "hem",
            "underarm-left",
            "cap-left",
        ]
        || !poly.curves.is_empty()
        || t.seams.iter().any(|s| {
            s.references()
                .any(|r| r.panel == id && r.edge.as_deref() == Some("hem"))
        })
        || partner(t, &id, "underarm-right", true)? != (&*id, "underarm-left", false)
        || partner(t, &id, "underarm-left", false)? != (&*id, "underarm-right", true)
    {
        return Err(
            "Pitch requires a straight five-edge sleeve, sewn underarm and unattached hem".into(),
        );
    }
    let (a, edge, start) = partner(t, &id, "cap-right", true)?;
    let (b, other, second) = partner(t, &id, "cap-left", false)?;
    if a == b
        || a == id
        || b == id
        || edge != other
        || !matches!(edge, "armhole-right" | "armhole-left")
        || start != (edge == "armhole-right")
        || second != start
    {
        return Err(
            "Expected both cap ends at matching shoulder tips on distinct bodice pieces".into(),
        );
    }
    for mate in [a, b] {
        let p = t
            .panels
            .iter()
            .find(|p| p.id == mate)
            .ok_or("Missing armhole panel")?;
        let i = segment_index(p, edge)?;
        let outline = polygon_of(p)?;
        let n = outline.edges.len();
        if outline.edges[if start { (i + n - 1) % n } else { (i + 1) % n }]
            != edge.replace("armhole-", "shoulder-")
        {
            return Err("Armhole must run directly from the shoulder".into());
        }
    }
    let wrap = t.panel_wraps.get(&id);
    // Same mapping as template compilation, including taper and off-axis crowns.
    let world = |uv: DVec2| {
        let local = DVec3::new(uv.x, -uv.y, 0.);
        sleeve
            .placement
            .transform(wrap.map_or(local, |w| w.bend(local)))
    };
    let crown = world(poly.points[0]);
    let hem = world((poly.points[2] + poly.points[3]) * 0.5);
    let down = sleeve.placement.rotation() * DVec3::NEG_Y;
    let axis = down.cross(DVec3::Z);
    if axis.length() < 0.2 || (hem - crown).dot(down) < 0.05 {
        return Err("Ambiguous pitch axis or sleeve too short".into());
    }
    let q = DQuat::from_axis_angle(axis.normalize(), degrees.to_radians());
    let to = crate::authoring::transform_placement(&sleeve.placement, crown, DVec3::ZERO, q)?;
    let (rotation, translation) = sleeve.placement.motion_to(&to);
    let delta = rotation * hem + translation - hem;
    if (rotation * crown + translation).distance(crown) > 1e-8 || delta.z * degrees <= 0. {
        return Err("Cannot swing hem in that direction about the crown".into());
    }
    Ok((
        json!({"op":"Arrange","fields":{"panel":id,"placement":to,"wrap":wrap}}),
        json!({"panel":id,"degrees":degrees,"crown_world_cm":(crown*100.).to_array(),"hem_midpoint_delta_world_cm":(delta*100.).to_array(),"rest_changed":false}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent_ops::preview_refit,
        garment::presets::{GarmentKind, basic},
    };
    fn block() -> GarmentTemplate {
        let mut t = basic(GarmentKind::Dress, 1);
        let arm = 0.195_f64.hypot(0.02);
        let cap = ((arm + 0.001).powi(2) - 0.16_f64.powi(2)).sqrt();
        for side in ["left", "right"] {
            let mut s = t.panels[0].clone();
            s.id = format!("sleeve-{side}");
            s.placement.translation.x += if side == "left" { -1. } else { 1. };
            let p = s.polygon.as_mut().unwrap();
            p.edges = [
                "cap-right",
                "underarm-right",
                "hem",
                "underarm-left",
                "cap-left",
            ]
            .map(str::to_string)
            .into();
            p.points = vec![[0.16, 0.], [0.32, cap], [0.30, 0.5], [0.02, 0.5], [0., cap]]
                .into_iter()
                .map(DVec2::from_array)
                .collect();
            for (id, edge, to, reverse) in [
                (
                    "front",
                    format!("armhole-{side}"),
                    if side == "left" {
                        "cap-right"
                    } else {
                        "cap-left"
                    },
                    true,
                ),
                (
                    "back",
                    format!("armhole-{side}"),
                    if side == "left" {
                        "cap-left"
                    } else {
                        "cap-right"
                    },
                    false,
                ),
                (&*s.id, "underarm-right".into(), "underarm-left", true),
            ] {
                let mut seam = t.seams[0].clone();
                seam.id = format!("{side}-{id}");
                seam.a.panel = id.into();
                seam.a.edge = Some(edge);
                seam.b.panel = s.id.clone();
                seam.b.edge = Some(to.into());
                seam.reverse_b = reverse;
                seam.allow_ease = true;
                t.seams.push(seam);
            }
            t.panels.push(s);
        }
        t
    }
    fn request(drop: f64) -> Value {
        json!({"shoulder_slope":{"front":"front","back":"back","drop_cm":drop}})
    }
    #[test]
    fn coordinated_drop_preserves_all_signed_differences() {
        let t = block();
        let before = serde_json::to_value(&t).unwrap();
        for drop in [-0.5, 0.5] {
            let r = preview_refit(&t, &request(drop)).unwrap();
            assert_eq!(before, serde_json::to_value(&t).unwrap());
            let e = &r["edit_if_accepted"];
            let c = crate::agent_edit::parse("StyleLine", &e["fields"]).unwrap();
            let after = crate::authoring::apply(&t, c).unwrap().template;
            let replay = preview_refit(&after, &json!({})).unwrap();
            for (s, actual) in r["seams"]
                .as_array()
                .unwrap()
                .iter()
                .zip(replay["seams"].as_array().unwrap())
            {
                assert_eq!(s["rest"], actual["rest"]);
                assert_eq!(s["before"]["a_minus_b_mm"], s["rest"]["a_minus_b_mm"]);
                if s["id"] == "left-front" {
                    assert_ne!(s["before"]["a_mm"], s["rest"]["a_mm"]);
                    assert_eq!(s["rest"]["a_minus_b_mm"], -1.0);
                }
            }
            for (old, new) in t.panels.iter().zip(&after.panels) {
                let a = polygon_of(old).unwrap();
                let b = polygon_of(new).unwrap();
                let anchor = if old.id.starts_with("sleeve") { 1 } else { 0 };
                for (i, q) in a.points.iter().enumerate() {
                    let delta = (b.points[i] - b.points[anchor]) - (*q - a.points[anchor]);
                    if old.id.starts_with("sleeve") && i == 0 {
                        assert!(delta.y * drop > 0.);
                    } else if matches!(a.edges[i].as_str(), "armhole-right" | "shoulder-left") {
                        assert!((delta.y - drop / 100.).abs() < 1e-10);
                    } else {
                        assert!(delta.length() < 1e-10);
                    }
                }
            }
        }
    }
    #[test]
    fn unequal_front_and_back_cap_ease_stays_on_the_correct_half() {
        let mut t = block();
        for p in &mut t.panels[2..] {
            p.polygon.as_mut().unwrap().points[0].x += 0.0007;
        }
        let r = preview_refit(&t, &request(0.5)).unwrap();
        let gap = |id: &str| {
            let row = r["seams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == id)
                .unwrap();
            assert_eq!(row["before"]["a_minus_b_mm"], row["rest"]["a_minus_b_mm"]);
            row["rest"]["a_minus_b_mm"].as_f64().unwrap()
        };
        assert!(gap("left-front") > gap("left-back"));
        assert!(gap("right-front") < gap("right-back"));
    }

    #[test]
    fn pitch_is_rigid_about_the_bent_crown_and_leaves_rest_untouched() {
        use crate::garment::template::PanelWrap;
        let mut t = block();
        let id = "sleeve-left";
        t.panel_wraps.insert(
            id.into(),
            PanelWrap {
                axis_x_m: 0.14,
                radius_m: 0.11,
                max_angle_degrees: 125.,
                half_width_m: Some(0.10),
                taper_per_m: Some(0.25),
            },
        );
        let original = serde_json::to_value(&t).unwrap();
        let before = t.compile().unwrap();
        for angle in [-2., 2.] {
            let answer =
                preview_refit(&t, &json!({"sleeve_pitch":{"panel":id,"degrees":angle}})).unwrap();
            assert_eq!(original, serde_json::to_value(&t).unwrap());
            let edit = &answer["edit_if_accepted"];
            let cmd = crate::agent_edit::parse("Arrange", &edit["fields"]).unwrap();
            let mut candidate = crate::authoring::apply(&t, cmd).unwrap().template;
            let after = candidate.compile().unwrap();
            assert_eq!(before.mesh.uv, after.mesh.uv);
            let verts = before
                .panels
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .vertices
                .clone();
            let x = &before.arrangement_positions;
            let y = &after.arrangement_positions;
            let apex = verts
                .clone()
                .find(|&i| before.mesh.uv[i].distance(DVec2::new(0.16, 0.)) < 1e-8)
                .unwrap();
            assert!(x[apex].distance(y[apex]) < 1e-10);
            for i in 0..x.len() {
                if !verts.contains(&i) {
                    assert_eq!(x[i], y[i]);
                    continue;
                }
                if before.mesh.uv[i].y > 0.45 {
                    assert!((y[i].z - x[i].z) * angle > 0.);
                }
                for j in verts.clone() {
                    assert!((x[i].distance(x[j]) - y[i].distance(y[j])).abs() < 1e-10);
                }
            }
            candidate.panels[2].placement = t.panels[2].placement.clone();
            assert_eq!(original, serde_json::to_value(&candidate).unwrap());
        }
    }

    #[test]
    fn pitch_refuses_ambiguous_axes_holds_and_attached_hems() {
        let mut t = block();
        let input = |d: f64| json!({"sleeve_pitch":{"panel":"sleeve-right","degrees":d}});
        for d in [0., 0.05, 5.1, -6.] {
            assert!(preview_refit(&t, &input(d)).is_err());
        }
        t.panels[3].placement.rotation_degrees.x = 90.;
        assert!(preview_refit(&t, &input(1.)).is_err());
        t.panels[3].placement.rotation_degrees.x = 0.;
        t.locked_panels.insert("sleeve-right".into());
        assert!(preview_refit(&t, &input(1.)).is_err());
        t.locked_panels.clear();
        t.grading = Some(crate::garment::grading::Grading::new("Sizes", &["S", "M"], 0).unwrap());
        assert!(pitch(&t, &input(1.)["sleeve_pitch"]).is_err());
        assert!(edit(&t, &request(0.5)["shoulder_slope"]).is_err());
        t.grading = None;
        let mut hem = t.seams[0].clone();
        hem.a.panel = "sleeve-right".into();
        hem.a.edge = Some("hem".into());
        t.seams.push(hem);
        assert!(pitch(&t, &input(1.)["sleeve_pitch"]).is_err());
    }

    #[test]
    fn rejects_wrong_endpoint_partial_or_unreachable_cap() {
        let mut t = block();
        let input = request(0.5);
        for d in [0., 1.6, -2.] {
            assert!(preview_refit(&t, &request(d)).is_err());
        }
        let i = t.seams.iter().position(|s| s.id == "left-front").unwrap();
        t.seams[i].reverse_b = false;
        assert!(preview_refit(&t, &input).is_err());
        t.seams[i].b.reversed = true;
        preview_refit(&t, &input).unwrap();
        t.seams[i].a.range = [0.1, 1.];
        assert!(preview_refit(&t, &input).is_err());
        assert!(crown(DVec2::ZERO, DVec2::X, 0.2, 0.2).is_err());
    }
}
