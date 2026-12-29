//! Bounded rest-pattern search. Never opens a live user project. See docs/jacket-fit.md.
use fashioncraft::{
    agent_headless::{HeadlessOptions, HeadlessSession, default_avatar_path},
    garment_spec::{GarmentSpec, Kind},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: String,
    spec: GarmentSpec,
    targets_cm: BTreeMap<String, f64>,
    #[serde(default)]
    avatar: Option<PathBuf>,
}

// A measurement is paired with the one parameter used to propose its correction.
// A material path is not a measurement of a particular drape or a pixel score.
fn metrics(preview: &Value) -> BTreeMap<&'static str, (f64, &'static str, f64)> {
    let p = &preview["panels"];
    let mut m = BTreeMap::new();
    let mut add = |key, v: Option<f64>, field, gain| {
        if let Some(value) = v {
            m.insert(key, (value, field, gain));
        }
    };
    add(
        "zip_neck_offset",
        preview["zip_neck_offset_cm"].as_f64(),
        "zip_neck_offset_cm",
        1.,
    );
    let right = &p["sleeve-right"];
    add(
        "sleeve_span",
        right["anchor_span_cm"][0].as_f64(),
        "upper_arm_cm",
        1.,
    );
    add(
        "sleeve_drop",
        right["anchor_span_cm"][1].as_f64(),
        "sleeve_extra_cm",
        1.,
    );
    add(
        "hood_height",
        p["hood-right"]["anchor_span_cm"][1].as_f64(),
        "hood_height_cm",
        1.,
    );
    add(
        "hood_crown",
        p["hood-right"]["edge_cm"]["crown"].as_f64(),
        "hood_back_extra_cm",
        1.,
    );
    if let Some(hem) = right["edge_cm"]["hem"].as_f64().filter(|v| *v > 0.) {
        add(
            "flat_cuff",
            p["cuff-right"]["edge_cm"]["attach"]
                .as_f64()
                .map(|x| x / 2.),
            "cuff_ratio",
            2. / hem,
        );
    }
    let circumference = [
        "hem-band-front-right",
        "hem-band-front-left",
        "hem-band-back",
    ]
    .iter()
    .map(|id| p[*id]["edge_cm"]["attach"].as_f64())
    .sum::<Option<f64>>();
    if let Some(c) = circumference.filter(|c| *c > 0.) {
        let ratio = preview["requested"]["hem_ratio"].as_f64().unwrap_or(0.90);
        add("flat_hem_band", Some(c / 2.), "hem_ratio", 2. * ratio / c);
    }
    add(
        "flat_chest",
        preview["flat_chest_cm"].as_f64(),
        "chest_ease_cm",
        2.,
    );
    m
}

fn eligible(report: &Value) -> bool {
    matches!(
        report["run"]["stopped"].as_str(),
        Some("at rest" | "after the seconds given")
    ) && report["run"]["steps"].as_u64().is_some_and(|n| n > 0)
        && report["run_problem"].is_null()
        && report["ok"] == true
        && report["settling"]["settled"] == true
        && report["simulated"] == true
        && report["pressure_measured"] == true
        && report["seams"]["open"]
            .as_array()
            .is_some_and(Vec::is_empty)
        && report["seams"]["total"].as_u64().is_some_and(|n| n > 0)
        && [
            "problems",
            "pressure_over_limit",
            "strain_over_limit",
            "inside_body",
        ]
        .iter()
        .all(|field| report[*field].as_array().is_some_and(Vec::is_empty))
}

fn run(r: Request, drape: bool) -> Result<Value, String> {
    if r.schema != "fashioncraft.jacket-search/1"
        || r.spec.kind != Kind::Jacket
        || r.spec.jacket_fit.is_none()
        || r.targets_cm.is_empty()
        || r.targets_cm.iter().any(|(key, v)| {
            !v.is_finite()
                || if key == "zip_neck_offset" {
                    !(-6.0..=6.).contains(v)
                } else {
                    !(1.0..=250.).contains(v)
                }
        })
    {
        return Err(
            "Expected a v1 jacket search, jacket_fit and lengths in cm (1..250) or signed zip_neck_offset (-6..6)".into(),
        );
    }
    let avatar = r.avatar.unwrap_or_else(default_avatar_path);
    let mut session = HeadlessSession::empty(avatar.clone(), HeadlessOptions::default())?;
    let mut spec = serde_json::to_value(&r.spec).map_err(|e| e.to_string())?;
    let mut trace = Vec::new();
    let mut candidates = Vec::new();
    let mut alternatives = Vec::new();
    let mut tried = Vec::new();
    let mut best = f64::INFINITY;
    let mut stalled = 0;
    let schema = garment_spec_schema();
    for _ in 0..12 {
        tried.push(spec.clone());
        let result = session.call_tool("preview_pattern", &spec);
        let Ok(preview) = serde_json::from_str::<Value>(&result.joined_text()) else {
            trace.push(json!({"error":result.joined_text(),"fit":spec["jacket_fit"]}));
            let Some(other) = alternatives.pop() else {
                break;
            };
            spec = other;
            continue;
        };
        if preview["preview"] != true {
            return Err("No preview returned".into());
        }
        let observed = metrics(&preview);
        let mut errors = json!({});
        let mut loss = 0.;
        let mut proposals = Vec::new();
        for (k, target) in &r.targets_cm {
            let &(actual, field, gain) = observed
                .get(k.as_str())
                .ok_or_else(|| format!("Unknown or unavailable target {k}"))?;
            let old = spec["jacket_fit"][field]
                .as_f64()
                .ok_or_else(|| format!("Set jacket_fit.{field} explicitly for target {k}"))?;
            let delta = target - actual;
            errors[k] = json!({"target_cm":target,"actual_cm":actual,"error_cm":-delta});
            // An offset can be zero. Normalize it by its supported one-sided range.
            let error = delta.abs() / if k == "zip_neck_offset" { 6. } else { *target };
            loss += error;
            let bounds = &schema[field];
            let next = (old + delta * gain).clamp(
                bounds["minimum"].as_f64().unwrap(),
                bounds["maximum"].as_f64().unwrap(),
            );
            if (next - old).abs() > 1e-6 && delta.abs() > 0.05 {
                proposals.push((error, field, next));
            }
        }
        loss /= r.targets_cm.len() as f64;
        trace.push(json!({"fit":spec["jacket_fit"],"measurements":errors,"mean_absolute_relative_error":loss,"notes":preview["notes"]}));
        candidates.push((loss, spec.clone()));
        if loss >= best - 1e-6 {
            stalled += 1;
        } else {
            best = loss;
            stalled = 0;
        }
        if stalled >= 2 {
            break;
        }
        proposals.sort_by(|a, b| b.0.total_cmp(&a.0));
        alternatives = proposals
            .into_iter()
            .rev()
            .filter_map(|(_, field, value)| {
                let mut next = spec.clone();
                next["jacket_fit"][field] = json!(value);
                (!tried.contains(&next)).then_some(next)
            })
            .collect();
        let Some(next) = alternatives.pop() else {
            break;
        };
        spec = next;
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut trials = Vec::new();
    let mut feasible = None;
    if drape {
        for (_, v) in candidates.iter().take(3) {
            // Every trial owns a fresh scene. Neither failure nor cancellation can apply it.
            let attempt = (|| -> Result<Value, String> {
                let mut trial = HeadlessSession::empty(
                    avatar.clone(),
                    HeadlessOptions {
                        sim_seconds_cap: 5.,
                        wall_seconds_cap: 120.,
                        ..Default::default()
                    },
                )?;
                trial.build_spec(
                    &serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
                    false,
                )?;
                if let Some(e) = trial.start_problem() {
                    return Err(e);
                }
                let run = trial.run_simulation(5., true);
                let mut check = trial.garment_check();
                check["run"] = run;
                check["run_problem"] = trial.simulation_problem().unwrap_or(Value::Null);
                Ok(check)
            })();
            let report = attempt.unwrap_or_else(|e| json!({"ok":false,"error":e}));
            let pass = eligible(&report);
            trials.push(json!({"fit":v["jacket_fit"],"check":report,"eligible":pass}));
            if pass {
                feasible = Some(v.clone());
                break;
            }
        }
    }
    Ok(
        json!({"schema":"fashioncraft.jacket-search-result/1","visual_score":null,"applied":false,"previews":trace,
        "closest_rest_spec":candidates.first().map(|(_,v)|v),"physical_trials":trials,"best_feasible_spec":feasible}),
    )
}
fn garment_spec_schema() -> Value {
    fashioncraft::garment_spec::schema_properties()["jacket_fit"]["properties"].clone()
}
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let input = args
        .next()
        .ok_or("usage: jacket_search request.json [--drape]")?;
    let drape = match args.next().as_deref() {
        None => false,
        Some("--drape") => true,
        _ => return Err("Expected --drape".into()),
    };
    if args.next().is_some() {
        return Err("Unexpected arguments".into());
    }
    let request = serde_json::from_slice(&std::fs::read(input).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&run(request, drape)?).unwrap()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_search_improves_dimensions_without_claiming_a_fit() {
        let req = serde_json::from_str(include_str!("../evals/jacket-fit/synthetic.json")).unwrap();
        let report = run(req, false).unwrap();
        let trace = report["previews"].as_array().unwrap();
        assert!((2..=12).contains(&trace.len()));
        assert!(trace.iter().all(|v| v.get("error").is_none()), "{trace:?}");
        let loss = |v: &Value| v["mean_absolute_relative_error"].as_f64().unwrap();
        assert!(loss(trace.last().unwrap()) < loss(&trace[0]));
        assert!(report["best_feasible_spec"].is_null() && report["visual_score"].is_null());
        assert_eq!(report["applied"], false);
    }
    #[test]
    fn signed_zip_target_can_cross_the_midline_and_return_to_zero() {
        let spec: Value =
            serde_json::from_str(include_str!("../evals/jacket-fit/offset.json")).unwrap();
        for target in [0., 2.5] {
            let request=serde_json::from_value(json!({"schema":"fashioncraft.jacket-search/1","spec":spec,"targets_cm":{"zip_neck_offset":target}})).unwrap();
            let result = run(request, false).unwrap();
            assert_eq!(
                result["closest_rest_spec"]["jacket_fit"]["zip_neck_offset_cm"], target,
                "{result}"
            );
            assert_eq!(result["previews"][1]["mean_absolute_relative_error"], 0.);
        }
    }
    #[test]
    fn no_partial_check_can_win() {
        let mut v = json!({"ok":true,"simulated":true,"pressure_measured":true,"seams":{"open":[],"total":22},"problems":[],"inside_body":[],"pressure_over_limit":[],"strain_over_limit":[]});
        assert!(!eligible(&v));
        v["settling"] = json!({"settled":true});
        assert!(!eligible(&v));
        v["run"] = json!({"steps":180,"stopped":"at the wall-clock cap"});
        assert!(!eligible(&v));
        v["run"]["stopped"] = json!("at rest");
        assert!(eligible(&v));
        v["run_problem"] = json!({"error":"solver failure"});
        assert!(!eligible(&v));
        v["run_problem"] = Value::Null;
        v["seams"]["open"] = json!([{"gap_mm":30.}]);
        assert!(!eligible(&v));
    }
}
