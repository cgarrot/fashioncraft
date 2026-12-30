# Photo-to-pattern fidelity evaluator (v1)

`src/photo_fidelity.rs` is a deterministic, CPU-only evaluator for the
photo-to-pattern fidelity contract proposed in
`docs/photo-pattern-fidelity-plan.md`. It needs no LLM, no model-provided
score and no external service. Every group is computed from measured data:
aligned polygons, measurements, annotated construction features, sampled
curves, closure tracks and width/gather profiles.

Public API:

```rust
use fashioncraft::photo_fidelity::{evaluate, evaluate_json, quality,
    strictly_above_pass_threshold, total_score, SCHEMA, RESULT_SCHEMA};

let report: serde_json::Value = evaluate(&input)?;      // Err = invalid input
let report: serde_json::Value = evaluate_json(text)?;   // parse + evaluate
```

A runnable example is `examples/photo_fidelity.rs`:

- `cargo run --example photo_fidelity` prints three synthetic cases:
  identical (pass, 100), wrong sleeve + missing front zip (fail, 95.49),
  physically invalid but visually identical (fail, 100).
- `cargo run --example photo_fidelity -- case.json` reads a JSON document,
  prints the full report as pretty JSON on stdout and exits `0` for pass,
  `1` for a valid document whose verdict is not pass, `2` for an unreadable
  file or invalid input.

## Input contract (`fashioncraft.photo-fidelity/1`)

```json
{
  "schema": "fashioncraft.photo-fidelity/1",
  "case": "jacket-001",
  "body_length_cm": 65.0,
  "reference": {
    "presentation": "sewn_flat",
    "presentation_matched": true,
    "views": { "front": { ... }, "back": { ... } }
  },
  "candidate": { "presentation": "sewn_flat", "presentation_matched": true,
                 "views": { "front": { ... }, "back": { ... } } },
  "physical": { "valid_template": true, "settled_drape": true, ... }
}
```

- `presentation` is `sewn_flat`, `worn` or `schematic_proxy`; both sides must
  match. A `schematic_proxy` or `presentation_matched: false` withholds the
  full score (`verdict: "withheld"`, `score: null`).
- Both `front` and `back` are required on both sides. Each view must declare
  explicitly `aligned: true` (registration happens once per view outside the
  evaluator) and `mirrored` (boolean); the candidate must share the
  reference's `mirrored` flag. Missing `aligned` or `mirrored` is rejected.
- Coordinates are on the aligned frame in centimetres (`unit: "cm"`,
  `scale: {"mode":"calibrated"}`) or in body-length units
  (`unit: "normalized"`, `scale: {"mode":"unknown"}`, where 1.0 is one body
  length). `body_length_cm` is mandatory when views are calibrated. Both
  views of one document (reference or candidate) must share the same unit
  and scale mode, and each view pair must share it as well: mixing a cm
  front with a normalized back is rejected (`Err`), because curve, closure
  and construction distances use one common distance unit.
- Visibility is defined by the reference: `visible: true` parts, curves and
  closures are required; `visible: false` ones are ignored. A candidate with
  no corresponding observation gets zero for it.
- A view carries:
  - `garment`: visible whole-garment silhouette polygon (≥3 points).
  - `parts`: named polygons (`torso`, `sleeves`, `hood`, ...) with
    `visible`; reference-visible parts must have a polygon.
  - `measurements`: `{ "<name>": { "value", "unit": "cm" | "ratio_of_body_length",
    "uncertainty_cm"?, "required"? } }`. Calibrated views use cm, normalized
    views use ratios. `required` defaults to true. A candidate must provide the
    required measurement in the same view; when the same name appears in both
    views, the front view wins (no cross-view copying).
  - `features`: construction annotations
    `{ "id", "kind", "points": [[x,y],...], "critical"?, "uncertain"?,
    "observed"?, "alternatives": [{"kind","points"}]? }`. Kinds are free-form
    labels (`raglan`, `panel_join`, `opening`, `band_join`, ...). Candidate
    features with `observed: false` are ignored (inferred seams are not
    counted); reference features must explicitly declare `observed: true`
    (missing or `false` is rejected), while candidate `observed` is optional
    and defaults to counted-as-observed (strict for precision). Critical
    openings do not rely on a
    default flag: any feature with `kind: "opening"` or `critical: true`, and
    any functional closure, is critical — unmatched on either side it fails
    the critical-opening gate.
  - `curves`: homologous visible paths
    `{ "name", "points": [[x,y],...], "visible"?, "uncertain"? }`.
  - `closures`: tracked functional or drawn closures
    `{ "id", "kind": "zip"|"pocket"|"cuff"|"hem"|..., "side": "left"|"right"|"centre",
    "functional", "endpoints": [[x,y],[x,y]], "orientation": [dx,dy],
    "critical"?, "visible"? }`. A drawn track (`functional: false`) never
    matches a required functional closure.
  - `profile`: `{ "sleeve": [...], "torso": [...], "gather_cuff": ratio,
    "gather_hem": ratio }` measured normalized widths/gather ratios.
- `physical` is a map of boolean checks, kept separate from resemblance.
  Required keys (all must be present and `true`; a missing key fails as
  unproven):

  `valid_template`, `seam_mates_and_directions`, `no_invalid_contour`,
  `no_unintended_overlap_or_duplicate_closure`, `mesh_quality_ok`,
  `recomputes_caches`, `save_reload_recompile`, `separated_arrangement`,
  `no_ogc_initial_intersection`, `no_unintended_body_penetration`,
  `settled_drape`, `intended_seams_closed`,
  `no_failed_pressure_strain_checks`, `independent_visual_review_ok`.

  `zip_states_tested` is **required** whenever the reference declares a
  visible functional `zip` closure (a missing key then fails as unproven); it
  is optional only when no functional zip is declared, and a present `false`
  still fails. No physical check validates an absent proof by default.

Invalid input (wrong schema, unknown unit, unaligned view, mirrored mismatch,
cm/normalized mismatch, non-positive values, non-finite numbers, malformed
polygons) returns `Err`; it never yields a pass. There is no input field for a
score — any model-supplied score is ignored.

## Scoring

Group scores are in `[0, 1]`; the total is
`S = 25 I + 25 P + 20 C + 15 K + 10 Z + 5 V`.

| Group | Weight | Measurement |
| --- | ---: | --- |
| Silhouette `I` | 25 | Per view: `0.5 * IoU(whole garment) + 0.5 * mean(IoU of reference-visible parts)`. `I` is the equal mean of front and back view subscores. IoU is a deterministic 256×256 cell rasterisation of the aligned polygons. |
| Proportions `P` | 25 | Mean over required measurements of `quality(e, 0.20)` where `e = |c-r|/r`. Missing required measurement counts as zero. |
| Construction `C` | 20 | Mean over views with reference features of F1 between reference and observed candidate features. A feature matches when a variant (primary or `alternatives`) has the same `kind`, same point count and every point within 3 % of body length. Greedy matching by smallest distance. |
| Curves `K` | 15 | Per reference-visible curve: resample both polylines at 32 equal arc-length fractions, auto-align forward/reversed candidate direction, symmetric contour distance `d_i = 0.5*(ref_i→cand + cand_i→ref)`, quality `quality(d_i, 0.05 * L)` averaged over samples. `K` is the mean over required curves (missing curve = 0). |
| Closures `Z` | 10 | `0.5 * F1 + 0.5 * agreement`. Matches require same `kind`, `side`, `functional` and mean endpoint distance ≤ `0.08 * L` (best endpoint alignment). F1 uses visible reference and candidate closures. Agreement is the mean over matched pairs of `0.5*endpoint_quality + 0.5*orientation_quality`; orientation zero-credit is 30° (0–180°, sign matters). |
| Volume `V` | 5 | Mean over reference components (`sleeve`/`torso` profiles, `gather_cuff`/`gather_hem`). Profiles are resampled to 16 points and normalised by their own maximum (scale-free); per-sample relative error zero-credit 0.25. Gather ratios use relative error zero-credit 0.20. Missing candidate component = 0. |

`quality(e, t) = clamp(1 - |e| / t, 0, 1)`; non-finite errors or widths score
zero. `L` is `body_length_cm` in cm, or 1.0 body length in normalized units.
The constants for volume zero-credit (0.25/0.20) and construction tolerance
(3 %) are evaluator choices because the plan does not fix them; all others are
from the plan.

## Gates and verdicts

`verdict` is `pass` only when **all** gates pass:

1. `both_views_present`
2. `all_six_groups_present`
3. `coverage_at_least_80_percent` — required observations are required
   measurements, visible curves, reference features and visible closures;
   observed are provided or matched ones.
4. `score_strictly_above_90` — strict `S > 90.0`; exactly 90.0 fails.
5. `every_group_at_least_0_80`
6. `front_and_back_silhouette_at_least_0_85`
7. `no_missing_or_invented_critical_opening` — unmatched reference or
   candidate opening fails; an opening is any feature with `kind: "opening"`,
   any feature with `critical: true`, or any functional closure (`functional:
   true`, default), regardless of an absent `critical` flag.
8. `no_missing_required_measurement`
9. `key_lengths_within_tolerance` — calibrated views: each required cm
   measurement must satisfy `|c - r| <= max(1 cm, 3 % of r) + declared
   reference uncertainty_cm`. Unscaled input skips this check
   (`size_unverified: true`) and is labelled `"proportions only"`.
10. `confirmed_above_90_with_uncertainty` — when reference features, curves or
    closures are marked `uncertain: true`, the report adds `score_lower`
    (uncertain reference features/curves/closures are treated as unmatched or
    zero) and the lower bound must also be strictly above 90. `alternatives`
    on construction features express equivalent annotation variants.
11. `physical_constraints_valid` — every required physical check is present
    and true.

`verdict`:

- `pass`: all gates true.
- `fail`: score computed, at least one gate false. `score` is still reported
  with the failing gate list (a visually perfect but physically invalid
  pattern scores 100 and fails).
- `insufficient_evidence`: missing view, missing group or coverage < 80 %.
  `score` and `score_lower` are `null`; group subscores that could be computed
  remain in the report.
- `withheld`: schematic proxy or incomparable flat presentation; `score` is
  `null`.

`evaluate` returns `Err` for invalid input.

## Report fields

`schema`, `case`, `verdict`, `passed`, `score`, `score_lower`, `score_upper`,
`label`, `calibrated`, `size_unverified`, `groups` (score/weight/weighted),
`gates` (name/pass/detail), `silhouette` (front/back whole IoU, per-part IoU,
view score), `measurements`, `construction` (F1, counts, missing/invented
critical, per-feature rows), `curves` (quality, p95 deviation, zero-credit),
`closures` (F1, agreement, matches, critical), `volume` (components, missing),
`coverage`, `physical` (`weights_resemblance: 0.0`), `presentation`, `notes`,
`method` (version and frozen constants). Output ordering is deterministic.

## Tests

Unit tests live in `src/photo_fidelity.rs` (25 tests): identity 100, missing
view/group/coverage, proxy withholding, wrong dimension + key-length failure,
missing/wrong-side/drawn closure, reversed orientation, physically invalid
pattern, non-finite and malformed input, strict 90 boundary, unscaled
proportions-only, curve shift/reversal, volume invariance/sensitivity,
missing required measurement, uncertain annotation lower bound, feature
alternatives, invisible curves, polygon IoU basics, mixed cm/normalized views
rejected on either side, explicit `mirrored`/`aligned` and observed reference
features required, intrinsic critical openings (feature kind `opening` and
functional closures without any `critical` flag), and conditional
`zip_states_tested` requirement.

Fast standalone check without rebuilding the whole crate:

```sh
rustc +1.95.0 --edition 2024 --test src/photo_fidelity.rs \
  --extern serde_json=<path>/libserde_json-*.rlib -L dependency=<target>/debug/deps \
  -o /tmp/pf_test && /tmp/pf_test
```

or `cargo test --lib -- photo_fidelity`.

## Limits (not implemented)

- No image segmentation, landmark detection, camera/pose normalisation or
  registration: the contract consumes already aligned polygons and
  measurements. `landmarks` from the plan are not part of v1.
- Masks are polygons rasterised at 256×256 for IoU; no exact polygon
  intersection area and no occlusion or fold masking beyond declared
  visibility.
- `schematic_proxy` is detected by declaration only; no renderer or
  comparability test is implemented, so a proxy always withholds the score.
- Uncertain annotation support is a conservative lower bound via `uncertain`
  flags and feature `alternatives`; there is no enumeration of full
  alternative annotation manifests.
- Closure orientation reverses on a single matched track can still pass
  (two tracks: one reversed gives `Z = 0.875`); only a group score below 0.80
  or a missing/invented critical closure fails. This follows the plan's
  weights and gates.
- Thresholds and weights are the plan's proposed, uncalibrated defaults; no
  evidence yet links them to human judgements or to the strict >90 target.
- Not wired into the CLI, the bench harness or the garment specification;
  integration is left to the requester.
