//! Photo-to-pattern fidelity evaluator (deterministic, CPU-only, no LLM).
//!
//! Contract and method are documented in `docs/photo-fidelity-evaluator.md`.
//! The evaluator never reads a score from the input: every group is computed
//! from measured geometry (polygons, landmarks, measurements, feature sets,
//! sampled curves, closure tracks and width/gather profiles).

use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const SCHEMA: &str = "fashioncraft.photo-fidelity/1";
pub const RESULT_SCHEMA: &str = "fashioncraft.photo-fidelity-result/1";

pub const WEIGHT_SILHOUETTE: f64 = 25.0;
pub const WEIGHT_PROPORTIONS: f64 = 25.0;
pub const WEIGHT_CONSTRUCTION: f64 = 20.0;
pub const WEIGHT_CURVES: f64 = 15.0;
pub const WEIGHT_CLOSURES: f64 = 10.0;
pub const WEIGHT_VOLUME: f64 = 5.0;

/// Relative error at which proportion quality reaches zero.
pub const PROPORTIONS_ZERO_CREDIT: f64 = 0.20;
/// Curve deviation zero-credit, as a fraction of body length.
pub const CURVES_ZERO_CREDIT_FRACTION: f64 = 0.05;
/// Closure endpoint zero-credit, as a fraction of body length.
pub const CLOSURE_ENDPOINT_FRACTION: f64 = 0.08;
/// Closure orientation zero-credit in degrees.
pub const CLOSURE_ORIENTATION_ZERO_DEG: f64 = 30.0;
/// Construction feature point tolerance, as a fraction of body length.
pub const CONSTRUCTION_TOLERANCE_FRACTION: f64 = 0.03;
/// Relative error at which normalized width-profile quality reaches zero.
pub const VOLUME_WIDTH_ZERO_CREDIT: f64 = 0.25;
/// Relative error at which gather-zone quality reaches zero.
pub const GATHER_ZERO_CREDIT: f64 = 0.20;

pub const MIN_GROUP: f64 = 0.80;
pub const MIN_VIEW_SILHOUETTE: f64 = 0.85;
pub const MIN_COVERAGE: f64 = 0.80;
/// Total score must be strictly above this value.
pub const PASS_STRICTLY_ABOVE: f64 = 90.0;
pub const KEY_LENGTH_ABS_CM: f64 = 1.0;
pub const KEY_LENGTH_REL: f64 = 0.03;

const CURVE_SAMPLES: usize = 32;
const GRID: usize = 256;
const PROFILE_SAMPLES: usize = 16;

/// Physical constraints, kept separate from visual similarity. Every listed
/// check must be present and `true`. `zip_states_tested` becomes required when
/// the reference declares a visible functional `zip` closure; otherwise it is
/// optional, but a present `false` value still fails. Missing required checks
/// fail (unproven).
pub const PHYSICAL_REQUIRED: &[&str] = &[
    "valid_template",
    "seam_mates_and_directions",
    "no_invalid_contour",
    "no_unintended_overlap_or_duplicate_closure",
    "mesh_quality_ok",
    "recomputes_caches",
    "save_reload_recompile",
    "separated_arrangement",
    "no_ogc_initial_intersection",
    "no_unintended_body_penetration",
    "settled_drape",
    "intended_seams_closed",
    "no_failed_pressure_strain_checks",
    "independent_visual_review_ok",
];
pub const PHYSICAL_OPTIONAL: &[&str] = &["zip_states_tested"];

/// Quality for a signed or relative error against a zero-credit width.
/// Non-finite errors or widths score zero.
pub fn quality(error: f64, zero_credit: f64) -> f64 {
    if !error.is_finite() || !zero_credit.is_finite() || zero_credit <= 0.0 {
        return 0.0;
    }
    (1.0 - error.abs() / zero_credit).clamp(0.0, 1.0)
}

/// Weighted total in [0, 100] from the six group scores (each in [0, 1]).
pub fn total_score(groups: &[f64; 6]) -> f64 {
    let weights = [
        WEIGHT_SILHOUETTE,
        WEIGHT_PROPORTIONS,
        WEIGHT_CONSTRUCTION,
        WEIGHT_CURVES,
        WEIGHT_CLOSURES,
        WEIGHT_VOLUME,
    ];
    weights
        .iter()
        .zip(groups.iter())
        .map(|(w, g)| w * g.clamp(0.0, 1.0))
        .sum()
}

/// The score gate is strict: 90.0 itself does not pass.
pub fn strictly_above_pass_threshold(score: f64) -> bool {
    score.is_finite() && score > PASS_STRICTLY_ABOVE
}

// ---------------------------------------------------------------------------
// Geometry (aligned frame, points as [x, y])
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pt {
    x: f64,
    y: f64,
}

impl Pt {
    fn sub(self, o: Pt) -> Pt {
        Pt {
            x: self.x - o.x,
            y: self.y - o.y,
        }
    }
    fn dot(self, o: Pt) -> f64 {
        self.x * o.x + self.y * o.y
    }
    fn norm(self) -> f64 {
        self.dot(self).sqrt()
    }
    fn dist(self, o: Pt) -> f64 {
        self.sub(o).norm()
    }
}

fn parse_point(v: &Value, what: &str) -> Result<Pt, String> {
    let a = v
        .as_array()
        .ok_or_else(|| format!("{what}: point must be [x, y]"))?;
    if a.len() != 2 {
        return Err(format!("{what}: point must have 2 coordinates"));
    }
    let x = finite_f64(&a[0], what)?;
    let y = finite_f64(&a[1], what)?;
    Ok(Pt { x, y })
}

fn finite_f64(v: &Value, what: &str) -> Result<f64, String> {
    let f = v
        .as_f64()
        .ok_or_else(|| format!("{what}: number expected"))?;
    if !f.is_finite() {
        return Err(format!("{what}: non-finite number"));
    }
    Ok(f)
}

fn parse_points(v: &Value, what: &str, min: usize) -> Result<Vec<Pt>, String> {
    let a = v
        .as_array()
        .ok_or_else(|| format!("{what}: point array expected"))?;
    if a.len() < min {
        return Err(format!("{what}: at least {min} points required"));
    }
    a.iter().map(|p| parse_point(p, what)).collect()
}

fn parse_vec(v: &Value, what: &str) -> Result<Vec<f64>, String> {
    let a = v
        .as_array()
        .ok_or_else(|| format!("{what}: number array expected"))?;
    if a.is_empty() {
        return Err(format!("{what}: must not be empty"));
    }
    a.iter().map(|x| finite_f64(x, what)).collect()
}

/// Deterministic scanline-ish polygon IoU on a fixed 256x256 grid over the
/// union bounding box (cell centers, even-odd rule).
fn polygon_iou(a: &[Pt], b: &[Pt]) -> f64 {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for p in a.iter().chain(b.iter()) {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    if !(x1 > x0 && y1 > y0) {
        return 0.0;
    }
    let cw = (x1 - x0) / GRID as f64;
    let ch = (y1 - y0) / GRID as f64;
    let (mut inter, mut uni) = (0u64, 0u64);
    for gy in 0..GRID {
        let y = y0 + (gy as f64 + 0.5) * ch;
        for gx in 0..GRID {
            let x = x0 + (gx as f64 + 0.5) * cw;
            let ia = point_in_poly(x, y, a);
            let ib = point_in_poly(x, y, b);
            if ia && ib {
                inter += 1;
            }
            if ia || ib {
                uni += 1;
            }
        }
    }
    if uni == 0 {
        0.0
    } else {
        inter as f64 / uni as f64
    }
}

fn point_in_poly(x: f64, y: f64, poly: &[Pt]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (pi, pj) = (poly[i], poly[j]);
        if (pi.y > y) != (pj.y > y) {
            let xint = pi.x + (y - pi.y) * (pj.x - pi.x) / (pj.y - pi.y);
            if x < xint {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn resample(poly: &[Pt], samples: usize, what: &str) -> Result<Vec<Pt>, String> {
    if poly.len() < 2 {
        return Err(format!("{what}: polyline needs at least 2 points"));
    }
    let mut cum = Vec::with_capacity(poly.len());
    let mut total = 0.0;
    cum.push(0.0);
    for w in poly.windows(2) {
        total += w[0].dist(w[1]);
        cum.push(total);
    }
    if total <= 0.0 {
        return Err(format!("{what}: polyline has zero length"));
    }
    let mut out = Vec::with_capacity(samples);
    let mut seg = 0usize;
    for i in 0..samples {
        let target = total * i as f64 / (samples - 1) as f64;
        while seg + 2 < poly.len() && cum[seg + 1] < target {
            seg += 1;
        }
        let seg_len = cum[seg + 1] - cum[seg];
        let t = if seg_len > 0.0 {
            ((target - cum[seg]) / seg_len).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = poly[seg];
        let q = poly[seg + 1];
        out.push(Pt {
            x: p.x + (q.x - p.x) * t,
            y: p.y + (q.y - p.y) * t,
        });
    }
    Ok(out)
}

fn point_to_polyline(p: Pt, poly: &[Pt]) -> f64 {
    let mut best = f64::INFINITY;
    for w in poly.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = b.sub(a);
        let len2 = ab.dot(ab);
        let t = if len2 > 0.0 {
            (p.sub(a).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let proj = Pt {
            x: a.x + ab.x * t,
            y: a.y + ab.y * t,
        };
        best = best.min(p.dist(proj));
    }
    best
}

fn angle_deg(a: Pt, b: Pt, what: &str) -> Result<f64, String> {
    let (na, nb) = (a.norm(), b.norm());
    if na <= 0.0 || nb <= 0.0 {
        return Err(format!("{what}: zero-length orientation vector"));
    }
    let c = (a.dot(b) / (na * nb)).clamp(-1.0, 1.0);
    Ok(c.acos().to_degrees())
}

/// Symmetric contour quality between two sampled polylines. Direction is not
/// assumed: the lower-error alignment of forward/reversed candidate wins.
fn curve_quality(
    ref_poly: &[Pt],
    cand_poly: &[Pt],
    length: f64,
    what: &str,
) -> Result<(f64, f64), String> {
    let r = resample(ref_poly, CURVE_SAMPLES, what)?;
    let c = resample(cand_poly, CURVE_SAMPLES, what)?;
    let zero_credit = CURVES_ZERO_CREDIT_FRACTION * length;
    let eval = |cand: &[Pt]| -> (f64, f64) {
        let mut ds = Vec::with_capacity(CURVE_SAMPLES);
        for i in 0..CURVE_SAMPLES {
            let d1 = point_to_polyline(r[i], cand);
            let d2 = point_to_polyline(cand[i], ref_poly);
            ds.push(0.5 * (d1 + d2));
        }
        let mean_q = ds.iter().map(|d| quality(*d, zero_credit)).sum::<f64>() / ds.len() as f64;
        let mut sorted = ds.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let idx = ((sorted.len() - 1) as f64 * 0.95).round() as usize;
        (mean_q, sorted[idx])
    };
    let fwd = eval(&c);
    let mut rev = c.clone();
    rev.reverse();
    let back = eval(&rev);
    let (q, p95) = if back.0 > fwd.0 { back } else { fwd };
    Ok((q, p95))
}

// ---------------------------------------------------------------------------
// Input parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CoordUnit {
    Cm,
    Normalized,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ScaleMode {
    Calibrated,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MeasureUnit {
    Cm,
    Ratio,
}

#[derive(Clone, Debug)]
struct Measurement {
    value: f64,
    unit: MeasureUnit,
    uncertainty_cm: f64,
    required: bool,
}

#[derive(Clone, Debug)]
struct Feature {
    id: String,
    kind: String,
    points: Vec<Pt>,
    critical: bool,
    uncertain: bool,
    observed: bool,
    alternatives: Vec<(String, Vec<Pt>)>,
}

#[derive(Clone, Debug)]
struct Curve {
    name: String,
    points: Vec<Pt>,
    visible: bool,
    uncertain: bool,
}

#[derive(Clone, Debug)]
struct Closure {
    id: String,
    kind: String,
    side: String,
    functional: bool,
    endpoints: [Pt; 2],
    orientation: Pt,
    critical: bool,
    visible: bool,
    uncertain: bool,
}

#[derive(Clone, Debug, Default)]
struct Profile {
    sleeve: Vec<f64>,
    torso: Vec<f64>,
    gather_cuff: Option<f64>,
    gather_hem: Option<f64>,
}

#[derive(Clone, Debug)]
struct View {
    unit: CoordUnit,
    scale: ScaleMode,
    mirrored: bool,
    garment: Vec<Pt>,
    /// Reference-visible parts (name -> polygon); only populated when visible.
    parts: BTreeMap<String, Option<Vec<Pt>>>,
    measurements: BTreeMap<String, Measurement>,
    features: Vec<Feature>,
    curves: Vec<Curve>,
    closures: Vec<Closure>,
    profile: Profile,
}

fn req_str<'a>(obj: &'a Value, key: &str, what: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{what}.{key}: string expected"))
}

fn opt_bool(obj: &Value, key: &str, default: bool, what: &str) -> Result<bool, String> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("{what}.{key}: boolean expected")),
    }
}

fn parse_viewset(
    v: &Value,
    what: &str,
    require_reference_observed: bool,
) -> Result<BTreeMap<String, View>, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| format!("{what}: object expected"))?;
    let mut views = BTreeMap::new();
    for name in ["front", "back"] {
        if let Some(view) = obj.get("views").and_then(|vv| vv.get(name)) {
            views.insert(
                name.to_string(),
                parse_view(
                    view,
                    &format!("{what}.views.{name}"),
                    require_reference_observed,
                )?,
            );
        }
    }
    Ok(views)
}

fn parse_view(v: &Value, what: &str, require_reference_observed: bool) -> Result<View, String> {
    if !opt_bool(v, "aligned", false, what)? {
        return Err(format!("{what}: view must be pre-aligned (aligned: true)"));
    }
    let mirrored = v
        .get("mirrored")
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("{what}.mirrored: explicit boolean required"))?;
    let unit = match req_str(v, "unit", what)? {
        "cm" => CoordUnit::Cm,
        "normalized" => CoordUnit::Normalized,
        other => return Err(format!("{what}.unit: unsupported unit '{other}'")),
    };
    let scale = match req_str(
        v.get("scale")
            .ok_or_else(|| format!("{what}: missing scale"))?,
        "mode",
        &format!("{what}.scale"),
    )? {
        "calibrated" => ScaleMode::Calibrated,
        "unknown" => ScaleMode::Unknown,
        other => return Err(format!("{what}.scale.mode: unsupported mode '{other}'")),
    };
    if (unit == CoordUnit::Cm) != (scale == ScaleMode::Calibrated) {
        return Err(format!(
            "{what}: cm coordinates require calibrated scale and normalized coordinates require scale.mode=unknown"
        ));
    }

    let garment = parse_points(
        v.get("garment")
            .ok_or_else(|| format!("{what}: missing garment polygon"))?,
        &format!("{what}.garment"),
        3,
    )?;
    validate_polygon(&garment, &format!("{what}.garment"))?;

    let mut parts = BTreeMap::new();
    if let Some(p) = v.get("parts") {
        let po = p
            .as_object()
            .ok_or_else(|| format!("{what}.parts: object expected"))?;
        for (name, part) in po {
            let visible = opt_bool(part, "visible", true, &format!("{what}.parts.{name}"))?;
            if visible {
                let poly = match part.get("polygon") {
                    Some(pv) => {
                        let pts = parse_points(pv, &format!("{what}.parts.{name}.polygon"), 3)?;
                        validate_polygon(&pts, &format!("{what}.parts.{name}.polygon"))?;
                        Some(pts)
                    }
                    None => {
                        return Err(format!(
                            "{what}.parts.{name}: visible part requires a polygon"
                        ));
                    }
                };
                parts.insert(name.clone(), poly);
            } else {
                parts.insert(name.clone(), None);
            }
        }
    }

    let mut measurements = BTreeMap::new();
    if let Some(m) = v.get("measurements") {
        let mo = m
            .as_object()
            .ok_or_else(|| format!("{what}.measurements: object expected"))?;
        for (name, mval) in mo {
            let mw = format!("{what}.measurements.{name}");
            let unit = match req_str(mval, "unit", &mw)? {
                "cm" => MeasureUnit::Cm,
                "ratio_of_body_length" => MeasureUnit::Ratio,
                other => return Err(format!("{mw}.unit: unsupported unit '{other}'")),
            };
            if (unit == MeasureUnit::Cm) != (scale == ScaleMode::Calibrated) {
                return Err(format!(
                    "{mw}: cm measurements require calibrated scale; normalized views use ratio_of_body_length"
                ));
            }
            let value = finite_f64(
                mval.get("value")
                    .ok_or_else(|| format!("{mw}: missing value"))?,
                &format!("{mw}.value"),
            )?;
            if value <= 0.0 {
                return Err(format!("{mw}.value: must be positive"));
            }
            let uncertainty_cm = match mval.get("uncertainty_cm") {
                Some(u) => {
                    let f = finite_f64(u, &format!("{mw}.uncertainty_cm"))?;
                    if f < 0.0 {
                        return Err(format!("{mw}.uncertainty_cm: must be >= 0"));
                    }
                    f
                }
                None => 0.0,
            };
            let required = opt_bool(mval, "required", true, &mw)?;
            measurements.insert(
                name.clone(),
                Measurement {
                    value,
                    unit,
                    uncertainty_cm,
                    required,
                },
            );
        }
    }

    let mut features = Vec::new();
    if let Some(f) = v.get("features") {
        let fa = f
            .as_array()
            .ok_or_else(|| format!("{what}.features: array expected"))?;
        for (i, fv) in fa.iter().enumerate() {
            let fw = format!("{what}.features[{i}]");
            let id = req_str(fv, "id", &fw)?.to_string();
            let kind = req_str(fv, "kind", &fw)?.to_string();
            let points = parse_points(
                fv.get("points")
                    .ok_or_else(|| format!("{fw}: missing points"))?,
                &format!("{fw}.points"),
                1,
            )?;
            let critical = opt_bool(fv, "critical", false, &fw)?;
            let uncertain = opt_bool(fv, "uncertain", false, &fw)?;
            let observed = match fv.get("observed") {
                Some(Value::Bool(b)) => {
                    if require_reference_observed && !b {
                        return Err(format!(
                            "{fw}.observed: reference features must declare observed: true"
                        ));
                    }
                    *b
                }
                Some(_) => return Err(format!("{fw}.observed: boolean expected")),
                None => {
                    if require_reference_observed {
                        return Err(format!(
                            "{fw}.observed: reference features must explicitly declare observed: true"
                        ));
                    }
                    true
                }
            };
            let mut alternatives = Vec::new();
            if let Some(alts) = fv.get("alternatives") {
                let aa = alts
                    .as_array()
                    .ok_or_else(|| format!("{fw}.alternatives: array expected"))?;
                for (j, av) in aa.iter().enumerate() {
                    let aw = format!("{fw}.alternatives[{j}]");
                    let akind = req_str(av, "kind", &aw)?.to_string();
                    let apts = parse_points(
                        av.get("points")
                            .ok_or_else(|| format!("{aw}: missing points"))?,
                        &format!("{aw}.points"),
                        1,
                    )?;
                    alternatives.push((akind, apts));
                }
            }
            features.push(Feature {
                id,
                kind,
                points,
                critical,
                uncertain,
                observed,
                alternatives,
            });
        }
    }

    let mut curves = Vec::new();
    if let Some(c) = v.get("curves") {
        let ca = c
            .as_array()
            .ok_or_else(|| format!("{what}.curves: array expected"))?;
        for (i, cv) in ca.iter().enumerate() {
            let cw = format!("{what}.curves[{i}]");
            let name = req_str(cv, "name", &cw)?.to_string();
            let points = parse_points(
                cv.get("points")
                    .ok_or_else(|| format!("{cw}: missing points"))?,
                &format!("{cw}.points"),
                2,
            )?;
            let visible = opt_bool(cv, "visible", true, &cw)?;
            let uncertain = opt_bool(cv, "uncertain", false, &cw)?;
            curves.push(Curve {
                name,
                points,
                visible,
                uncertain,
            });
        }
    }

    let mut closures = Vec::new();
    if let Some(c) = v.get("closures") {
        let ca = c
            .as_array()
            .ok_or_else(|| format!("{what}.closures: array expected"))?;
        for (i, cv) in ca.iter().enumerate() {
            let cw = format!("{what}.closures[{i}]");
            let id = req_str(cv, "id", &cw)?.to_string();
            let kind = req_str(cv, "kind", &cw)?.to_string();
            let side = req_str(cv, "side", &cw)?.to_string();
            if !["left", "right", "centre"].contains(&side.as_str()) {
                return Err(format!("{cw}.side: expected left, right or centre"));
            }
            let functional = opt_bool(cv, "functional", true, &cw)?;
            let endpoints_v = cv
                .get("endpoints")
                .ok_or_else(|| format!("{cw}: missing endpoints"))?;
            let endpoints_a = endpoints_v
                .as_array()
                .ok_or_else(|| format!("{cw}.endpoints: 2 points expected"))?;
            if endpoints_a.len() != 2 {
                return Err(format!("{cw}.endpoints: exactly 2 points expected"));
            }
            let endpoints = [
                parse_point(&endpoints_a[0], &format!("{cw}.endpoints[0]"))?,
                parse_point(&endpoints_a[1], &format!("{cw}.endpoints[1]"))?,
            ];
            let orientation = parse_point(
                cv.get("orientation")
                    .ok_or_else(|| format!("{cw}: missing orientation"))?,
                &format!("{cw}.orientation"),
            )?;
            if orientation.norm() <= 0.0 {
                return Err(format!("{cw}.orientation: zero-length vector"));
            }
            let critical = opt_bool(cv, "critical", false, &cw)?;
            let visible = opt_bool(cv, "visible", true, &cw)?;
            let uncertain = opt_bool(cv, "uncertain", false, &cw)?;
            closures.push(Closure {
                id,
                kind,
                side,
                functional,
                endpoints,
                orientation,
                critical,
                visible,
                uncertain,
            });
        }
    }

    let mut profile = Profile::default();
    if let Some(p) = v.get("profile") {
        let po = p
            .as_object()
            .ok_or_else(|| format!("{what}.profile: object expected"))?;
        if let Some(s) = po.get("sleeve") {
            profile.sleeve = parse_vec(s, &format!("{what}.profile.sleeve"))?;
        }
        if let Some(t) = po.get("torso") {
            profile.torso = parse_vec(t, &format!("{what}.profile.torso"))?;
        }
        if let Some(g) = po.get("gather_cuff") {
            let f = finite_f64(g, &format!("{what}.profile.gather_cuff"))?;
            if f < 0.0 {
                return Err(format!("{what}.profile.gather_cuff: must be >= 0"));
            }
            profile.gather_cuff = Some(f);
        }
        if let Some(g) = po.get("gather_hem") {
            let f = finite_f64(g, &format!("{what}.profile.gather_hem"))?;
            if f < 0.0 {
                return Err(format!("{what}.profile.gather_hem: must be >= 0"));
            }
            profile.gather_hem = Some(f);
        }
    }

    Ok(View {
        unit,
        scale,
        mirrored,
        garment,
        parts,
        measurements,
        features,
        curves,
        closures,
        profile,
    })
}

fn validate_polygon(poly: &[Pt], what: &str) -> Result<(), String> {
    if poly.len() < 3 {
        return Err(format!("{what}: polygon needs at least 3 points"));
    }
    // Bounding box must have positive area and polygon must enclose something.
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for p in poly {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    if !(x1 > x0 && y1 > y0) {
        return Err(format!("{what}: degenerate polygon"));
    }
    Ok(())
}

fn presentation_of(v: &Value, what: &str) -> Result<String, String> {
    let p = req_str(v, "presentation", what)?;
    if !["sewn_flat", "worn", "schematic_proxy"].contains(&p) {
        return Err(format!(
            "{what}.presentation: unsupported presentation '{p}'"
        ));
    }
    Ok(p.to_string())
}

// ---------------------------------------------------------------------------
// Scoring
// ---------------------------------------------------------------------------

struct SilhouetteView {
    whole_iou: f64,
    parts: BTreeMap<String, f64>,
    score: f64,
}

fn silhouette_view(
    refv: &View,
    candv: &View,
    view: &str,
) -> Result<Option<SilhouetteView>, String> {
    let whole_iou = polygon_iou(&refv.garment, &candv.garment);
    let mut parts = BTreeMap::new();
    for (name, ref_poly) in &refv.parts {
        let Some(Some(rp)) = Some(ref_poly) else {
            continue;
        };
        let score = match candv.parts.get(name) {
            Some(Some(cp)) => polygon_iou(rp, cp),
            _ => 0.0,
        };
        parts.insert(name.clone(), score);
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let macro_parts = parts.values().sum::<f64>() / parts.len() as f64;
    let score = 0.5 * whole_iou + 0.5 * macro_parts;
    let _ = view;
    Ok(Some(SilhouetteView {
        whole_iou,
        parts,
        score,
    }))
}

struct CurveResult {
    name: String,
    view: String,
    quality: f64,
    p95: f64,
    matched: bool,
    uncertain: bool,
}

fn curve_results(
    refv: &View,
    candv: &View,
    view: &str,
    length: f64,
) -> Result<(Vec<CurveResult>, usize, usize), String> {
    let mut out = Vec::new();
    let mut required = 0usize;
    let mut observed = 0usize;
    for rc in &refv.curves {
        if !rc.visible {
            continue;
        }
        required += 1;
        if let Some(cc) = candv.curves.iter().find(|c| c.name == rc.name) {
            observed += 1;
            let what = format!("curves '{}' ({view})", rc.name);
            let (q, p95) = curve_quality(&rc.points, &cc.points, length, &what)?;
            out.push(CurveResult {
                name: rc.name.clone(),
                view: view.to_string(),
                quality: q,
                p95,
                matched: true,
                uncertain: rc.uncertain,
            });
        } else {
            out.push(CurveResult {
                name: rc.name.clone(),
                view: view.to_string(),
                quality: 0.0,
                p95: f64::INFINITY,
                matched: false,
                uncertain: rc.uncertain,
            });
        }
    }
    Ok((out, required, observed))
}

struct FeatureMatch {
    ref_index: usize,
    cand_index: usize,
}

/// An opening is critical when declared critical, or intrinsically when it is
/// a feature of kind `opening` or a functional closure. This does not rely on
/// an absent `critical` flag defaulting to false.
fn feature_critical(f: &Feature) -> bool {
    f.critical || f.kind == "opening"
}

fn closure_critical(c: &Closure) -> bool {
    c.critical || c.functional
}

fn feature_variants(f: &Feature) -> Vec<(&str, &[Pt])> {
    let mut v = vec![(f.kind.as_str(), f.points.as_slice())];
    for (k, p) in &f.alternatives {
        v.push((k.as_str(), p.as_slice()));
    }
    v
}

fn feature_distance(rf: &Feature, cf: &Feature) -> Option<f64> {
    let mut best: Option<f64> = None;
    for (kind, pts) in feature_variants(rf) {
        if kind != cf.kind || pts.len() != cf.points.len() {
            continue;
        }
        let max_d = pts
            .iter()
            .zip(cf.points.iter())
            .map(|(a, b)| a.dist(*b))
            .fold(0.0f64, f64::max);
        best = Some(match best {
            Some(b) => b.min(max_d),
            None => max_d,
        });
    }
    best
}

fn match_features(refv: &View, candv: &View, length: f64) -> Vec<FeatureMatch> {
    let tol = CONSTRUCTION_TOLERANCE_FRACTION * length;
    let mut pairs = Vec::new();
    for (ri, rf) in refv.features.iter().enumerate() {
        for (ci, cf) in candv.features.iter().enumerate() {
            if !cf.observed {
                continue;
            }
            if let Some(d) = feature_distance(rf, cf) {
                if d <= tol {
                    pairs.push((ri, ci));
                }
            }
        }
    }
    pairs.sort_by(|a, b| {
        let da =
            feature_distance(&refv.features[a.0], &candv.features[a.1]).unwrap_or(f64::INFINITY);
        let db =
            feature_distance(&refv.features[b.0], &candv.features[b.1]).unwrap_or(f64::INFINITY);
        da.partial_cmp(&db)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
            .then(a.1.cmp(&b.1))
    });
    let mut used_r = vec![false; refv.features.len()];
    let mut used_c = vec![false; candv.features.len()];
    let mut out = Vec::new();
    for (ri, ci) in pairs {
        if !used_r[ri] && !used_c[ci] {
            used_r[ri] = true;
            used_c[ci] = true;
            out.push(FeatureMatch {
                ref_index: ri,
                cand_index: ci,
            });
        }
    }
    out
}

fn f1(matched: usize, ref_count: usize, cand_count: usize) -> f64 {
    let p = if cand_count > 0 {
        matched as f64 / cand_count as f64
    } else {
        0.0
    };
    let r = if ref_count > 0 {
        matched as f64 / ref_count as f64
    } else {
        0.0
    };
    if p + r > 0.0 {
        2.0 * p * r / (p + r)
    } else {
        0.0
    }
}

struct ClosureMatch {
    ref_index: usize,
    cand_index: usize,
    endpoint_quality: f64,
    orientation_quality: f64,
}

/// Match closures by kind/side/functional and best endpoint alignment.
fn match_closures(refv: &View, candv: &View, length: f64) -> Result<Vec<ClosureMatch>, String> {
    let zero = CLOSURE_ENDPOINT_FRACTION * length;
    let mut pairs = Vec::new();
    for (ri, rc) in refv.closures.iter().enumerate() {
        if !rc.visible {
            continue;
        }
        for (ci, cc) in candv.closures.iter().enumerate() {
            if !cc.visible
                || rc.kind != cc.kind
                || rc.side != cc.side
                || rc.functional != cc.functional
            {
                continue;
            }
            let direct = [
                rc.endpoints[0].dist(cc.endpoints[0]),
                rc.endpoints[1].dist(cc.endpoints[1]),
            ];
            let swapped = [
                rc.endpoints[0].dist(cc.endpoints[1]),
                rc.endpoints[1].dist(cc.endpoints[0]),
            ];
            let (sum_d, sum_s) = (direct[0] + direct[1], swapped[0] + swapped[1]);
            let mean_d = 0.5 * sum_d.min(sum_s);
            if mean_d <= zero {
                pairs.push((mean_d, ri, ci, sum_s < sum_d));
            }
        }
    }
    pairs.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    let mut used_r = vec![false; refv.closures.len()];
    let mut used_c = vec![false; candv.closures.len()];
    let mut out = Vec::new();
    for (mean_d, ri, ci, flipped) in pairs {
        if used_r[ri] || used_c[ci] {
            continue;
        }
        used_r[ri] = true;
        used_c[ci] = true;
        let rc = &refv.closures[ri];
        let cc = &candv.closures[ci];
        let endpoint_quality = quality(mean_d, zero);
        // Mean of both endpoint samples and the orientation angle. Endpoint order
        // is normalized by matching the closest pair above.
        let (d0, d1) = if flipped {
            (
                rc.endpoints[0].dist(cc.endpoints[1]),
                rc.endpoints[1].dist(cc.endpoints[0]),
            )
        } else {
            (
                rc.endpoints[0].dist(cc.endpoints[0]),
                rc.endpoints[1].dist(cc.endpoints[1]),
            )
        };
        let ep = 0.5 * (quality(d0, zero) + quality(d1, zero));
        let cand_orient = if flipped {
            Pt {
                x: -cc.orientation.x,
                y: -cc.orientation.y,
            }
        } else {
            cc.orientation
        };
        let angle = angle_deg(rc.orientation, cand_orient, &format!("closure '{}'", rc.id))?;
        let orientation_quality = quality(angle, CLOSURE_ORIENTATION_ZERO_DEG);
        let _ = endpoint_quality;
        out.push(ClosureMatch {
            ref_index: ri,
            cand_index: ci,
            endpoint_quality: ep,
            orientation_quality,
        });
    }
    Ok(out)
}

fn normalize_profile(values: &[f64], what: &str) -> Result<Vec<f64>, String> {
    if values.is_empty() {
        return Err(format!("{what}: empty profile"));
    }
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(format!("{what}: profile values must be finite and >= 0"));
    }
    let max = values.iter().cloned().fold(0.0f64, f64::max);
    if max <= 0.0 {
        return Err(format!("{what}: profile has zero maximum"));
    }
    // Resample to PROFILE_SAMPLES uniformly and normalize to max = 1.
    let n = values.len();
    let mut out = Vec::with_capacity(PROFILE_SAMPLES);
    for i in 0..PROFILE_SAMPLES {
        let t = if PROFILE_SAMPLES > 1 {
            i as f64 / (PROFILE_SAMPLES - 1) as f64
        } else {
            0.0
        };
        let pos = t * (n - 1) as f64;
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(n - 1);
        let frac = pos - lo as f64;
        let v = values[lo] + (values[hi] - values[lo]) * frac;
        out.push(v / max);
    }
    Ok(out)
}

fn profile_quality(refv: &[f64], candv: &[f64], what: &str) -> Result<f64, String> {
    let r = normalize_profile(refv, &format!("{what} (reference)"))?;
    let c = normalize_profile(candv, &format!("{what} (candidate)"))?;
    let mut sum = 0.0;
    for (a, b) in r.iter().zip(c.iter()) {
        let e = if *a > 0.0 {
            (*b - *a).abs() / *a
        } else if *b == 0.0 {
            0.0
        } else {
            f64::INFINITY
        };
        sum += quality(e, VOLUME_WIDTH_ZERO_CREDIT);
    }
    Ok(sum / r.len() as f64)
}

fn grep_gate(gates: &[Value], name: &str) -> bool {
    gates.iter().any(|g| {
        g.get("name").and_then(Value::as_str) == Some(name)
            && g.get("pass").and_then(Value::as_bool) == Some(true)
    })
}

/// Evaluate a parsed JSON value. `Err` means the input itself is invalid
/// (wrong schema, unaligned or mismatched frames, unsupported units,
/// non-finite numbers). A valid input always yields a report whose `verdict`
/// is `pass`, `fail`, `insufficient_evidence` or `withheld`.
pub fn evaluate(input: &Value) -> Result<Value, String> {
    if input.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!("schema: expected '{SCHEMA}'"));
    }
    let case = input
        .get("case")
        .and_then(Value::as_str)
        .unwrap_or("unnamed")
        .to_string();
    let reference = input.get("reference").ok_or("missing reference")?;
    let candidate = input.get("candidate").ok_or("missing candidate")?;
    let ref_pres = presentation_of(reference, "reference")?;
    let cand_pres = presentation_of(candidate, "candidate")?;
    let presentation_matched = opt_bool(reference, "presentation_matched", false, "reference")?
        && opt_bool(candidate, "presentation_matched", false, "candidate")?;
    if ref_pres != cand_pres {
        return Err(format!(
            "presentation mismatch: reference '{ref_pres}' vs candidate '{cand_pres}'"
        ));
    }

    let ref_views = parse_viewset(reference, "reference", true)?;
    let cand_views = parse_viewset(candidate, "candidate", false)?;

    // Every view of one document must share the same unit and scale mode:
    // a cm front with a normalized back would need two different distance
    // units for curves, closures and construction tolerances, so mixing is
    // rejected instead of silently sharing one distance scale.
    for (side, views) in [("reference", &ref_views), ("candidate", &cand_views)] {
        let mut modes = views.values().map(|v| (v.unit, v.scale));
        if let Some(first) = modes.next() {
            if modes.any(|m| m != first) {
                return Err(format!(
                    "{side}: front and back views must share the same unit and scale mode; mixed cm/normalized views are not comparable"
                ));
            }
        }
    }

    // Frame compatibility: each view pair must share unit, scale mode and
    // mirroring; visibility is defined by the reference.
    for (name, rv) in &ref_views {
        let Some(cv) = cand_views.get(name) else {
            continue;
        };
        if rv.unit != cv.unit || rv.scale != cv.scale {
            return Err(format!(
                "{name}: reference and candidate must share units and scale mode"
            ));
        }
        if rv.mirrored != cv.mirrored {
            return Err(format!(
                "{name}: reference and candidate must share mirrored flag"
            ));
        }
    }
    for (name, rv) in &ref_views {
        if let Some(rf) = rv.features.iter().find(|f| !f.observed) {
            return Err(format!(
                "reference.views.{name}.features.{}: reference features must be observed; observed:false is only allowed on candidate features",
                rf.id
            ));
        }
    }

    let calibrated = ref_views
        .values()
        .next()
        .map(|v| v.scale == ScaleMode::Calibrated)
        .unwrap_or(false);
    let body_length_cm = match input.get("body_length_cm") {
        Some(v) => {
            let f = finite_f64(v, "body_length_cm")?;
            if f <= 0.0 {
                return Err("body_length_cm: must be positive".to_string());
            }
            Some(f)
        }
        None => None,
    };
    if calibrated && body_length_cm.is_none() {
        return Err("body_length_cm: required for calibrated views".to_string());
    }
    // Body-length unit for zero-credit distances is cm when calibrated, else
    // normalized units where 1.0 = one body length.
    let distance_length = if calibrated {
        body_length_cm.unwrap()
    } else {
        1.0
    };

    let mut notes: Vec<String> = Vec::new();
    let mut withheld_reason: Option<String> = None;
    if ref_pres == "schematic_proxy" {
        withheld_reason =
            Some("aligned flat schematic is a proxy: full score withheld".to_string());
    }
    if !presentation_matched {
        withheld_reason =
            Some("flat presentations are not comparable: full score withheld".to_string());
    }

    let mut missing_views = Vec::new();
    for name in ["front", "back"] {
        if !ref_views.contains_key(name) || !cand_views.contains_key(name) {
            missing_views.push(name.to_string());
        }
    }

    // ---- Silhouette --------------------------------------------------------
    let mut sil_front: Option<SilhouetteView> = None;
    let mut sil_back: Option<SilhouetteView> = None;
    if let (Some(rv), Some(cv)) = (ref_views.get("front"), cand_views.get("front")) {
        sil_front = silhouette_view(rv, cv, "front")?;
    }
    if let (Some(rv), Some(cv)) = (ref_views.get("back"), cand_views.get("back")) {
        sil_back = silhouette_view(rv, cv, "back")?;
    }

    // ---- Proportions -------------------------------------------------------
    let mut measurement_rows: Vec<Value> = Vec::new();
    let mut prop_scores: Vec<f64> = Vec::new();
    let mut prop_required = 0usize;
    let mut prop_observed = 0usize;
    let mut required_missing = false;
    let mut key_length_failures: Vec<Value> = Vec::new();
    let mut size_unverified = !calibrated;
    let mut seen_measurements: BTreeMap<String, bool> = BTreeMap::new();
    // Measurements are read in view order front, then back: the front view wins
    // when both views declare the same measurement name.
    for view_name in ["front", "back"] {
        let Some(rv) = ref_views.get(view_name) else {
            continue;
        };
        let Some(cv) = cand_views.get(view_name) else {
            continue;
        };
        for (mname, rm) in &rv.measurements {
            if !rm.required || seen_measurements.contains_key(mname) {
                continue;
            }
            seen_measurements.insert(mname.clone(), true);
            prop_required += 1;
            let cand_m = cv.measurements.get(mname);
            let what = format!("measurements.{mname}");
            let (quality_value, row) = match cand_m {
                None => {
                    if rm.required {
                        required_missing = true;
                    }
                    (
                        0.0,
                        json!({
                            "name": mname,
                            "view": view_name,
                            "reference": rm.value,
                            "unit": if rm.unit == MeasureUnit::Cm { "cm" } else { "ratio_of_body_length" },
                            "candidate": Value::Null,
                            "error_rel": Value::Null,
                            "quality": 0.0,
                            "present": false,
                            "within_key_tolerance": Value::Null,
                        }),
                    )
                }
                Some(cm) => {
                    if cm.unit != rm.unit {
                        return Err(format!(
                            "{what}: reference and candidate measurement units differ"
                        ));
                    }
                    prop_observed += 1;
                    let e = (cm.value - rm.value).abs() / rm.value;
                    let q = quality(e, PROPORTIONS_ZERO_CREDIT);
                    if calibrated && rm.unit == MeasureUnit::Cm {
                        let tol =
                            (KEY_LENGTH_ABS_CM).max(KEY_LENGTH_REL * rm.value) + rm.uncertainty_cm;
                        let within = (cm.value - rm.value).abs() <= tol;
                        if !within {
                            key_length_failures.push(json!({
                                "name": mname,
                                "view": view_name,
                                "reference_cm": rm.value,
                                "candidate_cm": cm.value,
                                "tolerance_cm": tol,
                            }));
                        }
                        (
                            q,
                            json!({
                                "name": mname,
                                "view": view_name,
                                "reference": rm.value,
                                "candidate": cm.value,
                                "unit": "cm",
                                "error_rel": e,
                                "quality": q,
                                "present": true,
                                "tolerance_cm": tol,
                                "within_key_tolerance": within,
                            }),
                        )
                    } else {
                        if !calibrated {
                            size_unverified = true;
                        }
                        (
                            q,
                            json!({
                                "name": mname,
                                "view": view_name,
                                "reference": rm.value,
                                "candidate": cm.value,
                                "unit": "ratio_of_body_length",
                                "error_rel": e,
                                "quality": q,
                                "present": true,
                                "within_key_tolerance": Value::Null,
                            }),
                        )
                    }
                }
            };
            prop_scores.push(quality_value);
            measurement_rows.push(row);
        }
    }
    let proportions_score = if prop_scores.is_empty() {
        None
    } else {
        Some(prop_scores.iter().sum::<f64>() / prop_scores.len() as f64)
    };

    // ---- Construction ------------------------------------------------------
    let mut feature_rows: Vec<Value> = Vec::new();
    let mut missing_critical: Vec<String> = Vec::new();
    let mut invented_critical: Vec<String> = Vec::new();
    let mut construction_score: Option<f64> = None;
    let mut construction_lower: Option<f64> = None;
    let mut construction_ref_total = 0usize;
    let mut construction_cand_total = 0usize;
    let mut construction_matched = 0usize;
    // Aggregate features across views: features are per-view observations.
    let mut feature_views: Vec<(String, &View, &View)> = Vec::new();
    for view_name in ["front", "back"] {
        if let (Some(rv), Some(cv)) = (ref_views.get(view_name), cand_views.get(view_name)) {
            feature_views.push((view_name.to_string(), rv, cv));
        }
    }
    let mut per_view_feature_scores: Vec<f64> = Vec::new();
    let mut per_view_feature_lowers: Vec<f64> = Vec::new();
    let mut feature_required = 0usize;
    let mut feature_observed = 0usize;
    for (view_name, rv, cv) in &feature_views {
        if rv.features.is_empty() {
            continue;
        }
        let matches = match_features(rv, cv, distance_length);
        let ref_n = rv.features.len();
        let cand_obs = cv.features.iter().filter(|f| f.observed).count();
        let matched = matches.len();
        let f = f1(matched, ref_n, cand_obs);
        per_view_feature_scores.push(f);
        let matched_lower = matches
            .iter()
            .filter(|m| {
                let rf = &rv.features[m.ref_index];
                let cf = &cv.features[m.cand_index];
                !rf.uncertain && !cf.uncertain
            })
            .count();
        per_view_feature_lowers.push(f1(matched_lower, ref_n, cand_obs));
        construction_ref_total += ref_n;
        construction_cand_total += cand_obs;
        construction_matched += matched;
        feature_required += ref_n;
        feature_observed += matched;
        for (ri, rf) in rv.features.iter().enumerate() {
            let matched_here = matches.iter().any(|m| m.ref_index == ri);
            if !matched_here && feature_critical(rf) {
                missing_critical.push(format!("{view_name}:{}", rf.id));
            }
            feature_rows.push(json!({
                "view": view_name,
                "id": rf.id,
                "kind": rf.kind,
                "matched": matched_here,
                "critical": feature_critical(rf),
                "uncertain": rf.uncertain,
            }));
        }
        for (ci, cf) in cv.features.iter().enumerate() {
            if !cf.observed {
                continue;
            }
            let matched_here = matches.iter().any(|m| m.cand_index == ci);
            if !matched_here && feature_critical(cf) {
                invented_critical.push(format!("{view_name}:{}", cf.id));
            }
        }
    }
    if !per_view_feature_scores.is_empty() {
        construction_score = Some(
            per_view_feature_scores.iter().sum::<f64>() / per_view_feature_scores.len() as f64,
        );
        construction_lower = Some(
            per_view_feature_lowers.iter().sum::<f64>() / per_view_feature_lowers.len() as f64,
        );
    }
    let construction_f1 = f1(
        construction_matched,
        construction_ref_total,
        construction_cand_total,
    );

    // ---- Curves ------------------------------------------------------------
    let mut all_curves: Vec<CurveResult> = Vec::new();
    let mut curve_required = 0usize;
    let mut curve_observed = 0usize;
    for (view_name, rv, cv) in &feature_views {
        let (mut res, req, obs) = curve_results(rv, cv, view_name, distance_length)?;
        curve_required += req;
        curve_observed += obs;
        all_curves.append(&mut res);
    }
    let curve_score = if curve_required == 0 {
        None
    } else {
        Some(all_curves.iter().map(|c| c.quality).sum::<f64>() / curve_required as f64)
    };
    let curve_lower = if curve_required == 0 {
        None
    } else {
        Some(
            all_curves
                .iter()
                .filter(|c| !c.uncertain)
                .map(|c| c.quality)
                .sum::<f64>()
                / curve_required as f64,
        )
    };

    // ---- Closures ----------------------------------------------------------
    let mut closure_rows: Vec<Value> = Vec::new();
    let mut closure_required = 0usize;
    let mut closure_observed = 0usize;
    let mut closure_cand_obs = 0usize;
    let mut closure_matched = 0usize;
    let mut closure_agreements: Vec<f64> = Vec::new();
    let mut closure_missing_critical: Vec<String> = Vec::new();
    let mut closure_invented_critical: Vec<String> = Vec::new();
    let mut closure_matched_lower = 0usize;
    let mut closure_uncertain = false;
    for (view_name, rv, cv) in &feature_views {
        let matches = match_closures(rv, cv, distance_length)?;
        let ref_visible: Vec<&Closure> = rv.closures.iter().filter(|c| c.visible).collect();
        let cand_visible: Vec<&Closure> = cv.closures.iter().filter(|c| c.visible).collect();
        closure_required += ref_visible.len();
        closure_observed += matches.len();
        closure_cand_obs += cand_visible.len();
        closure_matched += matches.len();
        for m in &matches {
            let agreement = 0.5 * m.endpoint_quality + 0.5 * m.orientation_quality;
            closure_agreements.push(agreement);
            let rc = &rv.closures[m.ref_index];
            let cc = &cv.closures[m.cand_index];
            if !rc.uncertain && !cc.uncertain {
                closure_matched_lower += 1;
            }
            closure_uncertain |= rc.uncertain;
            closure_rows.push(json!({
                "view": view_name,
                "id": rc.id,
                "candidate_id": cc.id,
                "matched": true,
                "endpoint_quality": m.endpoint_quality,
                "orientation_quality": m.orientation_quality,
                "functional": rc.functional,
                "critical": closure_critical(rc),
            }));
        }
        for (ri, rc) in rv.closures.iter().enumerate() {
            if !rc.visible {
                continue;
            }
            if rc.uncertain {
                closure_uncertain = true;
            }
            let matched_here = matches.iter().any(|m| m.ref_index == ri);
            if !matched_here {
                if closure_critical(rc) {
                    closure_missing_critical.push(format!("{view_name}:{}", rc.id));
                }
                closure_rows.push(json!({
                    "view": view_name,
                    "id": rc.id,
                    "matched": false,
                    "functional": rc.functional,
                    "critical": closure_critical(rc),
                }));
            }
        }
        for (ci, cc) in cv.closures.iter().enumerate() {
            if !cc.visible {
                continue;
            }
            let matched_here = matches.iter().any(|m| m.cand_index == ci);
            if !matched_here && closure_critical(cc) {
                closure_invented_critical.push(format!("{view_name}:{}", cc.id));
            }
        }
    }
    let closure_f1 = f1(closure_matched, closure_required, closure_cand_obs);
    let closure_agreement = if closure_agreements.is_empty() {
        0.0
    } else {
        closure_agreements.iter().sum::<f64>() / closure_agreements.len() as f64
    };
    let closure_score = if closure_required == 0 && closure_cand_obs == 0 {
        None
    } else if closure_required == 0 {
        // Extra closures without any reference observation: not a group.
        None
    } else {
        Some(0.5 * closure_f1 + 0.5 * closure_agreement)
    };
    let closure_lower = closure_score.map(|_| {
        let f1_lower = f1(closure_matched_lower, closure_required, closure_cand_obs);
        let mut ag: Vec<f64> = closure_agreements.clone();
        if closure_uncertain {
            ag.clear();
        }
        let agreement_lower = if ag.is_empty() {
            0.0
        } else {
            ag.iter().sum::<f64>() / ag.len() as f64
        };
        0.5 * f1_lower + 0.5 * agreement_lower
    });

    // ---- Volume ------------------------------------------------------------
    let mut volume_components: Vec<(&'static str, f64)> = Vec::new();
    let mut volume_candidate_missing = Vec::new();
    for (view_name, rv, cv) in &feature_views {
        if !rv.profile.sleeve.is_empty() {
            let what = format!("{view_name}.profile.sleeve");
            if !cv.profile.sleeve.is_empty() {
                let q = profile_quality(&rv.profile.sleeve, &cv.profile.sleeve, &what)?;
                volume_components.push(("sleeve", q));
            } else {
                volume_components.push(("sleeve", 0.0));
                volume_candidate_missing.push(format!("{view_name}.profile.sleeve"));
            }
        }
        if !rv.profile.torso.is_empty() {
            let what = format!("{view_name}.profile.torso");
            if !cv.profile.torso.is_empty() {
                let q = profile_quality(&rv.profile.torso, &cv.profile.torso, &what)?;
                volume_components.push(("torso", q));
            } else {
                volume_components.push(("torso", 0.0));
                volume_candidate_missing.push(format!("{view_name}.profile.torso"));
            }
        }
        for (label, r_g, c_g) in [
            (
                "gather_cuff",
                rv.profile.gather_cuff,
                cv.profile.gather_cuff,
            ),
            ("gather_hem", rv.profile.gather_hem, cv.profile.gather_hem),
        ] {
            if let Some(r) = r_g {
                if !r.is_finite() || r < 0.0 {
                    return Err(format!(
                        "{view_name}.profile.{label}: invalid reference gather ratio"
                    ));
                }
                match c_g {
                    Some(c) => {
                        if !c.is_finite() || c < 0.0 {
                            return Err(format!(
                                "{view_name}.profile.{label}: invalid candidate gather ratio"
                            ));
                        }
                        let e = if r > 0.0 {
                            (c - r).abs() / r
                        } else if c == 0.0 {
                            0.0
                        } else {
                            f64::INFINITY
                        };
                        volume_components.push((label, quality(e, GATHER_ZERO_CREDIT)));
                    }
                    None => {
                        volume_components.push((label, 0.0));
                        volume_candidate_missing.push(format!("{view_name}.profile.{label}"));
                    }
                }
            }
        }
    }
    let volume_score = if volume_components.is_empty() {
        None
    } else {
        Some(
            volume_components.iter().map(|(_, q)| *q).sum::<f64>() / volume_components.len() as f64,
        )
    };

    // ---- Observation coverage ---------------------------------------------
    // Required observations: required measurements, visible curves, reference
    // features, visible closures. Observed: provided or matched.
    let total_required = prop_required + curve_required + feature_required + closure_required;
    let total_observed = prop_observed + curve_observed + feature_observed + closure_observed;
    let coverage_ratio = if total_required > 0 {
        total_observed as f64 / total_required as f64
    } else {
        0.0
    };

    // ---- Group presence & total -------------------------------------------
    let silhouette_score = match (&sil_front, &sil_back) {
        (Some(f), Some(b)) => Some(0.5 * (f.score + b.score)),
        _ => None,
    };
    let groups = [
        silhouette_score,
        proportions_score,
        construction_score,
        curve_score,
        closure_score,
        volume_score,
    ];
    let group_names = [
        "silhouette",
        "proportions",
        "construction",
        "curves",
        "closures",
        "volume",
    ];
    let group_weights = [
        WEIGHT_SILHOUETTE,
        WEIGHT_PROPORTIONS,
        WEIGHT_CONSTRUCTION,
        WEIGHT_CURVES,
        WEIGHT_CLOSURES,
        WEIGHT_VOLUME,
    ];
    let missing_groups: Vec<&str> = group_names
        .iter()
        .zip(groups.iter())
        .filter(|(_, g)| g.is_none())
        .map(|(n, _)| *n)
        .collect();
    let all_groups_present = missing_groups.is_empty();

    let score = if all_groups_present {
        let vals = [
            silhouette_score.unwrap(),
            proportions_score.unwrap(),
            construction_score.unwrap(),
            curve_score.unwrap(),
            closure_score.unwrap(),
            volume_score.unwrap(),
        ];
        Some(total_score(&vals))
    } else {
        None
    };

    // Lower bound with visibly uncertain construction/annotation observations
    // treated as unmatched/absent (conservative range).
    let score_lower = match (score, all_groups_present) {
        (Some(_), true) => {
            let i = silhouette_score.unwrap();
            let p = proportions_score.unwrap();
            let c = construction_lower.unwrap_or(0.0);
            let k = curve_lower.unwrap_or(0.0);
            let z = closure_lower.unwrap_or(0.0);
            let v = volume_score.unwrap();
            Some(total_score(&[i, p, c, k, z, v]))
        }
        _ => None,
    };
    let uncertain_items: Vec<String> = {
        let mut u = Vec::new();
        for (view_name, rv, _cv) in &feature_views {
            for f in &rv.features {
                if f.uncertain {
                    u.push(format!("{view_name}:feature:{}", f.id));
                }
            }
            for c in &rv.curves {
                if c.visible && c.uncertain {
                    u.push(format!("{view_name}:curve:{}", c.name));
                }
            }
        }
        u
    };
    let construction_has_uncertain = feature_views
        .iter()
        .any(|(_, rv, _)| rv.features.iter().any(|f| f.uncertain || !f.observed));
    let _ = construction_has_uncertain;

    // ---- Gates -------------------------------------------------------------
    let mut gates: Vec<Value> = Vec::new();
    let mut gate = |name: &str, pass: bool, detail: Value| {
        gates.push(json!({"name": name, "pass": pass, "detail": detail}));
    };

    let views_ok = missing_views.is_empty() && !ref_views.is_empty() && !cand_views.is_empty();
    gate(
        "both_views_present",
        views_ok,
        json!({"missing": missing_views, "reference_views": ref_views.keys().collect::<Vec<_>>(), "candidate_views": cand_views.keys().collect::<Vec<_>>()}),
    );
    gate(
        "all_six_groups_present",
        all_groups_present,
        json!({"missing_groups": missing_groups}),
    );
    gate(
        "coverage_at_least_80_percent",
        total_required > 0 && coverage_ratio >= MIN_COVERAGE,
        json!({"required": total_required, "observed": total_observed, "ratio": coverage_ratio, "minimum": MIN_COVERAGE}),
    );
    let score_gate_pass = score.map(strictly_above_pass_threshold).unwrap_or(false);
    gate(
        "score_strictly_above_90",
        score_gate_pass,
        json!({"score": score, "threshold": PASS_STRICTLY_ABOVE, "strict": true}),
    );
    let every_group_pass = all_groups_present
        && groups
            .iter()
            .all(|g| g.map(|g| g >= MIN_GROUP).unwrap_or(false));
    gate(
        "every_group_at_least_0_80",
        every_group_pass,
        json!({"minimum": MIN_GROUP}),
    );
    let sil_pass = sil_front
        .as_ref()
        .map(|f| f.score >= MIN_VIEW_SILHOUETTE)
        .unwrap_or(false)
        && sil_back
            .as_ref()
            .map(|b| b.score >= MIN_VIEW_SILHOUETTE)
            .unwrap_or(false);
    gate(
        "front_and_back_silhouette_at_least_0_85",
        sil_pass,
        json!({"front": sil_front.as_ref().map(|s| s.score), "back": sil_back.as_ref().map(|s| s.score), "minimum": MIN_VIEW_SILHOUETTE}),
    );
    let mut critical_issues: Vec<Value> = Vec::new();
    for m in &missing_critical {
        critical_issues.push(json!({"kind": "missing_reference_critical_opening", "id": m}));
    }
    for m in &invented_critical {
        critical_issues.push(json!({"kind": "invented_candidate_critical_opening", "id": m}));
    }
    for m in &closure_missing_critical {
        critical_issues.push(json!({"kind": "missing_reference_critical_closure", "id": m}));
    }
    for m in &closure_invented_critical {
        critical_issues.push(json!({"kind": "invented_candidate_critical_closure", "id": m}));
    }
    gate(
        "no_missing_or_invented_critical_opening",
        critical_issues.is_empty(),
        json!({"issues": critical_issues}),
    );
    gate(
        "no_missing_required_measurement",
        !required_missing && prop_required > 0,
        json!({"required": prop_required, "missing": required_missing}),
    );
    gate(
        "key_lengths_within_tolerance",
        if calibrated {
            key_length_failures.is_empty() && prop_required > 0
        } else {
            true
        },
        json!({
            "calibrated": calibrated,
            "size_unverified": size_unverified,
            "failures": key_length_failures,
            "rule": "abs error <= max(1 cm, 3% of reference) + declared reference uncertainty",
        }),
    );
    gate(
        "confirmed_above_90_with_uncertainty",
        score_lower
            .map(strictly_above_pass_threshold)
            .unwrap_or(false),
        json!({"score_lower": score_lower, "score_nominal": score, "uncertain": uncertain_items}),
    );

    // ---- Physical constraints (separate from resemblance) ------------------
    // A visible functional zip requires the adjustable closure states check;
    // the check is optional only when the reference declares no functional zip.
    let functional_zip_in_reference = ref_views.values().any(|v| {
        v.closures
            .iter()
            .any(|c| c.visible && c.functional && c.kind == "zip")
    });
    let mut required_physical: Vec<&str> = PHYSICAL_REQUIRED.to_vec();
    if functional_zip_in_reference {
        required_physical.push("zip_states_tested");
    }
    let optional_physical: Vec<&str> = PHYSICAL_OPTIONAL
        .iter()
        .copied()
        .filter(|k| !required_physical.contains(k))
        .collect();
    let mut physical_failed: Vec<String> = Vec::new();
    let mut physical_missing: Vec<String> = Vec::new();
    let physical = input.get("physical").and_then(Value::as_object);
    match physical {
        None => {
            for k in &required_physical {
                physical_missing.push((*k).to_string());
            }
        }
        Some(pobj) => {
            for k in &required_physical {
                match pobj.get(*k) {
                    Some(Value::Bool(true)) => {}
                    Some(Value::Bool(false)) => physical_failed.push((*k).to_string()),
                    Some(_) => return Err(format!("physical.{k}: boolean expected")),
                    None => physical_missing.push((*k).to_string()),
                }
            }
            for k in &optional_physical {
                match pobj.get(*k) {
                    None => {}
                    Some(Value::Bool(true)) => {}
                    Some(Value::Bool(false)) => physical_failed.push((*k).to_string()),
                    Some(_) => return Err(format!("physical.{k}: boolean expected")),
                }
            }
        }
    }
    let physical_pass = physical_failed.is_empty() && physical_missing.is_empty();
    gate(
        "physical_constraints_valid",
        physical_pass,
        json!({
            "pass": physical_pass,
            "failed": physical_failed,
            "missing": physical_missing,
            "required": required_physical,
            "zip_states_tested_required": functional_zip_in_reference,
        }),
    );

    // ---- Verdict -----------------------------------------------------------
    let unresolved_uncertain = score_lower.map(|l| l != score.unwrap()).unwrap_or(false);
    let verdict = if withheld_reason.is_some() {
        "withheld"
    } else if !views_ok
        || !all_groups_present
        || !(total_required > 0 && coverage_ratio >= MIN_COVERAGE)
    {
        "insufficient_evidence"
    } else if gates
        .iter()
        .all(|g| g.get("pass").and_then(Value::as_bool) == Some(true))
    {
        "pass"
    } else {
        "fail"
    };
    // Suppress the normalized score when evidence is structurally incomplete.
    let reported_score = if verdict == "insufficient_evidence" || verdict == "withheld" {
        None
    } else {
        score
    };
    let reported_lower = if verdict == "insufficient_evidence" || verdict == "withheld" {
        None
    } else {
        score_lower
    };
    let _ = (reported_lower, unresolved_uncertain, grep_gate);

    let label = if !calibrated {
        Some("proportions only")
    } else {
        None
    };
    if label.is_some() {
        notes.push(
            "scale absent: size unverified; measurements are ratios to body length".to_string(),
        );
    }
    if calibrated && ref_pres == "worn" {
        notes.push("worn comparison requires fold and occlusion masking on both views".to_string());
    }
    if let Some(w) = &withheld_reason {
        notes.push(w.clone());
    }

    let groups_json = {
        let mut m = Map::new();
        for ((name, val), weight) in group_names
            .iter()
            .zip(groups.iter())
            .zip(group_weights.iter())
        {
            m.insert(
                (*name).to_string(),
                json!({"score": val, "weight": weight, "weighted": val.map(|v| v * weight)}),
            );
        }
        Value::Object(m)
    };

    let silhouette_json = json!({
        "front": sil_front.as_ref().map(|s| json!({"whole_iou": s.whole_iou, "parts": s.parts, "score": s.score})),
        "back": sil_back.as_ref().map(|s| json!({"whole_iou": s.whole_iou, "parts": s.parts, "score": s.score})),
    });
    let curves_json: Vec<Value> = all_curves
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "view": c.view,
                "quality": c.quality,
                "p95_deviation": if c.p95.is_finite() { json!(c.p95) } else { Value::Null },
                "matched": c.matched,
                "uncertain": c.uncertain,
                "zero_credit": CURVES_ZERO_CREDIT_FRACTION * distance_length,
            })
        })
        .collect();
    let volume_json: Vec<Value> = volume_components
        .iter()
        .map(|(name, q)| json!({"component": name, "quality": q}))
        .collect();

    let report = json!({
        "schema": RESULT_SCHEMA,
        "case": case,
        "verdict": verdict,
        "passed": verdict == "pass",
        "score": reported_score,
        "score_lower": reported_lower,
        "score_upper": reported_score,
        "label": label,
        "calibrated": calibrated,
        "size_unverified": size_unverified,
        "groups": groups_json,
        "gates": gates,
        "silhouette": silhouette_json,
        "measurements": measurement_rows,
        "construction": {
            "score": construction_score,
            "f1": construction_f1,
            "matched": construction_matched,
            "reference_count": construction_ref_total,
            "candidate_count": construction_cand_total,
            "missing_critical": missing_critical,
            "invented_critical": invented_critical,
            "features": feature_rows,
        },
        "curves": curves_json,
        "closures": {
            "score": closure_score,
            "f1": closure_f1,
            "agreement": closure_agreement,
            "matched": closure_matched,
            "reference_count": closure_required,
            "candidate_count": closure_cand_obs,
            "missing_critical": closure_missing_critical,
            "invented_critical": closure_invented_critical,
            "matches": closure_rows,
        },
        "volume": {
            "score": volume_score,
            "components": volume_json,
            "candidate_missing": volume_candidate_missing,
        },
        "coverage": {
            "required": total_required,
            "observed": total_observed,
            "ratio": coverage_ratio,
            "minimum": MIN_COVERAGE,
            "missing_views": missing_views,
            "missing_groups": missing_groups,
            "uncertain_observations": uncertain_items,
        },
        "physical": {
            "pass": physical_pass,
            "failed": physical_failed,
            "missing": physical_missing,
            "weights_resemblance": 0.0,
        },
        "presentation": {"reference": ref_pres, "candidate": cand_pres, "comparable": presentation_matched},
        "notes": notes,
        "method": {
            "version": "photo-fidelity-v1",
            "deterministic": true,
            "constants": {
                "proportions_zero_credit": PROPORTIONS_ZERO_CREDIT,
                "curves_zero_credit_fraction": CURVES_ZERO_CREDIT_FRACTION,
                "closure_endpoint_fraction": CLOSURE_ENDPOINT_FRACTION,
                "closure_orientation_zero_deg": CLOSURE_ORIENTATION_ZERO_DEG,
                "construction_tolerance_fraction": CONSTRUCTION_TOLERANCE_FRACTION,
                "volume_width_zero_credit": VOLUME_WIDTH_ZERO_CREDIT,
                "gather_zero_credit": GATHER_ZERO_CREDIT,
                "min_group": MIN_GROUP,
                "min_view_silhouette": MIN_VIEW_SILHOUETTE,
                "min_coverage": MIN_COVERAGE,
                "pass_strictly_above": PASS_STRICTLY_ABOVE,
            },
        },
    });
    Ok(report)
}

/// Parse JSON text then evaluate. Parse/schema/geometry errors are `Err`.
pub fn evaluate_json(text: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    evaluate(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(unit: &str, scale: &str, k: f64) -> Value {
        let p = |pts: &[(f64, f64)]| -> Value {
            Value::Array(pts.iter().map(|(x, y)| json!([x / k, y / k])).collect())
        };
        let m = |v: f64, u: &str| -> Value {
            if u == "cm" {
                json!({"value": v, "unit": "cm", "uncertainty_cm": 0.2, "required": true})
            } else {
                json!({"value": v / k, "unit": "ratio_of_body_length", "required": true})
            }
        };
        let swing = |pts: &[(f64, f64)]| -> Value {
            Value::Array(pts.iter().map(|(x, y)| json!([x / k, y / k])).collect())
        };
        let fkind = unit;
        let _ = fkind;
        json!({
            "aligned": true,
            "mirrored": false,
            "unit": unit,
            "scale": {"mode": scale},
            "garment": p(&[(0.0, 0.0), (40.0, 0.0), (40.0, 60.0), (0.0, 60.0)]),
            "parts": {
                "torso": {"visible": true, "polygon": p(&[(5.0, 0.0), (35.0, 0.0), (35.0, 40.0), (5.0, 40.0)])},
                "sleeves": {"visible": true, "polygon": p(&[(0.0, 5.0), (40.0, 5.0), (40.0, 20.0), (0.0, 20.0)])},
                "hood": {"visible": true, "polygon": p(&[(10.0, 0.0), (30.0, 0.0), (30.0, 10.0), (10.0, 10.0)])}
            },
            "measurements": {
                "body_length": m(65.0, if unit == "cm" { "cm" } else { "r" }),
                "chest_width": m(48.0, if unit == "cm" { "cm" } else { "r" }),
                "sleeve_reach": m(55.0, if unit == "cm" { "cm" } else { "r" }),
                "cuff_width": m(12.0, if unit == "cm" { "cm" } else { "r" })
            },
            "features": [
                {"id": "raglan_fl", "kind": "raglan", "observed": true, "points": swing(&[(8.0, 5.0), (30.0, 25.0)])},
                {"id": "yoke", "kind": "panel_join", "observed": true, "points": swing(&[(5.0, 15.0), (35.0, 15.0)])}
            ],
            "curves": [
                {"name": "neckline", "points": p(&[(10.0, 5.0), (20.0, 8.0), (30.0, 5.0)]), "visible": true},
                {"name": "armhole", "points": p(&[(5.0, 15.0), (8.0, 25.0), (5.0, 35.0)]), "visible": true}
            ],
            "closures": [
                {"id": "centre_zip", "kind": "zip", "side": "centre", "functional": true,
                 "endpoints": [[20.0 / k, 0.0], [20.0 / k, 60.0 / k]], "orientation": [0.0, 1.0],
                 "critical": true, "visible": true}
            ],
            "profile": {
                "sleeve": [10.0, 12.0, 14.0, 12.0, 10.0],
                "torso": [40.0, 38.0, 36.0, 30.0, 28.0],
                "gather_cuff": 0.35,
                "gather_hem": 0.25
            }
        })
    }

    fn physical() -> Value {
        let mut m = Map::new();
        for k in PHYSICAL_REQUIRED {
            m.insert((*k).to_string(), Value::Bool(true));
        }
        m.insert("zip_states_tested".to_string(), Value::Bool(true));
        Value::Object(m)
    }

    fn document() -> Value {
        let f = view("cm", "calibrated", 1.0);
        let b = view("cm", "calibrated", 1.0);
        json!({
            "schema": SCHEMA,
            "case": "test-jacket",
            "body_length_cm": 65.0,
            "reference": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "candidate": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "physical": physical(),
        })
    }

    fn run(doc: &Value) -> Value {
        evaluate(doc).expect("valid document")
    }

    fn gate(report: &Value, name: &str) -> bool {
        report["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("gate {name} missing"))["pass"]
            .as_bool()
            .unwrap()
    }

    #[test]
    fn identical_reference_scores_100_and_passes() {
        let r = run(&document());
        assert_eq!(r["verdict"], "pass");
        assert_eq!(r["passed"], true);
        assert_eq!(r["score"].as_f64().unwrap(), 100.0);
        assert_eq!(r["score_lower"].as_f64().unwrap(), 100.0);
        assert_eq!(r["physical"]["pass"], true);
        assert!(
            r["gates"]
                .as_array()
                .unwrap()
                .iter()
                .all(|g| g["pass"] == true)
        );
        // front and back are compared independently and equally
        assert_eq!(r["silhouette"]["front"]["score"].as_f64().unwrap(), 1.0);
        assert_eq!(r["silhouette"]["back"]["score"].as_f64().unwrap(), 1.0);
    }

    #[test]
    fn missing_view_withholds_score() {
        let mut doc = document();
        doc["candidate"]["views"]
            .as_object_mut()
            .unwrap()
            .remove("back");
        let r = run(&doc);
        assert_eq!(r["verdict"], "insufficient_evidence");
        assert_eq!(r["passed"], false);
        assert!(r["score"].is_null());
        assert!(!gate(&r, "both_views_present"));
    }

    #[test]
    fn missing_group_is_insufficient_not_pass() {
        let mut doc = document();
        for side in ["reference", "candidate"] {
            for v in ["front", "back"] {
                doc[side]["views"][v]
                    .as_object_mut()
                    .unwrap()
                    .remove("curves");
            }
        }
        let r = run(&doc);
        assert_eq!(r["verdict"], "insufficient_evidence");
        assert!(r["score"].is_null());
        assert!(
            r["coverage"]["missing_groups"]
                .as_array()
                .unwrap()
                .contains(&json!("curves"))
        );
        assert!(!gate(&r, "all_six_groups_present"));
    }

    #[test]
    fn proxy_presentation_withholds_full_score() {
        let mut doc = document();
        doc["reference"]["presentation"] = json!("schematic_proxy");
        doc["candidate"]["presentation"] = json!("schematic_proxy");
        let r = run(&doc);
        assert_eq!(r["verdict"], "withheld");
        assert!(r["score"].is_null());
        assert_eq!(r["passed"], false);

        let mut doc2 = document();
        doc2["candidate"]["presentation_matched"] = json!(false);
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "withheld");
        assert!(r2["score"].is_null());
    }

    #[test]
    fn wrong_sleeve_dimension_lowers_proportions_and_fails_key_length() {
        let mut doc = document();
        doc["candidate"]["views"]["front"]["measurements"]["sleeve_reach"]["value"] = json!(60.0);
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert_eq!(r["passed"], false);
        assert!(r["score"].as_f64().unwrap() > 90.0);
        assert!(!gate(&r, "key_lengths_within_tolerance"));
        let p = r["groups"]["proportions"]["score"].as_f64().unwrap();
        // three perfect + one at 1 - (5/55)/0.20 = 0.54545
        assert!(
            (p - (3.0 + (1.0 - (5.0 / 55.0) / 0.20)) / 4.0).abs() < 1e-9,
            "p={p}"
        );
        let fail = r["gates"].as_array().unwrap().iter().any(|g| {
            g["name"] == "key_lengths_within_tolerance"
                && g["detail"]["failures"][0]["name"] == "sleeve_reach"
        });
        assert!(fail);
    }

    #[test]
    fn wrong_or_missing_closure_fails_critical_gate() {
        let mut doc = document();
        doc["candidate"]["views"]["front"]["closures"] = json!([]);
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert_eq!(r["passed"], false);
        assert!(!gate(&r, "no_missing_or_invented_critical_opening"));
        let z = r["closures"]["score"].as_f64().unwrap();
        // back closure still matches: F1 = 2*1*1/(2+1), agreement = 1
        assert!((z - (0.5 * 2.0 / 3.0 + 0.5)).abs() < 1e-9, "z={z}");

        let mut doc2 = document();
        doc2["candidate"]["views"]["front"]["closures"][0]["side"] = json!("left");
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "fail");
        let detail = r2["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == "no_missing_or_invented_critical_opening")
            .unwrap();
        let kinds: Vec<&str> = detail["detail"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"missing_reference_critical_closure"));
        assert!(kinds.contains(&"invented_candidate_critical_closure"));
    }

    #[test]
    fn drawn_track_does_not_match_functional_closure() {
        let mut doc = document();
        doc["candidate"]["views"]["front"]["closures"][0]["functional"] = json!(false);
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "no_missing_or_invented_critical_opening"));
        assert_eq!(r["closures"]["matched"], json!(1)); // only the back closure
    }

    #[test]
    fn closure_orientation_reversal_drops_group_below_gate() {
        let mut doc = document();
        // Reverse the declared orientation on both matched tracks.
        doc["candidate"]["views"]["front"]["closures"][0]["orientation"] = json!([0.0, -1.0]);
        doc["candidate"]["views"]["back"]["closures"][0]["orientation"] = json!([-1.0, 0.0]);
        let r = run(&doc);
        let z = r["closures"]["score"].as_f64().unwrap();
        // F1 = 1, each track agreement = 0.5*(endpoint 1 + orientation 0) = 0.5
        assert!((z - 0.75).abs() < 1e-9, "z={z}");
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "every_group_at_least_0_80"));
    }

    #[test]
    fn physically_invalid_identical_rendering_fails() {
        let mut doc = document();
        doc["physical"]["no_ogc_initial_intersection"] = json!(false);
        let r = run(&doc);
        assert_eq!(r["score"].as_f64().unwrap(), 100.0);
        assert_eq!(r["verdict"], "fail");
        assert_eq!(r["passed"], false);
        assert_eq!(r["physical"]["pass"], false);
        assert_eq!(
            r["physical"]["failed"],
            json!(["no_ogc_initial_intersection"])
        );
        assert!(!gate(&r, "physical_constraints_valid"));

        let mut doc2 = document();
        doc2.as_object_mut().unwrap().remove("physical");
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "fail");
        assert!(!r2["physical"]["missing"].as_array().unwrap().is_empty());
    }

    #[test]
    fn non_finite_and_malformed_inputs_are_errors() {
        assert!(
            evaluate_json(
                "{\"schema\": \"fashioncraft.photo-fidelity/1\", \"body_length_cm\": 1e999}"
            )
            .is_err()
        );
        assert_eq!(quality(f64::NAN, 0.2), 0.0);
        assert_eq!(quality(f64::INFINITY, 0.2), 0.0);
        assert_eq!(quality(0.1, 0.2), 0.5);

        let mut doc = document();
        doc["reference"]["views"]["front"]["aligned"] = json!(false);
        assert!(evaluate(&doc).is_err());

        let mut doc = document();
        doc["reference"]["views"]["front"]["unit"] = json!("px");
        assert!(evaluate(&doc).is_err());

        let mut doc = document();
        doc["candidate"]["views"]["front"]["mirrored"] = json!(true);
        assert!(evaluate(&doc).is_err());

        let mut doc = document();
        doc["schema"] = json!("fashioncraft.photo-fidelity/2");
        assert!(evaluate(&doc).is_err());

        let mut doc = document();
        doc["candidate"]["views"]["front"]["measurements"]["sleeve_reach"]["value"] = json!(0.0);
        assert!(evaluate(&doc).is_err());
    }

    #[test]
    fn threshold_is_strictly_above_90() {
        assert!(!strictly_above_pass_threshold(90.0));
        assert!(strictly_above_pass_threshold(90.0 + 1e-9));
        // exact binary fractions: 18.75 + 25 + 20 + 15 + 10 + 1.25 = 90.0
        let exact_90 = total_score(&[0.75, 1.0, 1.0, 1.0, 1.0, 0.25]);
        assert_eq!(exact_90, 90.0);
        assert!(!strictly_above_pass_threshold(exact_90));
        let above = total_score(&[0.75, 1.0, 1.0, 1.0, 1.0, 0.5]);
        assert!(strictly_above_pass_threshold(above));
    }

    #[test]
    fn unscaled_document_is_proportions_only() {
        let f = view("normalized", "unknown", 65.0);
        let b = view("normalized", "unknown", 65.0);
        let mut doc = json!({
            "schema": SCHEMA,
            "case": "unscaled",
            "reference": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "candidate": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "physical": physical(),
        });
        let r = run(&doc);
        assert_eq!(r["label"], "proportions only");
        assert_eq!(r["calibrated"], false);
        assert_eq!(r["size_unverified"], true);
        assert_eq!(r["verdict"], "pass");
        assert!(gate(&r, "key_lengths_within_tolerance"));
        assert_eq!(r["score"].as_f64().unwrap(), 100.0);

        let cand_body = doc["candidate"]["views"]["front"]["measurements"]["body_length"]["value"]
            .as_f64()
            .unwrap();
        doc["candidate"]["views"]["front"]["measurements"]["body_length"]["value"] =
            json!(cand_body * 1.10);
        let r2 = run(&doc);
        assert_eq!(r2["label"], "proportions only");
        // e = 0.10 -> quality 0.5, three others perfect -> P = 0.875
        let p = r2["groups"]["proportions"]["score"].as_f64().unwrap();
        assert!((p - 0.875).abs() < 1e-9, "p={p}");
        assert!((r2["score"].as_f64().unwrap() - (100.0 - 25.0 * 0.125)).abs() < 1e-9);
    }

    #[test]
    fn curve_quality_handles_shift_and_reversed_direction() {
        let mut doc = document();
        // 1.3 cm = 2% of 65 cm body length -> quality ~ 1 - 0.02/0.05 = 0.6
        doc["candidate"]["views"]["front"]["curves"][0]["points"] =
            json!([[10.0, 6.3], [20.0, 9.3], [30.0, 6.3]]);
        let r = run(&doc);
        let c = r["curves"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "neckline" && c["view"] == "front")
            .unwrap();
        let q = c["quality"].as_f64().unwrap();
        assert!(q > 0.5 && q < 0.75, "q={q}");
        assert!(c["p95_deviation"].as_f64().unwrap() > 0.0);

        let mut doc2 = document();
        doc2["candidate"]["views"]["front"]["curves"][0]["points"] =
            json!([[30.0, 5.0], [20.0, 8.0], [10.0, 5.0]]);
        let r2 = run(&doc2);
        assert_eq!(r2["score"].as_f64().unwrap(), 100.0);

        let mut doc3 = document();
        doc3["candidate"]["views"]["front"]["curves"]
            .as_array_mut()
            .unwrap()
            .retain(|c| c["name"] != "neckline");
        let r3 = run(&doc3);
        let c3 = r3["curves"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "neckline" && c["view"] == "front")
            .unwrap();
        assert_eq!(c3["matched"], false);
        assert_eq!(c3["quality"].as_f64().unwrap(), 0.0);
    }

    #[test]
    fn volume_is_scale_invariant_and_sensitive_to_shape_and_gather() {
        let mut doc = document();
        doc["candidate"]["views"]["front"]["profile"]["sleeve"] =
            json!([20.0, 24.0, 28.0, 24.0, 20.0]);
        let r = run(&doc);
        assert_eq!(r["volume"]["score"].as_f64().unwrap(), 1.0);

        let mut doc2 = document();
        doc2["candidate"]["views"]["front"]["profile"]["gather_cuff"] = json!(0.70);
        let r2 = run(&doc2);
        let v = r2["volume"]["score"].as_f64().unwrap();
        // 4 components in front + 4 in back = 8; one zero -> 7/8
        assert!((v - 0.875).abs() < 1e-9, "v={v}");

        let mut doc3 = document();
        doc3["candidate"]["views"]["front"]["profile"]["torso"] =
            json!([40.0, 40.0, 40.0, 40.0, 40.0]);
        let r3 = run(&doc3);
        assert!(r3["volume"]["score"].as_f64().unwrap() < 1.0);
    }

    #[test]
    fn coverage_below_80_percent_is_insufficient() {
        let mut doc = document();
        let c = &mut doc["candidate"]["views"]["front"];
        c["curves"]
            .as_array_mut()
            .unwrap()
            .retain(|c| c["name"] != "armhole");
        c["features"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f["id"] != "raglan_fl");
        doc["candidate"]["views"]["back"]["curves"]
            .as_array_mut()
            .unwrap()
            .clear();
        let r = run(&doc);
        assert_eq!(r["verdict"], "insufficient_evidence");
        assert!(r["score"].is_null());
        assert!(r["coverage"]["ratio"].as_f64().unwrap() < 0.8);
        assert!(!gate(&r, "coverage_at_least_80_percent"));
    }

    #[test]
    fn missing_required_measurement_fails() {
        let mut doc = document();
        doc["candidate"]["views"]["front"]["measurements"]
            .as_object_mut()
            .unwrap()
            .remove("chest_width");
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert_eq!(r["passed"], false);
        assert!(!gate(&r, "no_missing_required_measurement"));
        // P counts the missing measurement as zero: (3 + 0) / 4
        assert!((r["groups"]["proportions"]["score"].as_f64().unwrap() - 0.75).abs() < 1e-9);
    }

    #[test]
    fn uncertain_annotation_reports_lower_bound_and_blocks_confirmed_pass() {
        let mut doc = document();
        doc["reference"]["views"]["front"]["features"][0]["uncertain"] = json!(true);
        doc["reference"]["views"]["front"]["features"][1]["uncertain"] = json!(true);
        let r = run(&doc);
        assert_eq!(r["score"].as_f64().unwrap(), 100.0);
        // front F1 lower = 0 (both reference features uncertain), back = 1 -> C = 0.5
        let lower = r["score_lower"].as_f64().unwrap();
        assert!((lower - 90.0).abs() < 1e-9, "lower={lower}");
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "confirmed_above_90_with_uncertainty"));
        assert!(
            r["coverage"]["uncertain_observations"]
                .as_array()
                .unwrap()
                .contains(&json!("front:feature:raglan_fl"))
        );
        assert!(
            r["coverage"]["uncertain_observations"]
                .as_array()
                .unwrap()
                .contains(&json!("front:feature:yoke"))
        );
    }

    #[test]
    fn construction_alternatives_are_matched_by_geometry() {
        let mut doc = document();
        doc["reference"]["views"]["front"]["features"][0]["alternatives"] =
            json!([{"kind": "set_in_sleeve", "points": [[5.0, 15.0], [35.0, 15.0]]}]);
        doc["candidate"]["views"]["front"]["features"][0]["kind"] = json!("set_in_sleeve");
        doc["candidate"]["views"]["front"]["features"][0]["points"] =
            json!([[5.2, 15.1], [34.8, 14.9]]);
        let r = run(&doc);
        assert_eq!(r["verdict"], "pass");
        assert_eq!(r["construction"]["matched"], json!(4));
        assert_eq!(r["groups"]["construction"]["score"].as_f64().unwrap(), 1.0);
    }

    #[test]
    fn invisible_reference_curves_are_ignored() {
        let mut doc = document();
        doc["reference"]["views"]["front"]["curves"]
            .as_array_mut().unwrap().push(json!({"name": "hidden_dart", "points": [[1.0, 1.0], [2.0, 2.0]], "visible": false}));
        let r = run(&doc);
        assert_eq!(r["verdict"], "pass");
        assert_eq!(r["score"].as_f64().unwrap(), 100.0);
    }

    #[test]
    fn polygon_iou_basics() {
        let a = vec![
            Pt { x: 0.0, y: 0.0 },
            Pt { x: 10.0, y: 0.0 },
            Pt { x: 10.0, y: 10.0 },
            Pt { x: 0.0, y: 10.0 },
        ];
        let b = vec![
            Pt { x: 20.0, y: 20.0 },
            Pt { x: 30.0, y: 20.0 },
            Pt { x: 30.0, y: 30.0 },
            Pt { x: 20.0, y: 30.0 },
        ];
        let c = vec![
            Pt { x: 5.0, y: 0.0 },
            Pt { x: 15.0, y: 0.0 },
            Pt { x: 15.0, y: 10.0 },
            Pt { x: 5.0, y: 10.0 },
        ];
        assert!((polygon_iou(&a, &a) - 1.0).abs() < 1e-12);
        assert_eq!(polygon_iou(&a, &b), 0.0);
        let half = polygon_iou(&a, &c);
        assert!((half - 1.0 / 3.0).abs() < 0.02, "half={half}");
        let r = resample(&a, 4, "t").unwrap();
        assert!((r[0].x - 0.0).abs() < 1e-12 && (r[3].y - 10.0).abs() < 1e-12);
    }

    #[test]
    fn mixed_units_across_views_are_rejected() {
        // B1: front cm/calibrated + back normalized/unknown, each pair coherent
        let mut doc = document();
        doc["reference"]["views"]["back"] = view("normalized", "unknown", 65.0);
        doc["candidate"]["views"]["back"] = view("normalized", "unknown", 65.0);
        let err = evaluate(&doc).expect_err("mixed reference views must be rejected");
        assert!(err.contains("must share the same unit"), "err={err}");

        // mixing only in the candidate
        let mut doc2 = document();
        doc2["candidate"]["views"]["back"] = view("normalized", "unknown", 65.0);
        let err2 = evaluate(&doc2).expect_err("mixed candidate views must be rejected");
        assert!(err2.contains("must share the same unit"), "err2={err2}");

        // normalized reference, candidate front switched to cm
        let f = view("normalized", "unknown", 65.0);
        let b = view("normalized", "unknown", 65.0);
        let mut doc3 = json!({
            "schema": SCHEMA,
            "case": "unscaled",
            "reference": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "candidate": {"presentation": "sewn_flat", "presentation_matched": true, "views": {"front": f, "back": b}},
            "physical": physical(),
        });
        doc3["candidate"]["views"]["front"] = view("cm", "calibrated", 1.0);
        assert!(evaluate(&doc3).is_err());
    }

    #[test]
    fn explicit_flags_are_required_on_views_and_reference_features() {
        let mut doc = document();
        doc["reference"]["views"]["front"]
            .as_object_mut()
            .unwrap()
            .remove("mirrored");
        let err = evaluate(&doc).expect_err("missing mirrored must be rejected");
        assert!(err.contains("mirrored"), "err={err}");

        let mut doc2 = document();
        doc2["candidate"]["views"]["back"]
            .as_object_mut()
            .unwrap()
            .remove("mirrored");
        assert!(evaluate(&doc2).is_err());

        let mut doc3 = document();
        doc3["reference"]["views"]["front"]
            .as_object_mut()
            .unwrap()
            .remove("aligned");
        assert!(evaluate(&doc3).is_err());

        let mut doc4 = document();
        doc4["reference"]["views"]["front"]["features"][0]["observed"] = json!(false);
        let err4 = evaluate(&doc4).expect_err("unobserved reference feature must be rejected");
        assert!(
            err4.contains("reference features must declare observed: true"),
            "err4={err4}"
        );

        let mut doc5 = document();
        doc5["reference"]["views"]["front"]["features"][0]
            .as_object_mut()
            .unwrap()
            .remove("observed");
        let err5 =
            evaluate(&doc5).expect_err("missing observed on reference feature must be rejected");
        assert!(
            err5.contains("explicitly declare observed: true"),
            "err5={err5}"
        );

        // Candidate `observed` is optional and defaults to counted-as-observed
        // (strict for precision); explicit false is still accepted.
        let mut doc6 = document();
        doc6["candidate"]["views"]["front"]["features"][0]
            .as_object_mut()
            .unwrap()
            .remove("observed");
        assert_eq!(run(&doc6)["verdict"], "pass");
    }

    #[test]
    fn intrinsic_critical_openings_do_not_depend_on_default_flags() {
        // A reference feature of kind "opening" without `critical` is still critical.
        let mut doc = document();
        doc["reference"]["views"]["front"]["features"]
            .as_array_mut()
            .unwrap()
            .push(
                json!({"id": "vent", "kind": "opening", "observed": true, "points": [[5.0, 50.0]]}),
            );
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "no_missing_or_invented_critical_opening"));
        let detail = r["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == "no_missing_or_invented_critical_opening")
            .unwrap();
        assert!(
            detail["detail"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| {
                    i["kind"] == "missing_reference_critical_opening" && i["id"] == "front:vent"
                })
        );

        // An invented candidate opening without `critical` fails too.
        let mut doc2 = document();
        doc2["candidate"]["views"]["front"]["features"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "invented_vent", "kind": "opening", "points": [[5.0, 50.0]]}));
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "fail");
        let detail2 = r2["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == "no_missing_or_invented_critical_opening")
            .unwrap();
        assert!(
            detail2["detail"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| {
                    i["kind"] == "invented_candidate_critical_opening"
                        && i["id"] == "front:invented_vent"
                })
        );
    }

    #[test]
    fn functional_closures_are_critical_without_the_critical_flag() {
        let mut doc = document();
        for side in ["reference", "candidate"] {
            for v in ["front", "back"] {
                doc[side]["views"][v]["closures"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("critical");
            }
        }
        doc["candidate"]["views"]["front"]["closures"] = json!([]);
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "no_missing_or_invented_critical_opening"));
        let detail = r["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == "no_missing_or_invented_critical_opening")
            .unwrap();
        assert!(
            detail["detail"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| {
                    i["kind"] == "missing_reference_critical_closure"
                        && i["id"] == "front:centre_zip"
                })
        );

        // An invented functional closure without `critical` is invented critical.
        let mut doc2 = document();
        for side in ["reference", "candidate"] {
            for v in ["front", "back"] {
                doc2[side]["views"][v]["closures"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("critical");
            }
        }
        doc2["candidate"]["views"]["front"]["closures"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id": "extra_pocket", "kind": "pocket", "side": "right",
                "functional": true, "endpoints": [[34.0, 25.0], [34.0, 35.0]],
                "orientation": [0.0, 1.0]
            }));
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "fail");
        let detail2 = r2["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["name"] == "no_missing_or_invented_critical_opening")
            .unwrap();
        assert!(
            detail2["detail"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| {
                    i["kind"] == "invented_candidate_critical_closure"
                        && i["id"] == "front:extra_pocket"
                })
        );
    }

    #[test]
    fn zip_states_tested_is_required_only_for_functional_zips() {
        // Base fixture has a visible functional zip: removing the check fails.
        let mut doc = document();
        doc["physical"]
            .as_object_mut()
            .unwrap()
            .remove("zip_states_tested");
        let r = run(&doc);
        assert_eq!(r["verdict"], "fail");
        assert!(!gate(&r, "physical_constraints_valid"));
        assert_eq!(r["physical"]["missing"], json!(["zip_states_tested"]));
        assert_eq!(
            r["gates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|g| g["name"] == "physical_constraints_valid")
                .unwrap()["detail"]["zip_states_tested_required"],
            true
        );

        // No functional zip in the reference: the check is genuinely optional.
        let mut doc2 = document();
        for side in ["reference", "candidate"] {
            for v in ["front", "back"] {
                doc2[side]["views"][v]["closures"][0]["kind"] = json!("pocket");
            }
        }
        doc2["physical"]
            .as_object_mut()
            .unwrap()
            .remove("zip_states_tested");
        let r2 = run(&doc2);
        assert_eq!(r2["verdict"], "pass");
        assert_eq!(r2["physical"]["pass"], true);
        assert_eq!(r2["physical"]["missing"], json!([]));

        // Optional but present false still fails.
        let mut doc3 = document();
        for side in ["reference", "candidate"] {
            for v in ["front", "back"] {
                doc3[side]["views"][v]["closures"][0]["kind"] = json!("pocket");
            }
        }
        doc3["physical"]["zip_states_tested"] = json!(false);
        let r3 = run(&doc3);
        assert_eq!(r3["verdict"], "fail");
        assert_eq!(r3["physical"]["failed"], json!(["zip_states_tested"]));
    }
}
