//! CPU regression cases for the photo jacket. No images, Pi process or credentials required.
use fashioncraft::{
    agent_headless::{HeadlessOptions, HeadlessSession},
    garment_spec::{self, Body, GarmentSpec},
};
use serde_json::{Value, json};
use std::path::PathBuf;

fn avatar() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/makehuman/mannequin.obj")
}
fn jacket() -> Value {
    json!({"kind":"jacket","length_cm":54.,"fabric":"jersey","collar":"hood","cuffs":"rib","hem_band":"rib","front_opening":"zip","sleeve_style":"raglan","straps":"long_sleeves"})
}
fn controls() -> Value {
    json!({"chest_ease_cm":24.,"sleeve_extra_cm":6.,"upper_arm_cm":41.,"raglan_bow_cm":0.8,"forearm_bow_cm":1.,"hood_height_cm":36.,"hood_back_extra_cm":3.,"cuff_ratio":0.95,"hem_ratio":0.92})
}
fn preview(session: &mut HeadlessSession, spec: Value) -> Value {
    let r = session.call_tool("preview_pattern", &spec);
    serde_json::from_str(&r.joined_text()).unwrap_or_else(|_| panic!("{}", r.joined_text()))
}
#[test]
fn the_zip_follows_the_seam_without_locking_the_front_panels() {
    use fashioncraft::garment::trims::{TrimKind, zipper_trims};
    let body = Body::of_avatar(&avatar()).unwrap();
    let mut slider_y = Vec::new();
    for closed in [0., 0.5, 1.] {
        let mut v = jacket();
        v["jacket_fit"] = json!({"zip_closed":closed});
        let t = garment_spec::compile(&serde_json::from_value(v).unwrap(), &body, None)
            .unwrap()
            .template;
        assert_eq!(t.seam_zippers["front-center"].closed, closed);
        assert!(t.trims.is_empty());
        let visible = zipper_trims(&t);
        assert_eq!(visible.len(), 3);
        if let TrimKind::Button { center_m, .. } = visible[2].kind {
            slider_y.push(center_m.y);
        }
        let loaded: fashioncraft::garment::GarmentTemplate =
            serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        loaded.compile().unwrap();
        assert_eq!(
            serde_json::to_value(loaded).unwrap(),
            serde_json::to_value(t).unwrap()
        );
    }
    assert_eq!(slider_y.len(), 3);
    assert!(slider_y.windows(2).all(|y| y[0] > y[1]), "{slider_y:?}");
}

#[test]
fn a_preview_never_installs_a_candidate_and_the_mates_stay_paired() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = HeadlessSession::empty(
        avatar(),
        HeadlessOptions {
            work_dir: dir.path().join("work"),
            documents_dir: dir.path().join("docs"),
            ..Default::default()
        },
    )
    .unwrap();
    let before = session.scene_summary();
    let mut spec = jacket();
    let old = preview(&mut session, spec.clone());
    spec["jacket_fit"] = controls();
    let now = preview(&mut session, spec);
    assert_eq!(before, session.scene_summary());
    assert_eq!(now["simulated"], false);
    assert_eq!(now["fit_verified"], false);
    let p = &now["panels"];
    assert_eq!(p["hood-right"]["anchor_span_cm"][1], 36.0);
    assert_eq!(p["sleeve-left"]["anchor_span_cm"][0], 41.0);
    assert!(
        p["bodice-front-right"]["anchor_span_cm"][0]
            .as_f64()
            .unwrap()
            > old["panels"]["bodice-front-right"]["anchor_span_cm"][0]
                .as_f64()
                .unwrap()
    );
    for side in ["left", "right"] {
        let sleeve = &p[format!("sleeve-{side}")];
        assert_eq!(sleeve["curved"].as_array().unwrap().len(), 4);
        assert_eq!(
            sleeve["edge_cm"]["underarm-front"],
            sleeve["edge_cm"]["underarm-back"]
        );
        let ratio = p[format!("cuff-{side}")]["edge_cm"]["attach"]
            .as_f64()
            .unwrap()
            / sleeve["edge_cm"]["hem"].as_f64().unwrap();
        assert!((ratio - 0.95).abs() < 0.01);
    }
    for s in now["seams"].as_array().unwrap() {
        if s["id"].as_str().unwrap().starts_with("raglan-") {
            assert!(s["difference_cm"].as_f64().unwrap().abs() < 0.2, "{s}");
        }
    }
    let mut bad = jacket();
    bad["mode"] = json!("preveiw");
    assert!(
        session
            .call_tool("garment_spec", &bad)
            .joined_text()
            .contains("mode must")
    );
    assert_eq!(before, session.scene_summary());
}
#[test]
fn reject_unsupported_or_unsafe_controls_instead_of_ignoring_them() {
    let body = Body::of_avatar(&avatar()).unwrap();
    for (field, val, problem) in [
        ("kind", "dress", "jacket_fit"),
        ("collar", "stand", "hood"),
        ("fabric", "nylon", "woven"),
        ("silhouette", "shift", "silhouette"),
        ("sleeve_style", "set_in", "raglan"),
    ] {
        let mut v = jacket();
        v[field] = json!(val);
        v["jacket_fit"] = controls();
        let spec: GarmentSpec = serde_json::from_value(v).unwrap();
        let e = garment_spec::compile(&spec, &body, None).err().unwrap();
        assert!(e.contains(problem), "{e}");
    }
    let mut v = jacket();
    v["jacket_fit"] = json!({"hood_height_cm":400});
    let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
    assert!(garment_spec::compile(&spec, &body, None).is_err());
    v["jacket_fit"] = json!({"hood_heigth_cm":36});
    assert!(serde_json::from_value::<GarmentSpec>(v).is_err());
}
#[test]
fn raised_hood_zips_to_the_chin_without_stitching_the_face() {
    use fashioncraft::garment::trims::{TrimKind, zipper_trims};
    let body = Body::of_avatar(&avatar()).unwrap();
    let mut v: Value =
        serde_json::from_str(include_str!("../evals/jacket-fit/high-hood.json")).unwrap();
    for dx in [-3., 3.] {
        v["jacket_fit"]["zip_neck_offset_cm"] = json!(dx);
        let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
        let built = garment_spec::compile(&spec, &body, None).unwrap();
        let t = &built.template;
        let report = built.pattern_preview(&spec).unwrap();
        let seam = t.seams.iter().find(|s| s.id == "front-center").unwrap();
        assert_eq!(seam.a_tail[0].panel, "hood-right");
        assert_eq!(seam.b.panel, "hood-left");
        assert!(seam.reverse_b && seam.a_tail[0].reversed && seam.b.reversed);
        assert!(!t.seams.iter().any(|s| {
            s.id == "hood-throat"
                || s.references()
                    .any(|r| r.panel.starts_with("hood-") && r.edge.as_deref() == Some("face"))
        }));
        for id in [
            "front-center",
            "front-center-lower",
            "hood-crown",
            "hood-nape",
            "hood-left-base",
            "hood-right-base",
        ] {
            let row = report["seams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == id)
                .unwrap();
            assert!(row["difference_cm"].as_f64().unwrap().abs() < 0.2, "{row}");
        }
        let trims = zipper_trims(t);
        let slider = trims
            .iter()
            .find(|x| x.id == "zipper-front-center-slider")
            .unwrap();
        assert_eq!(slider.panel_id, "hood-right");
        let TrimKind::Button { center_m, .. } = slider.kind else {
            panic!("expected a slider")
        };
        let hood = t
            .panels
            .iter()
            .find(|p| p.id == slider.panel_id)
            .unwrap()
            .polygon
            .as_ref()
            .unwrap();
        let base = hood.named_boundary("base").unwrap();
        assert!((base[0].y - center_m.y - 0.1).abs() < 1e-8);
        let face = hood.named_boundary("face").unwrap();
        assert!(face.iter().any(|p| p.distance(center_m) < 1e-8));
        let compiled = t.compile().unwrap();
        let length = |id: &str| {
            compiled
                .seams
                .iter()
                .find(|s| s.id == id)
                .unwrap()
                .samples
                .iter()
                .map(|p| p.weight_m)
                .sum::<f64>()
        };
        assert!((length("front-center") - length("front-center-lower")).abs() < 1e-8);
    }
    for (field, val) in [
        ("hood_height_cm", json!(30)),
        ("hood_throat_cm", json!(16)),
        ("zip_bottom_open", Value::Null),
    ] {
        let mut bad = v.clone();
        bad["jacket_fit"][field] = val;
        let spec: GarmentSpec = serde_json::from_value(bad).unwrap();
        assert!(garment_spec::compile(&spec, &body, None).is_err());
    }
}

#[test]
fn two_sliders_sew_only_the_middle_including_the_band() {
    use fashioncraft::garment::{
        GarmentTemplate,
        trims::{TrimKind, zipper_trims},
    };
    let body = Body::of_avatar(&avatar()).unwrap();
    let mut v: Value =
        serde_json::from_str(include_str!("../evals/jacket-fit/offset.json")).unwrap();
    for rib in [true, false] {
        if !rib {
            v["hem_band"] = json!("none");
            for k in ["hem_depth_cm", "hem_ratio", "back_hem_ratio"] {
                v["jacket_fit"].as_object_mut().unwrap().remove(k);
            }
        }
        let mut whole = 0.;
        for (lower, upper) in [(0., 1.), (0.25, 0.875), (0.5, 0.5)] {
            v["jacket_fit"]["zip_bottom_open"] = json!(lower);
            v["jacket_fit"]["zip_closed"] = json!(upper);
            let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
            let built = garment_spec::compile(&spec, &body, None).unwrap();
            let report = built.pattern_preview(&spec).unwrap();
            assert_eq!(report["two_way_stops"]["lower_from_hem"], lower);
            assert_eq!(report["two_way_stops"]["upper_from_hem"], upper);
            let t: GarmentTemplate =
                serde_json::from_slice(&serde_json::to_vec(&built.template).unwrap()).unwrap();
            assert_eq!(t.seam_zippers.len(), 2);
            assert!(
                !t.seams
                    .iter()
                    .any(|s| s.id == "hem-band-front-right-centre")
            );
            let garment = t.compile().unwrap();
            let sewn: f64 = garment
                .seams
                .iter()
                .filter(|s| s.id.starts_with("front-center"))
                .flat_map(|s| &s.samples)
                .map(|p| p.weight_m)
                .sum();
            if lower == 0. {
                whole = sewn;
                assert!(whole > 0.3);
            }
            assert!(
                (sewn - whole * (upper - lower)).abs() < 1e-8,
                "{sewn} vs {whole}"
            );
            let trims = zipper_trims(&t);
            let sliders: Vec<_> = trims
                .iter()
                .filter(|x| matches!(x.kind, TrimKind::Button { .. }))
                .collect();
            assert_eq!(sliders.len(), 2);
            let bottom = sliders.iter().find(|x| x.id.contains("lower")).unwrap();
            assert_eq!(
                bottom.panel_id,
                if rib && lower == 0. {
                    "hem-band-front-right"
                } else {
                    "bodice-front-right"
                }
            );
        }
    }
    for (lo, hi) in [(0.51, 1.), (0., 0.4), (-0.1, 1.)] {
        v["jacket_fit"]["zip_bottom_open"] = json!(lo);
        v["jacket_fit"]["zip_closed"] = json!(hi);
        let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
        assert!(garment_spec::compile(&spec, &body, None).is_err());
    }
}

#[test]
fn offset_zip_changes_both_panels_and_hood_not_just_the_tape() {
    let body = Body::of_avatar(&avatar()).unwrap();
    let mut v: Value =
        serde_json::from_str(include_str!("../evals/jacket-fit/offset.json")).unwrap();
    for dx in [-3., 3.] {
        v["jacket_fit"]["zip_neck_offset_cm"] = json!(dx);
        let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
        let built = garment_spec::compile(&spec, &body, None).unwrap();
        let report = built.pattern_preview(&spec).unwrap();
        assert_eq!(report["zip_neck_offset_cm"], dx);
        let panels = &report["panels"];
        let edge = |piece: &str, name: &str| panels[piece]["edge_cm"][name].as_f64().unwrap();
        for side in ["right", "left"] {
            let front = format!("bodice-front-{side}");
            let panel = built
                .template
                .panels
                .iter()
                .find(|p| p.id == front)
                .unwrap()
                .polygon
                .as_ref()
                .unwrap();
            let path = panel.named_boundary("front-center").unwrap();
            let a = path.first().unwrap();
            let b = path.last().unwrap();
            let actual = if a.y > b.y { b.x - a.x } else { a.x - b.x };
            assert!((actual * 100. - dx).abs() < 1e-8);
            let band = format!("hem-band-front-{side}");
            assert!((edge(&band, "attach") - edge(&front, &format!("hem-{side}"))).abs() < 0.11);
            assert_eq!(panels[&band]["anchor_span_cm"][1], 2.);
            assert_eq!(panels[format!("cuff-{side}")]["anchor_span_cm"][1], 2.5);
        }
        assert!((edge("hood-left", "base") - edge("hood-right", "base")) * dx > 0.);
        assert_eq!(edge("hood-left", "crown"), edge("hood-right", "crown"));
        let back = edge("bodice-back", "hem-left") + edge("bodice-back", "hem-right");
        assert!((edge("hem-band-back", "attach") / back - 0.86).abs() < 0.005);
        for id in ["hood-left-base", "hood-right-base", "front-center"] {
            let seam = report["seams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == id)
                .unwrap();
            assert!(
                seam["difference_cm"].as_f64().unwrap().abs() < 0.2,
                "{seam}"
            );
        }
    }
    for fields in [
        json!({"zip_neck_offset_cm":3}),
        json!({"zip_closed":1,"zip_neck_offset_cm":7}),
        json!({"hem_depth_cm":0}),
        json!({"back_hem_ratio":0.4}),
    ] {
        v["jacket_fit"] = fields;
        let spec: GarmentSpec = serde_json::from_value(v.clone()).unwrap();
        assert!(garment_spec::compile(&spec, &body, None).is_err());
    }
}

#[test]
fn empty_controls_preserve_geometry_and_extra_drop_moves_both_cuffs() {
    let body = Body::of_avatar(&avatar()).unwrap();
    let draft = |v: Value| {
        garment_spec::compile(&serde_json::from_value(v).unwrap(), &body, None)
            .unwrap()
            .template
    };
    let mut v = jacket();
    let base = draft(v.clone());
    v["jacket_fit"] = json!({});
    assert_eq!(
        serde_json::to_value(&base).unwrap(),
        serde_json::to_value(draft(v.clone())).unwrap()
    );
    v["jacket_fit"] = json!({"sleeve_extra_cm":5.});
    let longer = draft(v);
    for side in ["right", "left"] {
        let cuff_y = |t: &fashioncraft::garment::GarmentTemplate| {
            t.panels
                .iter()
                .find(|p| p.id == format!("cuff-{side}"))
                .unwrap()
                .polygon
                .as_ref()
                .unwrap()
                .points[0]
                .y
        };
        assert!((cuff_y(&longer) - cuff_y(&base) - 0.05).abs() < 1e-8);
    }
}
