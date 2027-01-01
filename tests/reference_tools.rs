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
fn diagnosis_is_read_only_and_refuses_to_guess_before_simulation() {
    let mut session =
        HeadlessSession::empty(default_avatar_path(), HeadlessOptions::default()).unwrap();
    let before = session.scene_summary();
    let text = session.call_tool("diagnose_fit", &json!({})).joined_text();
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["stage"], "placement_or_simulation");
    assert_eq!(result["applied"], false);
    assert_eq!(session.scene_summary(), before);
}

#[test]
fn diagnosis_uses_active_pairs_not_nearest_outline_or_body_zone() {
    use fashioncraft::{
        agent_check::{diagnose_fit, simulation_check},
        garment::presets::{GarmentKind, basic},
    };
    let mut t = basic(GarmentKind::Dress, 1);
    let mut report = json!({"ok":true,"simulated":true,"pressure_measured":true,"settling":{"settled":true},
        "seams":{"open":[]},"inside_body":[],"pressure_over_limit":[],"rest_review":{"review_count":0},
        "strain_over_limit":[{"worst":22.4,"limit_percent":16,"where":{"piece":"back","at_cm":[72,3.5]}}],
        "comfort":{"worst_ratio":1.0,"hotspots":[{"zone":"axilla","cause_panel":"front","over_limit":true,"ratio":1.0,"where":{"piece":"front","at_cm":[50,35]}}]}});
    let g = t.compile().unwrap();
    let d = diagnose_fit(&g, &report);
    assert_eq!(d["issue_count"], 2);
    let hit = &d["issues"][0]["stitches"]["nearest"][0];
    assert_eq!(hit["seam"], "shoulder-right");
    assert_eq!(hit["partner"], "front");
    assert_eq!(hit["sample_distance_cm"], 0.0);
    assert_eq!(d["issues"][1]["stitches"]["count"], 0);
    assert_eq!(d["check"]["review_required"], true);
    assert_eq!(d["stage"], "snapshot_only");
    assert!(d["issues"][0]["suggested_test"].is_null());
    let run = simulation_check(&g, &report, true);
    assert!(run["diagnosis"]["issues"][0]["suggested_test"].is_string());
    report["comfort"]["hotspots"][0]["cause_panel"] = Value::Null;
    let unknown = simulation_check(&g, &report, true);
    let issue = &unknown["diagnosis"]["issues"][1];
    assert_eq!(issue["location_basis"], "unattributed_body_contact");
    assert!(
        issue["suggested_test"].is_null()
            && issue["piece"].is_null()
            && issue["stitches"].is_null()
    );
    t.inactive_seams.insert("shoulder-right".into());
    assert_eq!(
        diagnose_fit(&t.compile().unwrap(), &report)["issues"][0]["stitches"]["count"],
        0
    );
    report["seams"]["open"] = json!([{"seam":"side-left","gap_mm":9}]);
    let blocked = diagnose_fit(&g, &report);
    assert_eq!(blocked["stage"], "assembly");
    assert!(blocked["issues"][0]["suggested_test"].is_null());
    report["simulation_paused"] = json!(true);
    assert_eq!(
        diagnose_fit(&g, &report)["stage"],
        "placement_or_simulation"
    );
}

#[test]
fn library_search_filters_real_construction_without_installing_a_pattern() {
    let mut session =
        HeadlessSession::empty(default_avatar_path(), HeadlessOptions::default()).unwrap();
    let before = session.scene_summary();
    let mut call = |name: &str, args: Value| -> Value {
        serde_json::from_str(&session.call_tool(name, &args).joined_text()).unwrap()
    };
    let all = call("search_pattern_library", json!({}));
    let hits = all["results"].as_array().unwrap();
    assert_eq!(hits.len(), fashioncraft::template_catalog::ENTRIES.len());
    for hit in hits {
        let info = call(
            "inspect_construction",
            json!({"template_id":hit["template_id"]}),
        );
        assert_eq!(info["provenance"]["license"], "MIT");
        assert_eq!(info["features"], hit["features"]);
        assert_eq!(
            info["panels"].as_array().unwrap().len() as u64,
            hit["panels"].as_u64().unwrap()
        );
    }
    let dress = call(
        "search_pattern_library",
        json!({"query":"robe emmanchure","require":["armhole"]}),
    );
    assert_eq!(dress["results"][0]["template_id"], "dress");
    let chain = call(
        "search_pattern_library",
        json!({"require":["chain","partial"]}),
    );
    assert_eq!(chain["results"][0]["template_id"], "partial-chain");
    assert_eq!(
        call("search_pattern_library", json!({"require":["zipper"]}))["results"],
        json!([])
    );
    assert_eq!(call("inspect_construction", json!({}))["panels"], json!([]));
    assert!(
        fashioncraft::agent_ops::search_pattern_library(&json!({"path":"other.json"})).is_err()
    );
    assert!(
        fashioncraft::agent_ops::search_pattern_library(&json!({"require":["unknown"]})).is_err()
    );
    assert_eq!(before, session.scene_summary());
}

#[test]
fn isolated_probe_tracks_control_and_release_without_mutation() {
    use fashioncraft::{
        agent_ops::probe::Probe, fitting::FittingProject, garment::GarmentTemplate,
    };
    use std::sync::atomic::AtomicBool;
    let mut project = FittingProject::empty(default_avatar_path());
    project.avatar_removed = true;
    project.template = GarmentTemplate::two_panel_demo();
    project.template.panels.truncate(1);
    project.template.panels[0].pins.clear();
    project.template.seams.clear();
    let mut session = HeadlessSession::new(project, HeadlessOptions::default()).unwrap();
    session.settings.gravity = glam::DVec3::ZERO;
    let args = json!({"piece":"left","at_cm":[20,30],"pull_cm":[0,0,1]});
    assert!(Probe::snapshot(&session.scene, &session.settings, &args).is_err());
    session.scene.state.time = 1.;
    for x in &mut session.scene.state.x {
        x.z += 0.01;
    }
    let before = serde_json::to_value(&session.scene.state).unwrap();
    let mut bad = args.clone();
    bad["at_cm"] = json!([-1, 12]);
    assert!(Probe::snapshot(&session.scene, &session.settings, &bad).is_err());
    bad = args.clone();
    bad["pull_cm"] = json!([3, 3, 0]);
    assert!(Probe::snapshot(&session.scene, &session.settings, &bad).is_err());
    assert!(
        Probe::snapshot(&session.scene, &session.settings, &args)
            .unwrap()
            .run(&AtomicBool::new(true))
            .is_err()
    );
    let text = session.call_tool("probe_drape", &args).joined_text();
    let result: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(result["applied"], false);
    let vertex = json!({"piece":"left","at_cm":[0,0],"pull_cm":[0,0,1]});
    let brush = Probe::snapshot(&session.scene, &session.settings, &vertex)
        .unwrap()
        .run(&AtomicBool::new(false))
        .unwrap();
    assert_eq!(brush["point_only"], false);
    let frames = result["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 14);
    assert!(frames[5]["spring_resultant_n"].as_f64().unwrap() > 0.);
    assert!(frames[5]["relative_mm"][2].as_f64().unwrap() > 0.);
    assert!(
        frames
            .iter()
            .all(|f| f["control_drift_mm"].as_f64().unwrap() < 1e-5)
    );
    assert!(
        frames[6..]
            .iter()
            .all(|f| f["loaded"] == false && f["spring_resultant_n"] == 0.)
    );
    assert_eq!(before, serde_json::to_value(&session.scene.state).unwrap());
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
