use fashioncraft::{
    agent_edit, agent_ops, authoring,
    garment::{
        GarmentTemplate,
        presets::{GarmentKind, basic},
    },
};
use serde_json::{Value, json};

fn request() -> Value {
    json!({"bust_darts":{"front":"front","back":"back","extra_cm":2.,"tip_spacing_cm":22.,"tip_y_cm":21.,"mouth_drop_cm":6.}})
}

fn apply(t: &GarmentTemplate, fields: &Value) -> Result<GarmentTemplate, String> {
    let cmd = agent_edit::parse("BustDarts", fields)?;
    Ok(authoring::apply(t, cmd)?.template)
}

#[test]
fn full_back_coverage_equal_legs_and_reversed_chains_survive_reload() {
    for swapped in [false, true] {
        let mut t = basic(GarmentKind::Dress, 1);
        if swapped {
            for s in &mut t.seams {
                if s.id.starts_with("side-") {
                    std::mem::swap(&mut s.a, &mut s.b);
                    s.b.reversed = true;
                    s.reverse_b = true;
                }
            }
        }
        let before = serde_json::to_value(&t).unwrap();
        let preview = agent_ops::preview_refit(&t, &request()).unwrap();
        assert_eq!(before, serde_json::to_value(&t).unwrap());
        assert_eq!(preview["applied"], false);
        if swapped {
            let row = preview["seams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == "side-right")
                .unwrap();
            assert_eq!(row["b_reversed"], json!([true, true]));
            assert_eq!(row["reverse_b"], true);
        }
        let edit = &preview["edit_if_accepted"];
        assert_eq!(edit["op"], "BustDarts");
        let changed = apply(&t, &edit["fields"]).unwrap();
        let after: GarmentTemplate =
            serde_json::from_slice(&serde_json::to_vec(&changed).unwrap()).unwrap();
        after.compile().unwrap();
        assert_eq!(after.seams.len(), t.seams.len() + 2);
        let poly = after.panels[0].polygon.as_ref().unwrap();
        let old = t.panels[0].polygon.as_ref().unwrap();
        let at = |e: &str| poly.points[poly.edges.iter().position(|v| v == e).unwrap()];
        for (edge, q) in old.edges.iter().zip(&old.points) {
            let new = at(edge);
            let shift = if edge == "hem" || edge == "side-left" {
                0.02
            } else {
                0.
            };
            assert!((new.y - q.y - shift).abs() < 1e-10 && (new.x - q.x).abs() < 1e-10);
        }
        for s in &after.seams {
            if s.id.starts_with("side-") {
                let other = s.side(!swapped).collect::<Vec<_>>();
                assert_eq!(other.len(), 1);
                assert_eq!(other[0].panel, "back");
                assert_eq!(other[0].range, [0., 1.]);
                let parts = s.side(swapped).collect::<Vec<_>>();
                assert_eq!(parts.len(), 2);
                assert_eq!(
                    parts[usize::from(swapped)].edge.as_deref(),
                    Some(s.id.as_str())
                );
                let sum: f64 = parts
                    .iter()
                    .map(|r| authoring::edge_length(poly, r.edge.as_deref().unwrap()).unwrap())
                    .sum();
                assert!((sum - authoring::edge_length(old, &s.id).unwrap()).abs() < 1e-9);
            } else if s.id.starts_with("dart_") {
                let a = authoring::edge_length(poly, s.a.edge.as_deref().unwrap()).unwrap();
                let b = authoring::edge_length(poly, s.b.edge.as_deref().unwrap()).unwrap();
                assert!(s.reverse_b && !s.allow_ease && (a - b).abs() < 1e-9);
                assert!(
                    preview["seams"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| r["id"] == s.id
                            && r["before"].is_null()
                            && r["rest"]["review"] == false)
                );
            }
        }
        assert!(apply(&after, &edit["fields"]).is_err());
    }
}

#[test]
fn refuses_incompatible_geometry_and_metadata_without_editing() {
    let original = basic(GarmentKind::Dress, 1);
    let reject = |t: &GarmentTemplate| {
        let snapshot = serde_json::to_value(t).unwrap();
        assert!(apply(t, &request()["bust_darts"]).is_err());
        assert_eq!(snapshot, serde_json::to_value(t).unwrap());
    };
    let mut t = original.clone();
    t.panels[0].cutting.fold_edge = Some("side-right".into());
    reject(&t);
    let mut t = original.clone();
    let rear = &mut t.panels[1].polygon.as_mut().unwrap().edges;
    *rear
        .iter_mut()
        .find(|e| e.as_str() == "side-right")
        .unwrap() = "not-the-side".into();
    assert!(
        apply(&t, &request()["bust_darts"])
            .unwrap_err()
            .contains("outer edges")
    );
    let mut t = original.clone();
    t.panels[0].cutting.fold_edge = Some("side-right-2".into());
    assert!(
        apply(&t, &request()["bust_darts"])
            .unwrap_err()
            .contains("collision")
    );
    let mut t = original.clone();
    t.panels[0]
        .polygon
        .as_mut()
        .unwrap()
        .target_lengths
        .insert("side-left-2".into(), 0.2);
    assert!(
        apply(&t, &request()["bust_darts"])
            .unwrap_err()
            .contains("collision")
    );
    let mut t = original.clone();
    t.panels[0].polygon.as_mut().unwrap().points.clear();
    reject(&t);
    let mut t = original.clone();
    t.seams
        .iter_mut()
        .find(|s| s.id == "side-left")
        .unwrap()
        .b
        .range = [0.1, 1.];
    reject(&t);
    let mut t = original.clone();
    t.locked_panels.insert("front".into());
    reject(&t);
    let mut q = request();
    q["bust_darts"]["tip_y_cm"] = json!(48.);
    assert!(
        apply(&original, &q["bust_darts"])
            .unwrap_err()
            .contains("outward")
    );
}
