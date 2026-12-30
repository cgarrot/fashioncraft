//! A zipped slit in the viewer-right raglan front, not a zip laid on uncut cloth.
//! Apply to the newly drafted template after the main zipper(s), before final compilation.
//! The two new pieces share the old material frame. Only the middle of the cut opens;
//! its extensions to the raglan and hem are ordinary permanent construction seams.

use crate::garment::{
    GarmentTemplate,
    markings::polyline_length,
    polygon::PolygonPattern,
    seam::{BoundaryRef, DEFAULT_SEAM_STIFFNESS, SeamSpec, Side, rewrite},
    template::SeamZipper,
};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};

const FRONT: &str = "bodice-front-right";
const OUTER: &str = "bodice-front-right-outer";
const RAGLAN: &str = "raglan-right";
const HEM: &str = "hem-right";
const OUTER_RAGLAN: &str = "raglan-right-outer";
const OUTER_HEM: &str = "hem-right-outer";
const ABOVE: &str = "chest-zip-above";
const ZIP: &str = "chest-zip";
const BELOW: &str = "chest-zip-below";

/// Stops in cm [right, up] from the shell hem at the foot of the main zip, excluding
/// any rib band. These are flat material distances, not projected avatar coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChestOpening {
    pub bottom_cm: [f64; 2],
    pub top_cm: [f64; 2],
    /// Fraction fastened from the lower stop towards the upper one.
    pub closed: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_mm: Option<f64>,
}

impl ChestOpening {
    pub(super) fn validate(self) -> Result<(), String> {
        let bottom = DVec2::from_array(self.bottom_cm);
        let top = DVec2::from_array(self.top_cm);
        if !(0.0..=1.0).contains(&self.closed)
            || !(4.0..=16.0).contains(&self.width_mm.unwrap_or(8.))
        {
            return Err("chest_opening requires closed in 0..1 and width_mm in 4..16".into());
        }
        if !bottom.is_finite()
            || !top.is_finite()
            || bottom.x < 3.
            || bottom.y < 4.
            || top.x - bottom.x < 1.
            || top.y - bottom.y < 5.
            || !(6.0..=35.0).contains(&bottom.distance(top))
        {
            return Err("chest_opening needs a 6–35 cm diagonal: bottom at least 3 cm right and 4 cm up from centre hem, top at least 1 cm further right and 5 cm higher".into());
        }
        Ok(())
    }
}

/// Split on the flattening tree's first subdivision. The sewing station is the share
/// of *sampled length*, not necessarily the Bézier parameter 1/2.
fn split_raglan(
    inner: &mut PolygonPattern,
    outer: &mut PolygonPattern,
    a: DVec2,
    b: DVec2,
) -> DVec2 {
    let Some([p, q]) = inner.curves.remove(RAGLAN) else {
        return (a + b) * 0.5;
    };
    let left = (a + p) * 0.5;
    let mid = (p + q) * 0.5;
    let right = (q + b) * 0.5;
    let l = (left + mid) * 0.5;
    let r = (mid + right) * 0.5;
    inner.curves.insert(RAGLAN.into(), [left, l]);
    outer.curves.insert(OUTER_RAGLAN.into(), [r, right]);
    (l + r) * 0.5
}

/// Nothing is removed: extend A/B chains in sewing order, including reversed partial
/// references. No seam ID, notch, global direction or zipper setting needs to change.
fn split_refs(
    seams: &mut Vec<SeamSpec>,
    old: &str,
    first: &str,
    second: &str,
    at: f64,
) -> Result<(), String> {
    rewrite::remap_boundary(
        seams,
        FRONT,
        old,
        &[
            rewrite::Piece::to([0., at], first, [0., 1.]),
            rewrite::Piece::to([at, 1.], second, [0., 1.]),
        ],
        &|_| Err("chest_opening cannot remove sewn material".into()),
        &|s, _| format!("{}-split", s.id),
    )?;
    Ok(())
}

fn join(edge: &str) -> SeamSpec {
    let lip = |panel: &str| BoundaryRef {
        panel: panel.into(),
        edge: Some(edge.into()),
        side: Side::Top,
        range: [0., 1.],
        reversed: false,
    };
    SeamSpec {
        id: edge.into(),
        // The outboard contour goes up, which also sets the slider's direction.
        a: lip(OUTER),
        b: lip(FRONT),
        reverse_b: true,
        a_tail: vec![],
        b_tail: vec![],
        notches: vec![],
        allow_ease: false,
        stiffness: DEFAULT_SEAM_STIFFNESS,
    }
}

/// Build both contours in their original UV frame and migrate their outer sewing.
fn cut_front(
    source: &PolygonPattern,
    seams: &mut Vec<SeamSpec>,
    opening: ChestOpening,
) -> Result<(PolygonPattern, PolygonPattern), String> {
    let outline = source.validate_geometry()?;
    if !source.holes.is_empty()
        || !source.lines.is_empty()
        || !source.target_lengths.is_empty()
        || !source.seam_allowances.is_empty()
        || !source.notches.is_empty()
        || !source.corner_treatments.is_empty()
    {
        return Err("chest_opening needs a front without pockets, holes or markings".into());
    }
    let start = source
        .edges
        .iter()
        .position(|s| s == "neck-right")
        .ok_or("chest_opening needs a raglan neckline")?;
    let names = ["neck-right", RAGLAN, "side-right", HEM, "front-center"];
    if source.edges.len() != names.len()
        || names
            .iter()
            .enumerate()
            .any(|(i, name)| source.edges[(start + i) % names.len()] != *name)
        || source.curves.contains_key(HEM)
        || source.curves.contains_key("front-center")
    {
        return Err(
            "chest_opening requires the five-edge raglan front with straight hem and main zip"
                .into(),
        );
    }
    let [neck, shoulder, underarm, side_hem, centre] =
        std::array::from_fn(|i| source.points[(start + i) % names.len()]);
    let stop = |[x, y]: [f64; 2]| centre + DVec2::new(x, -y) / 100.;
    let bottom = stop(opening.bottom_cm);
    let top = stop(opening.top_cm);
    let foot = DVec2::new(bottom.x, centre.y);
    let mut inner = source.clone();
    let mut outer = source.clone();
    inner.curves.remove("side-right");
    outer.curves.retain(|name, _| name == "side-right");
    let fork = split_raglan(&mut inner, &mut outer, shoulder, underarm);
    if (side_hem.y - centre.y).abs() > 1e-9 || side_hem.x - foot.x < 0.03 || top.y - fork.y < 0.03 {
        return Err(
            "chest_opening needs a horizontal hem and 3 cm clear of the side hem and raglan split"
                .into(),
        );
    }
    // Reject a slit crowding another boundary, including the offset main track.
    for p in [bottom, top] {
        // Distance alone also admits a stop far outside the original panel.
        if !crate::garment::arrangement::point_in_outline(&outline, p) {
            return Err("chest_opening stops must lie inside the original front".into());
        }
        for (&a, &b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
            let d = b - a;
            if p.distance(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)) < 0.025 {
                return Err("chest_opening stops must clear the outline by 2.5 cm".into());
            }
        }
    }
    inner.points = vec![neck, shoulder, fork, top, bottom, foot, centre];
    inner.edges = ["neck-right", RAGLAN, ABOVE, ZIP, BELOW, HEM, "front-center"]
        .map(String::from)
        .into();
    outer.points = vec![fork, underarm, side_hem, foot, bottom, top];
    outer.edges = [OUTER_RAGLAN, "side-right", OUTER_HEM, BELOW, ZIP, ABOVE]
        .map(String::from)
        .into();
    inner.validate_geometry()?;
    outer.validate_geometry()?;
    let raglan = |p: &PolygonPattern, name: &str| {
        p.named_boundary(name)
            .ok_or_else(|| format!("chest_opening: missing {name}"))
    };
    let first = raglan(&inner, RAGLAN)?;
    let second = raglan(&outer, OUTER_RAGLAN)?;
    let total = polyline_length(&raglan(source, RAGLAN)?);
    let head = polyline_length(&first);
    if (head + polyline_length(&second) - total).abs() > 1e-10 {
        return Err("chest_opening would change sampled raglan length".into());
    }
    // Both sides of the fork must meet the sleeve without a needle-like corner.
    for tangent in [first[first.len() - 2] - fork, second[1] - fork] {
        if tangent.normalize().dot((top - fork).normalize()) > 30_f64.to_radians().cos() {
            return Err("chest_opening meets the raglan at less than 30 degrees".into());
        }
    }
    split_refs(seams, RAGLAN, RAGLAN, OUTER_RAGLAN, head / total)?;
    split_refs(
        seams,
        HEM,
        OUTER_HEM,
        HEM,
        side_hem.distance(foot) / side_hem.distance(centre),
    )?;
    for r in seams.iter_mut().flat_map(SeamSpec::references_mut) {
        if r.panel == FRONT
            && matches!(
                r.edge.as_deref(),
                Some(OUTER_RAGLAN | "side-right" | OUTER_HEM)
            )
        {
            r.panel = OUTER.into();
        }
    }
    Ok((inner, outer))
}

/// Draft-only transaction, not a migration of arbitrary edited or graded garments.
pub(super) fn apply(template: &mut GarmentTemplate, opening: ChestOpening) -> Result<(), String> {
    opening.validate()?;
    let mut t = template.clone();
    let index = t
        .panels
        .iter()
        .position(|p| p.id == FRONT)
        .ok_or("chest_opening needs a right jacket front")?;
    let mut outer_panel = t.panels[index].clone();
    if !t.seam_zippers.contains_key("front-center")
        || t.panel_id_in_use(OUTER)
        || !outer_panel.pin_points.is_empty()
        || !outer_panel.pins.is_empty()
        || outer_panel.cutting.fold_edge.is_some()
        || !t.mirror_links.is_empty()
        || !t.archive.is_empty()
        || t.grading.is_some()
        || !t.pin_targets.is_empty()
        || !t.frozen_panels.is_empty()
        || !t.deactivated_panels.is_empty()
        || !t.solidified_panels.is_empty()
        || !t.steam.is_empty()
        || !t.tacks.is_empty()
        || !t.graphics.is_empty()
        || t.trims.iter().any(|trim| trim.panel_id == FRONT)
        || t.line_springs.iter().any(|s| s.panel == FRONT)
        || t.panel_shrink.contains_key(FRONT)
        || t.panel_pressure.contains_key(FRONT)
    {
        return Err(
            "chest_opening requires a freshly drafted zipped jacket without front attachments"
                .into(),
        );
    }
    let source = outer_panel
        .polygon
        .as_ref()
        .ok_or("chest_opening needs a polygon front")?;
    let (inner, outer) = cut_front(source, &mut t.seams, opening)?;
    t.panels[index].polygon = Some(inner);
    outer_panel.id = OUTER.into();
    outer_panel.name = "Right front outer".into();
    outer_panel.polygon = Some(outer);
    outer_panel.layout_2d = None;
    // Keep distinct lips initially separated even when the zipper is fully open.
    // Only the starting placement moves; the shared UV frame and grain stay intact.
    let outward = outer_panel.placement.rotation() * DVec3::Z;
    outer_panel.placement.translation += outward * 0.005;
    t.panels.push(outer_panel);
    if t.flipped_panels.contains(FRONT) {
        t.flipped_panels.insert(OUTER.into());
    }
    if t.strengthened_panels.contains(FRONT) {
        t.strengthened_panels.insert(OUTER.into());
    }
    if let Some(&wrap) = t.panel_wraps.get(FRONT) {
        t.panel_wraps.insert(OUTER.into(), wrap);
    }
    if let Some(&layer) = t.panel_layers.get(FRONT) {
        t.panel_layers.insert(OUTER.into(), layer);
    }
    t.seams.extend([ABOVE, ZIP, BELOW].map(join));
    t.seam_zippers.insert(
        ZIP.into(),
        SeamZipper {
            closed: opening.closed,
            width_m: opening.width_mm.unwrap_or(8.) / 1000.,
        },
    );
    t.compile().map_err(|e| format!("chest_opening: {e}"))?;
    *template = t;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        avatar::{SurfaceMesh, diagnostics::check_vbd_initialization},
        garment::{
            seam::audit,
            trims::{TrimKind, zipper_trims},
        },
        garment_spec::{self, Body, GarmentSpec},
    };
    use std::{path::Path, sync::Arc};

    const OPENING: ChestOpening = ChestOpening {
        bottom_cm: [8., 13.],
        top_cm: [15., 32.],
        closed: 0.4,
        width_mm: None,
    };

    fn jacket() -> (GarmentTemplate, SurfaceMesh) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/makehuman/mannequin.obj");
        let avatar = SurfaceMesh::load_obj(&path).unwrap();
        let body = Body::of_avatar(&path).unwrap();
        let spec: GarmentSpec =
            serde_json::from_str(include_str!("../../evals/jacket-fit/high-hood.json")).unwrap();
        let built = garment_spec::compile(&spec, &body, Some(&avatar.vertices)).unwrap();
        (built.template, avatar)
    }

    #[test]
    fn slit_sews_only_the_selected_fraction_and_the_two_extensions() {
        let (mut t, avatar) = jacket();
        apply(&mut t, OPENING).unwrap();
        let mut t: GarmentTemplate =
            serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        assert!(t.trims.is_empty());
        assert_eq!(t.seam_zippers[ZIP].width_m, 0.008);
        assert_eq!(t.panel_wraps[OUTER], t.panel_wraps[FRONT]);
        let lip = |id: &str| {
            t.panels
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .polygon
                .as_ref()
                .unwrap()
                .named_boundary(ZIP)
                .unwrap()
        };
        let path = lip(OUTER);
        assert_eq!(lip(FRONT), [path[1], path[0]]);
        assert!((path[1] - path[0]).distance(DVec2::new(0.07, -0.19)) < 1e-12);
        for closed in [0., 0.4, 1.] {
            t.seam_zippers.get_mut(ZIP).unwrap().closed = closed;
            let g = Arc::new(t.compile().unwrap());
            check_vbd_initialization(g.clone(), &avatar, &g.initial_state).unwrap();
            for seam in g
                .seams
                .iter()
                .filter(|s| matches!(s.id.as_str(), ABOVE | ZIP | BELOW))
            {
                // A reversed lip would have the right length but sew opposite stops together.
                for stitch in &seam.samples {
                    let gap: DVec2 = stitch
                        .point
                        .terms
                        .iter()
                        .map(|&(i, w)| g.mesh.uv[i] * w)
                        .sum();
                    assert!(gap.length() < 1e-10);
                }
            }
            let zip = g.seams.iter().find(|s| s.id == ZIP);
            assert_eq!(zip.is_some(), closed > 0.);
            let sewn: f64 = zip
                .into_iter()
                .flat_map(|s| &s.samples)
                .map(|p| p.weight_m)
                .sum();
            assert!((sewn - closed * polyline_length(&path)).abs() < 1e-10);
            for id in [ABOVE, BELOW] {
                let join = g.seams.iter().find(|s| s.id == id).unwrap();
                assert!(
                    (join.measure() - join.samples.iter().map(|p| p.weight_m).sum::<f64>()).abs()
                        < 1e-10
                );
            }
            let slider = zipper_trims(&t)
                .into_iter()
                .find(|r| r.id == "zipper-chest-zip-slider")
                .unwrap();
            assert_eq!(slider.panel_id, OUTER);
            let TrimKind::Button { center_m, .. } = slider.kind else {
                panic!("missing slider")
            };
            assert!(center_m.distance(path[0].lerp(path[1], closed)) < 1e-10);
        }
    }

    #[test]
    fn cut_preserves_mass_outer_correspondences_and_both_main_tracks() {
        let (mut before, _) = jacket();
        before.seam_zippers.get_mut("front-center").unwrap().closed = 0.8;
        before
            .seam_zippers
            .get_mut("front-center-lower")
            .unwrap()
            .closed = 0.7;
        let mut after = before.clone();
        apply(&mut after, OPENING).unwrap();
        assert_eq!(after.panels.len(), before.panels.len() + 1);
        let mass = |t: &GarmentTemplate| t.compile().unwrap().mesh.masses.iter().sum::<f64>();
        assert!((mass(&before) - mass(&after)).abs() < 1e-10);
        let old = audit::report(&before).unwrap();
        let new = audit::report(&after).unwrap();
        assert!(new.valid);
        for a in old.seams {
            let b = new.seams.iter().find(|s| s.seam_id == a.seam_id).unwrap();
            assert_eq!((a.reverse_b, a.allow_ease), (b.reverse_b, b.allow_ease));
            for (x, y) in a.lengths_m.unwrap().into_iter().zip(b.lengths_m.unwrap()) {
                assert!((x - y).abs() < 1e-10, "{}", a.seam_id);
            }
        }
        for id in ["front-center", "front-center-lower"] {
            let track = |t: &GarmentTemplate| {
                serde_json::to_value(t.seams.iter().find(|s| s.id == id).unwrap()).unwrap()
            };
            assert_eq!(track(&before), track(&after));
            assert_eq!(before.seam_zippers[id], after.seam_zippers[id]);
        }
        for edge in [OUTER_HEM, OUTER_RAGLAN, "side-right"] {
            assert!(
                after
                    .seams
                    .iter()
                    .flat_map(SeamSpec::references)
                    .any(|r| r.panel == OUTER && r.edge.as_deref() == Some(edge))
            );
        }
    }

    #[test]
    fn reversed_partial_chain_keeps_order_and_normalized_ranges() {
        let mut seam = join("other");
        let mut r = seam.b.clone();
        r.edge = Some(HEM.into());
        r.range = [0.125, 0.625];
        r.reversed = true;
        seam.b_tail.push(r);
        let mut seams = vec![seam];
        split_refs(&mut seams, HEM, OUTER_HEM, HEM, 0.25).unwrap();
        let tail = &seams[0].b_tail;
        assert_eq!(tail.len(), 2);
        assert!(tail.iter().all(|r| r.reversed));
        assert_eq!(tail[0].edge.as_deref(), Some(HEM));
        assert_eq!(tail[0].range, [0., 0.5]);
        assert_eq!(tail[1].edge.as_deref(), Some(OUTER_HEM));
        assert_eq!(tail[1].range, [0.5, 1.]);
    }

    #[test]
    fn exterior_top_stop_is_rejected_before_splitting_the_front() {
        let (mut t, _) = jacket();
        let before = serde_json::to_value(&t).unwrap();
        let outside = ChestOpening {
            bottom_cm: [10., 13.],
            top_cm: [39., 31.],
            ..OPENING
        };
        outside.validate().unwrap();
        let error = apply(&mut t, outside).unwrap_err();
        assert!(error.contains("inside the original front"), "{error}");
        assert_eq!(before, serde_json::to_value(&t).unwrap());
    }

    #[test]
    fn invalid_or_repeated_cut_is_atomic() {
        let (mut t, _) = jacket();
        let before = serde_json::to_value(&t).unwrap();
        for bad in [
            ChestOpening {
                closed: f64::NAN,
                ..OPENING
            },
            ChestOpening {
                width_mm: Some(0.),
                ..OPENING
            },
            ChestOpening {
                top_cm: [7., 30.],
                ..OPENING
            },
            ChestOpening {
                top_cm: [15., 45.],
                ..OPENING
            },
            ChestOpening {
                bottom_cm: [32., 13.],
                top_cm: [38., 29.],
                ..OPENING
            },
        ] {
            assert!(apply(&mut t, bad).is_err());
            assert_eq!(before, serde_json::to_value(&t).unwrap());
        }
        apply(&mut t, OPENING).unwrap();
        let once = serde_json::to_value(&t).unwrap();
        assert!(apply(&mut t, OPENING).is_err());
        assert_eq!(once, serde_json::to_value(&t).unwrap());
    }
}
