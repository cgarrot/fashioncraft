use fashioncraft::agent_headless::{HeadlessOptions, HeadlessSession, default_avatar_path};
use serde_json::{Value, json};

#[test]
fn preview_refit_is_read_only_and_available_without_a_spec() {
    let mut session =
        HeadlessSession::empty(default_avatar_path(), HeadlessOptions::default()).unwrap();
    let before = session.scene_summary();
    let answer = session.call_tool("preview_refit", &json!({})).joined_text();
    let result: Value = serde_json::from_str(&answer).unwrap();
    assert_eq!(result["candidate"], false);
    assert_eq!(result["active"], 0);
    assert_eq!(result["fit_verified"], false);
    assert_eq!(session.scene_summary(), before);
}

#[test]
fn walk_seams_accepts_the_same_closed_spec_as_preview() {
    let tools = fashioncraft::agent::tools();
    let schema = |name: &str| &tools.iter().find(|t| t.name == name).unwrap().input_schema;
    assert_eq!(schema("walk_seams"), schema("preview_pattern"));
    assert_eq!(schema("walk_seams")["additionalProperties"], false);
    assert!(schema("walk_seams")["properties"]["jacket_fit"].is_object());
}

#[test]
fn mirrored_hood_stitches_brow_to_brow_and_nape_to_nape() {
    use fashioncraft::{
        avatar::SurfaceMesh,
        garment_spec::{self, Body},
    };
    let path = default_avatar_path();
    let avatar = SurfaceMesh::load_obj(&path).unwrap();
    let body = Body::of_avatar(&path).unwrap();
    for input in [
        include_str!("../evals/jacket-fit/paf-hood.json"),
        include_str!("../evals/jacket-fit/high-hood.json"),
    ] {
        let spec = serde_json::from_str(input).unwrap();
        let draft = garment_spec::compile(&spec, &body, Some(&avatar.vertices)).unwrap();
        let g = draft.template.compile().unwrap();
        for id in ["hood-crown", "hood-nape"] {
            let seam = g.seams.iter().find(|s| s.id == id).unwrap();
            assert!(seam.samples.len() > 2);
            for stitch in &seam.samples {
                let gap: glam::DVec3 = stitch
                    .point
                    .terms
                    .iter()
                    .map(|&(i, w)| g.initial_state.x[i] * w)
                    .sum();
                // The panels start separated across x. The other coordinates must agree.
                assert!(gap.y.hypot(gap.z) < 1e-6, "{id}: {gap:?}");
            }
        }
    }
}

#[test]
fn a_photo_jacket_search_keeps_the_chest_track_and_leaves_the_scene_alone() {
    let mut session =
        HeadlessSession::empty(default_avatar_path(), HeadlessOptions::default()).unwrap();
    let before = session
        .call_tool("scene_summary", &json!({"full":true}))
        .joined_text();
    let mut spec: Value =
        serde_json::from_str(include_str!("../evals/jacket-fit/paf-hood.json")).unwrap();
    spec["chest_opening"] = json!({"bottom_cm":[8,13],"top_cm":[15,32],"closed":0.6});
    let call = |s: &mut HeadlessSession, name: &str, v: &Value| {
        let text = s.call_tool(name, v).joined_text();
        serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("{name}: {text}"))
    };
    let audit = call(&mut session, "walk_seams", &spec);
    assert!(
        audit["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|pair| pair["id"] == "chest-zip")
    );
    let result = call(
        &mut session,
        "optimize_candidate",
        &json!({"spec":spec,"targets_cm":{"flat_chest":58.5}}),
    );
    assert_eq!(result["applied"], false);
    assert!(result["visual_score"].is_null());
    assert!(result["best_feasible_spec"].is_null());
    let best = &result["closest_rest_spec"];
    assert_eq!(best["chest_opening"]["closed"], 0.6);
    assert!(best.as_object().unwrap().values().all(|v| !v.is_null()));
    assert!(best.get("silhouette").is_none());
    let preview = call(&mut session, "preview_pattern", best);
    assert!((preview["flat_chest_cm"].as_f64().unwrap() - 58.5).abs() < 0.2);
    assert_eq!(
        session
            .call_tool("scene_summary", &json!({"full":true}))
            .joined_text(),
        before
    );
}
