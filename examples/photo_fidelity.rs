//! Runnable example for the photo-to-pattern fidelity evaluator.
//!
//! Run with:
//!     cargo run --example photo_fidelity             # built-in demo
//!     cargo run --example photo_fidelity -- case.json # evaluate a JSON file
//!
//! The built-in demo evaluates three synthetic cases on the same reference
//! jacket:
//!   1. identical candidate (passes, score 100),
//!   2. wrong sleeve length and missing front zip (fails),
//!   3. identical geometry but physically invalid pattern (fails at 100).
//!
//! With a JSON file argument, the full report is printed as pretty JSON on
//! stdout. Exit code: 0 = pass, 1 = valid input but verdict is not pass,
//! 2 = unreadable file or invalid input.
//!
//! All numbers below are synthetic measurements in centimetres on a
//! pre-aligned front/back frame; nothing is read from a model-reported score.

use fashioncraft::photo_fidelity::{PHYSICAL_REQUIRED, SCHEMA, evaluate, evaluate_json};
use serde_json::{Map, Value, json};

fn physical() -> Value {
    let mut m = Map::new();
    for k in PHYSICAL_REQUIRED {
        m.insert((*k).to_string(), Value::Bool(true));
    }
    m.insert("zip_states_tested".to_string(), Value::Bool(true));
    Value::Object(m)
}

fn view() -> Value {
    json!({
        "aligned": true,
        "mirrored": false,
        "unit": "cm",
        "scale": {"mode": "calibrated"},
        "garment": [[0.0, 0.0], [40.0, 0.0], [40.0, 60.0], [0.0, 60.0]],
        "parts": {
            "torso": {"visible": true, "polygon": [[5.0, 0.0], [35.0, 0.0], [35.0, 40.0], [5.0, 40.0]]},
            "sleeves": {"visible": true, "polygon": [[0.0, 5.0], [40.0, 5.0], [40.0, 20.0], [0.0, 20.0]]},
            "hood": {"visible": true, "polygon": [[10.0, 0.0], [30.0, 0.0], [30.0, 10.0], [10.0, 10.0]]}
        },
        "measurements": {
            "body_length": {"value": 65.0, "unit": "cm", "uncertainty_cm": 0.2},
            "chest_width": {"value": 48.0, "unit": "cm", "uncertainty_cm": 0.2},
            "sleeve_reach": {"value": 55.0, "unit": "cm", "uncertainty_cm": 0.2},
            "cuff_width": {"value": 12.0, "unit": "cm", "uncertainty_cm": 0.2}
        },
        "features": [
            {"id": "raglan_fl", "kind": "raglan", "observed": true, "points": [[8.0, 5.0], [30.0, 25.0]]},
            {"id": "yoke", "kind": "panel_join", "observed": true, "points": [[5.0, 15.0], [35.0, 15.0]]}
        ],
        "curves": [
            {"name": "neckline", "points": [[10.0, 5.0], [20.0, 8.0], [30.0, 5.0]], "visible": true},
            {"name": "armhole", "points": [[5.0, 15.0], [8.0, 25.0], [5.0, 35.0]], "visible": true}
        ],
        "closures": [
            {"id": "centre_zip", "kind": "zip", "side": "centre", "functional": true,
             "endpoints": [[20.0, 0.0], [20.0, 60.0]], "orientation": [0.0, 1.0], "critical": true}
        ],
        "profile": {
            "sleeve": [10.0, 12.0, 14.0, 12.0, 10.0],
            "torso": [40.0, 38.0, 36.0, 30.0, 28.0],
            "gather_cuff": 0.35,
            "gather_hem": 0.25
        }
    })
}

fn document() -> Value {
    let f = view();
    let b = view();
    json!({
        "schema": SCHEMA,
        "case": "example-jacket",
        "body_length_cm": 65.0,
        "reference": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
        "candidate": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
        "physical": physical(),
    })
}

fn print_summary(label: &str, report: &Value) {
    let failed: Vec<&str> = report["gates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["pass"] != true)
        .map(|g| g["name"].as_str().unwrap())
        .collect();
    println!(
        "{label}: verdict={} passed={} score={:?} failed_gates={:?}",
        report["verdict"], report["passed"], report["score"], failed
    );
}

fn evaluate_case(label: &str, doc: &Value) {
    match evaluate(doc) {
        Ok(report) => print_summary(label, &report),
        Err(e) => println!("{label}: invalid input: {e}"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() > 1 {
        eprintln!("usage: photo_fidelity [case.json]");
        std::process::exit(2);
    }
    if let Some(path) = args.first() {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("{path}: cannot read file: {e}");
                std::process::exit(2);
            }
        };
        match evaluate_json(&text) {
            Ok(report) => {
                let pretty =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string());
                println!("{pretty}");
                if report["passed"] != true {
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("{path}: invalid input: {e}");
                std::process::exit(2);
            }
        }
        return;
    }

    // 1. Identity: perfect geometry must score 100 and pass every gate.
    evaluate_case("identical", &document());

    // 2. Wrong sleeve length (+5 cm) and the front zip removed.
    let mut wrong = document();
    wrong["candidate"]["views"]["front"]["measurements"]["sleeve_reach"]["value"] = json!(60.0);
    wrong["candidate"]["views"]["front"]["closures"] = json!([]);
    evaluate_case("wrong-dimension-and-closure", &wrong);

    // 3. Visually identical but physically invalid: resemblance stays 100,
    //    the physical gate fails and the verdict is fail.
    let mut invalid = document();
    invalid["physical"]["no_ogc_initial_intersection"] = json!(false);
    evaluate_case("physically-invalid", &invalid);
}
