# Measured jacket draft — pilot

Experimental `chest_opening` is a top-level spec field for a secondary zipped slit on the viewer-right front of a zipped raglan jacket, not a pocket bag or facing. Measure both stops in centimetres right and up from the centre hem. Both must be inside the original front and at least 2.5 cm from its outline. See the [example and construction limits](paf-reference.md).

This workflow covers **material dimensions**, not automatic recognition, an original industrial pattern, or a verified visual match. Start with a flat jacket photograph and the physical length of a line visible in its plane. If you have no measured length, keep the proportions uncertain; do not infer centimetres from the avatar's height or the image resolution.

## Mark references locally

Open `evals/jacket-fit/measure.html` in a browser. Images stay in this page; no server or model is involved. Load a flat front view. Enter a known length, choose Scale reference and mark its endpoints. Mark a dimension with another pair of clicks. Use a separate calibration for the back. A registered candidate can be blended over either view, **only** when crop, scale, pose and aspect ratio agree. No alignment is inferred. A mannequin render is not a flat view.

Export the sheet to preserve coordinates, scale and notes, not the images. Resolve a duplicate target by removing one measurement. Each length is a straight distance. Use a relaxed, unfolded cuff, not an obscured perspective view. A folded hood or gathered band may not give its material dimension; inspect and remove those targets if inappropriate. The opening marks are evidence for review, not automatic pocket or hardware commands.

## Preview in the Assistant or headless MCP

Ask Pi to call `preview_pattern` before `garment_spec`. Use the same `kind` and fields as for the final garment but **no mode**. The read-only preview returns `simulated:false`, `fit_verified:false`, `notes`, the requested jacket controls, flat back width between underarms (`flat_chest_cm`), per-panel spans (`anchor_span_cm` for anchors and `true_span_cm` for the outer contour including cubic extrema, both `[width, height]` rounded to the nearest millimetre), curved segment IDs, edge lengths and seam pairs in centimetres. The requested controls are not measurements. On non-jackets or a differently named back the chest value can be null. No geometry is installed, project history changed or solver started. A preview is not a successful build. Explicitly approve any subsequent replacement of existing work.

`jacket_fit` is optional and only supported on jackets and aliases resolving to a jacket. Use the `spec` in `evals/jacket-fit/synthetic.json` for an example. The synthetic values are test inputs, **not estimates of a customer's size**. Omit `silhouette`, which is not a jacket ease control. Older specs with no controls keep their legacy geometry and visual zip. Invalid fields and unsupported combinations fail rather than changing the scene.

| Control | Units and meaning |
|---|---|
| `chest_ease_cm` | 8–44 cm added to the **full** bust circumference for the block. The legacy block also uses a fraction of this for hip ease. |
| `upper_arm_cm` | 32–64 cm horizontal span of the unfolded sleeve between underarm points, not a laid-flat closed sleeve. Subject to diagonal feasibility. |
| `sleeve_extra_cm` | −6 to +16 cm change to sleeve drop; paired cuff placement follows. Not a measurement from side neck along the arm. |
| `raglan_bow_cm` | 0–2 cm shell inset perpendicular to each diagonal at its midpoint, with complementary sleeve arc. |
| `forearm_bow_cm` | 0–3 cm horizontal bow at each underarm edge midpoint; paired arcs retain matching lengths. |
| `hood_height_cm`, `hood_back_extra_cm` | Hood base to crown 24–48 cm, extra reach of the two rear cubic controls 0–9 cm. This changes fullness, not the base sewing length. Two-panel hood only. |
| `cuff_ratio`, `hem_ratio` | Rest band length divided by host length, 0.85–1 and 0.80–1 respectively; rib only. Reduced cuff ratio requires a knit. Not a physical elastic casing model. |
| `stretch_cuffs` | Opt into two separate wrist bands sharing the approximate `stretch` knit preset (`wrist-knit`), including on woven jackets. Requires long raglan sleeves, `cuffs: rib` and an explicit `cuff_ratio`. Does not change the shell material. Omit or set false for legacy bands. An eased attachment does not guarantee gathering, hand passage or a clean drape. |
| `zip_closed` | 0–1 fraction of the front seam from hem towards neck, with `front_opening: zip`. A 16 mm seam-bound track and slider replace the two fixed decorative paths. The tape follows the named boundary. Do not duplicate it with `add_trim`. By default this is a single slider on the shell. See `zip_bottom_open` for two sliders. |

Sleeve span, extra length and both bow controls require `sleeve_style: raglan` and `straps: long_sleeves`. A garment can satisfy these geometric constraints and still be infeasible on a body. Use the physical check separately.

## Asymmetric opening and independent shapes

`evals/jacket-fit/offset.json` is a synthetic spec for `preview_pattern`, **not** a search envelope or measured replica. Its functional zip runs from a centred shell hem to a neck stop 3 cm to image left. `front-center` remains the stable seam ID, not an assertion that the stop lies on the midline. Both front pattern pieces change, including their neckline handles. Each hood base follows its own neck chain; the two crown edges still match. No panel is shifted after simulation.

| Additional field | Meaning |
|---|---|
| `zip_neck_offset_cm` | −6 to +6 cm, subject to at least 1.2 cm horizontal neck span on each side. Negative = image left in unmirrored front view (wearer's right). Requires `zip_closed`, zip front and hood or no collar. Preview returns the actual displacement in the top-level field of the same name. |
| `hem_depth_cm`, `cuff_depth_cm` | Rib depth 1.5–7 cm and 2–8 cm respectively, subject to available sleeve length. |
| `back_hem_ratio` | 0.80–1, overrides `hem_ratio` for the back only. Try front 1 and back 0.86 to gather only the back. |
| `hood_face_extra_cm` | 0–5 cm forward displacement of the two face handles on a basic hood. On a raised hood it advances the brow and upper face handle and adjusts the first crown handle. The base is unchanged. |

On the calibrated, unmirrored front, mark the garment axis **from hem to neck**, then mark the main zip in the same direction. The worksheet projects the zip onto the axis perpendicular, correcting for image roll. It refuses to export when the bottom stop is more than 1 cm off the marked axis, the direction is reversed or the offset exceeds the supported range. The offset controls a straight opening on the torso, not a side seam or a functional internal pocket. Never substitute a decorative zip for an unsupported opening. Confirm the geometry and actual drape separately.

## Two independent sliders

For a two-way opening set `front_opening: "zip"`, `jacket_fit.zip_closed` (upper stop 0.5–1) and `jacket_fit.zip_bottom_open` (lower stop 0–0.5). Both positions are fractions of the entire track **from the hem**, including the rib band. For instance, setting `zip_closed: 0.90` and `zip_bottom_open: 0.15` leaves the top 10% and bottom 15% open. Set 1 and 0 respectively for both ends closed. Omit `zip_bottom_open` entirely for the original single-slider behavior. This option supports a hood or no collar, and a rib band or no hem band. Preview returns `two_way_stops` separately from the local per-seam closed fractions.

The draft splits the two material boundaries at the same physical station and uses two standard seam zippers. `front-center` runs from the midpoint to the neck and `front-center-lower` from the midpoint to the hem, continuing over both ends of a rib band instead of sewing the band permanently shut. In the seam editor each control is local: 0 at the midpoint and 1 at its outer stop. Each slider stays on its own half, so they cannot both move above or below the middle. At 0.5/0.5 both meet; neither seam supplies stitches. This models sewn intervals, not slider collisions, tooth meshes or a moving hardware simulation. Existing templates do not change.

## Raised zipped hood

`evals/jacket-fit/high-hood.json` is a synthetic `garment_spec` input. With `collar: hood` and both zipper controls, `jacket_fit.hood_throat_cm` (4–14 cm) adds a zipped rise from the neckline towards the chin. Set the upper slider to 1 to close the collar fully. The two tape lengths remain equal even with a lateral neck offset. The full zipper midpoint now includes both the throat and the hem band. The hood has an independent curved nape, rounded crown and forward brow. The face remains free. Hood height is still measured from the base, not from the top of the zipper. Leave at least 23.5 cm of vertical pattern space above the throat; this is a drafting guard, not measured head clearance. No stiffened brim, lining or drawcord is simulated. Without this option, existing hood outlines remain unchanged.

## PAF hood profile trial

`evals/jacket-fit/paf-hood.json` is a single `preview_pattern` or `garment_spec` input, not a search request or a measured replica. It uses a 41 cm hood, 5 cm throat rise, 4 cm face and 2 cm back adjustments, and the following optional `jacket_fit` fields. Each requires `hood_throat_cm` and its two-way zip setup.

| Field | Range and effect | Trial |
|---|---|---|
| `hood_brow_extra_cm` | 0–8 cm extra forward displacement of the brow and upper face handle, without moving the nape or chin. | 4 |
| `hood_crown_extra_cm` | 0–6 cm peak rearward displacement on the crown at Bézier parameter 0.8 from the brow. The added depth tapers smoothly into the nape and vanishes at the neckline. It is not a seam length or a head-to-cloth gap. | 4 |
| `hood_open_throat` | Boolean, default `false`. When `true`, the zipper stops at the neckline. The throat and face edges stay unsewn even with the upper slider at 1. The zipper midpoint excludes the throat. | `true` |

On the bundled MakeHuman mannequin the trial's `hood-right` preview measures 34.0 × 41.0 cm over the contour versus 33.4 × 41.0 cm between anchors. The two 44.9 cm crown arcs match; the 17.7 and 22.6 cm bases each match their own neck chain to preview precision. These are flat measurements, not evidence that the earlier 7 mm crown gap has closed or that the jacket matches a photograph. Check the drape and seam gaps separately.

## Bounded search, outside the live project

Copy `evals/jacket-fit/synthetic.json` outside the repository. Replace the targets with reviewed `targets_cm` from the sheet, set a sensible initial spec, and optionally pass an `avatar` OBJ path with its sidecar. Each target requires an explicit starting control. `zip_neck_offset` requires explicit `zip_neck_offset_cm` and `zip_closed`. Unlike positive lengths, its signed error is normalized by 6 cm, including when targeting zero. No session credentials or private assets are required for the synthetic case.

```sh
cargo run --locked -j 2 --example jacket_search -- evals/jacket-fit/synthetic.json
# Opt in to at most three isolated CPU fitting trials:
cargo run --locked -j 2 --example jacket_search -- evals/jacket-fit/synthetic.json --drape
# Synthetic two-slider case (upper stop 90%, lower stop 15%):
cargo run --locked -j 2 --example jacket_search -- evals/jacket-fit/two-way.json --drape
```

The rest search tests up to 12 full pattern previews, proposing one bounded change at a time for the largest relative error. `flat_chest` changes chest ease, `hood_height` changes height, `flat_cuff` and `flat_hem_band` change band ratios. Optional pattern-only targets are `hood_crown` (crown seam arc length), `sleeve_span` (horizontal span of underarm anchors) and `sleeve_drop` (vertical span of sleeve anchors excluding cuff). Neither includes the bow beyond those anchors. The crown correction uses an approximate gain of one, not an exact inverse. Do not measure the latter three as straight distances on a folded photograph. A draft error is preserved in the trace. Try the next untested correction from the last successful draft, or stop if none remains. Search is local, not proof of optimality.

`closest_rest_spec` minimizes mean absolute relative error on the supplied lengths only. It is not a fidelity score. Without `--drape`, `best_feasible_spec` is null. With it, try the three closest in order, until one passes the existing physical checks. Each starts from its own empty CPU session with a 5 s simulated cap and 120 s simulation wall cap. Read `physical_trials[].check.run` for the actual `simulated_s`, `wall_s`, step count and stop reason. A wall-clock cutoff or a solver error disqualifies a run even when the last available state appears settled. Keep no candidate if none qualifies. `applied` is always false and `visual_score` is always null. A passing physical trial still needs a matched front/back comparison and independent review. Return to the Assistant to preview a selected spec and explicitly request a build. No project is automatically saved or replaced.

The observation sheet, search request and full visual evaluator have different schemas. A pair of length measurements cannot supply missing silhouettes, seam annotations, registration or evidence of physical validity required for a visual score.
