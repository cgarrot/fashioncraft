# Photo to pattern: a measurable fidelity target for FashionCraft

**Status: proposal, not a feature or a measured result.** First vertical slice: a short, loose, hooded raglan jacket with a centre zip, observed flat from front and back plus detail photographs. No new solver, model training or GPU dependency is required to start. Work on one garment family before generalizing.

## 1. What a pass means

Three claims need different evidence:

1. **Visible reconstruction**: the garment produced from the editable pattern matches the observable proportions, outlines, construction and details of the reference. Target **strictly above 90/100** under the protocol below.
2. **Original pattern recovery**: equivalent cut lines, measurements, ease and seam graph against a known 2D reference. This needs ground truth. Different patterns can produce indistinguishable photographs. A jacket without a reference pattern can pass (1) but is unverified for (2).
3. **Wearability/manufacturing**: a separate physical fit review, material characterization and sewn sample. A simulation pass is required for our digital result but is not manufacturing approval.

No percentage should be displayed for a single unsupported view, uncalibrated comparison or missing mandatory group. Do not equate 90 points to 90% probability of accuracy. Label a dimensionless comparison “proportions only” when scale is unknown.

## 2. Baseline and failure modes

- The pilot in `evals/photo-bench/` and `src/photo_bench.rs` evaluates interpretation of `garment_spec` fields on 12 synthetic images. Retain that test. It is not a pattern or drape comparison.
- In a jacket trial the draft explicitly ignored `silhouette: shift`. `src/garment_spec/outerwear.rs::jacket` chooses a fixed ease input for a standard zip jacket. A supported length and an unsupported shape can currently produce a plausible-looking but wrong block.
- Initial check: 21 of 22 intended seams closed, hood pressure alert at 29 kPa. After adding 14 cm to sleeves, narrowing cuffs, reshaping the hood and adding a decorative track, 17 of 22 closed; largest cuff gap 30 mm; a cuff warning at 437.87 kPa; motion not settled. These are diagnostics, not calibrated garment pressure measurements. The two stages changed several factors, so this does not isolate a single cause.
- Front contour modification hit the trim lock; widening the back hit an initial intersection. Do not patch this by weakening either guard. The system needs to draft the shell before finishing it.
- Neither previous trial is a controlled comparison of models. Freeze the inputs and protocol before comparing models again. No historical 90-point score can be inferred from these logs.

## 3. Evaluation contract — freeze before optimizing

### Reference capture

Use original flat front and back views, same size and zip state. Prefer perpendicular camera, neutral contrasting background, unobstructed cuffs and hem, and a ruler in the plane. Ask for one known length at minimum (e.g. centre-front zip between stops), ideally also flat underarm width, sleeve from side neck to wrist along the seam, and back length from the neck base. Record whether dimensions include bands, allowances and zip hardware. If an ambiguity changes construction, request one targeted close-up, not a new complete photo shoot.

Annotate garment and part masks, visibility, landmark coordinates, seam traces, openings and confidence per view. Record left/right from the wearer's perspective and whether an image is mirrored. Distinguish an observed edge from an inferred seam. For instance, count a possible small chest zip as uncertain until its endpoints are identifiable across views. Do not assign a hidden pocket bag, a fabric composition or a hood panel count from texture alone.

Two people annotate a pilot subset independently; resolve disagreements before scoring. Store a versioned reference manifest containing source rights, capture state, scale, landmarks, uncertainty, required features, acceptable alternatives and holdout flags. Keep private images, logs and model sessions out of source control.

### Compare like with like

A flat photograph is not a render on a posed avatar, nor is it the unsewn 2D board. For flat views, use a repeatable, sewn, laid-flat presentation with matched zip state, hood orientation, sleeve pose and background. Implement and validate this presentation on known patterns first. Use an aligned flat schematic only as a **proxy** while it is under development. If the flat presentation cannot be made comparable, withhold the full score and report dimensions and visible features only. For worn references match body, camera and pose, then compare worn renders. Always run a separate on-avatar fit check, even for flat references.

Correct known perspective from a calibration object, not by stretching the garment. Register once per view with fixed reference anchors and translation/rotation, plus a single uniform scale only for scale-free data. Never rescale parts independently, retouch masks, optimize the camera against candidate errors or non-rigidly warp the target. Preserve scale for measured dimensions. Compare front and back independently and equally. Cropped detail views score only the relevant feature, not the silhouette.

### Proposed score, not yet calibrated

Normalize groups to [0,1]. For distance errors use `quality(e,t) = max(0, 1 - abs(e)/t)` where `t` is the zero-credit error, not the desired tolerance. Freeze thresholds on calibration examples before looking at holdouts. Keep raw errors in cm or percent alongside the score.

| Weight | Group | Proposed computation |
|---:|---|---|
| 25 | Silhouette | Half whole-garment mask IoU, half macro-average of visible torso, sleeves and hood IoUs. Visibility defined by reference, not candidate. |
| 25 | Proportions | Mean measurement quality for body length, chest and hem width, sleeve reach, upper arm, cuff, hood height and depth when observable. `e` is relative error, initial `t=0.20`. For unscaled data use predefined ratios to a common reference length. |
| 20 | Construction | Precision/recall F1 on annotated visible panel joins, raglan paths, free openings, band joins and seam endpoints, allowing declared equivalent decompositions. Penalize both missing and invented features. Do not count hidden guesses. |
| 15 | Curves | Sample homologous visible paths at equal arc-length fractions with aligned direction. Average symmetric contour distance quality (zero at 5% of body length); also report 95th-percentile deviation per path. Include neckline, raglan, hood rim and sleeve silhouette. |
| 10 | Closures and finishes | Half presence/type/side F1, half endpoint and orientation agreement on matched tracks, pockets, cuff and hem treatments. Initial zero-credit distances: 8% of body length and 30 degrees. Missing matches receive zero; do not score a drawn track as functional. |
| 5 | Volume distribution | Compare normalized width profiles along sleeve and torso and observed gathering zones around the cuff and hem. Exclude individual wrinkle pixels and uncontrolled lighting. |

`S = 25I + 25P + 20C + 15K + 10Z + 5V`. Score unrounded. Fabric colour, surface texture and rendering attractiveness have separate diagnostics and cannot raise S. A declared feature is counted once in a group's denominator, not once per photo. Fixed applicability is decided before any candidate is seen; a missing required output gets zero. Require all groups and at least 80% of the predeclared observations from both main views. If insufficient, show a partial report with uncertainty, not a normalized pass. For visibly uncertain construction report a range across valid annotations; require the lower bound above 90 for a confirmed pass.

**Additional gates, all mandatory:**

- S > 90, front and back silhouette subscore each at least 0.85, every group at least 0.80, and no missing or invented critical opening. With measurements, key lengths within the larger of 1 cm or 3% of the reference, subject to declared measurement uncertainty. If scale is absent, mark size unverified.
- Valid editable template, correct seam mates and directions, no invalid contour, no unintended overlaps or duplicated closure. Intended ease and gathers are explicit. Validate mesh quality, recompute caches, save/reload and recompile under the same conditions.
- From a separated arrangement: no OGC initial intersection, no unintended body penetration detected, settled drape, every intended closed seam within the existing application threshold, and no failed pressure/strain checks. Test open and closed zip states separately for adjustable zips. Never close an intentional face opening to improve a number. Record limitations of local sewing exclusions and pressure proxies.
- Independent visual review of front, back and construction overlays. Reject obvious errors a metric missed; add regression cases instead of tuning on the holdout.

For **known-pattern validation**, align corresponding pieces in material space by rigid transforms and declared mirroring only. Compare stitch lines separately from cut lines, garment landmarks, per-piece contour IoU, seam arc lengths, grain, notches and allowances. Report maximum as well as mean errors. Keep this track separate from S; exact recovery requires equivalent topology or an explicitly approved mapping.

## 4. Delivery sequence

### P0 — Establish a reproducible baseline

- Extend the bench with a separate geometry report, not a replacement for the existing field scorer. Add one simple synthetic jacket with known pattern and calibrated reference views, the private five-photo case, and negative controls (wrong sleeve, mirrored pocket, pointed hood, zip missing, bad seam). Freeze avatar, model/provider, reasoning level, instructions, solver settings, material, mesh, camera, inputs, tools, seed where available and run budget.
- Save a case-local trace: requested/accepted/ignored fields, resulting dimensions, draft and final template hashes, seam gaps, strain, pressure, settling, front/back images, time and tool counts. Archive usable candidates, not only the last one.
- **Exit:** replay a fixed template without an LLM; repeated results agree within documented numerical tolerances. An identical reference scores 100; changed features reduce the correct group; a visually perfect but invalid pattern fails. Establish annotation agreement and the achievable score ceiling.

### P1 — Parse the references once, before drafting

- Add a versioned observation sheet independent from `GarmentSpec`: view roles, landmarks, measurements with units and uncertainty, intended ease, shape profiles, seam graph candidates, closure paths, fabric hypotheses and alternatives. Review it in the Assistant before expensive work. A deterministic validator checks unit, side and view consistency.
- Use the model for interpretation, not pixel-perfect distances. Begin with human-correctable landmark annotations; evaluate segmentation automation later against those labels. Infer dimensions only from marks or supplied scale. Preserve uncertain details rather than inventing them.
- **Exit:** changing view order preserves the same garment coordinates. A rotated close-up cannot move a zip to the opposite side. Uncertain hood construction is reported as an alternative, not a fact.

### P2 — Make the jacket generator obey measurable controls

- In `src/garment_spec.rs` and `src/garment_spec/outerwear.rs`, add optional jacket controls for **finished** chest circumference or bust ease, torso length, hem circumference, biceps, sleeve reach, cuff depth and circumference, hood height/depth, face opening and neck rise. One authority per dimension: reject conflicting finished-size and ease inputs. Define whether dimensions include bands and seam allowances. Preserve existing defaults and document supported garment families.
- Add a non-mutating draft preview that returns requested versus effective measurements, constraints, unsupported fields and clamping reasons. In fidelity mode refuse unsupported critical requests before altering the scene. The agent must not interpret a successful tool call as evidence every setting was applied.
- Update tool schema, desktop/headless adapters and tests together. Store centimetres at the user boundary and metres in material geometry. Do not reinterpret existing serialized values.
- **Exit:** numeric changes produce measurable, monotonic changes in the right dimensions; the previous ignored jacket silhouette is either mapped explicitly or rejected. Legacy fixtures still load and compile.

### P3 — Rebuild coupled pattern geometry

- **Torso:** solve front and back together, distribute ease at chest/underarm/hem and preserve the centre-front opening, neckline and side-seam balance. Derive hem gathering independently of chest ease.
- **Raglan:** revise `raglan_cut`, `raglan_sleeves` and `raglan_placement`. Use measured neck-to-wrist reach and elbow position, not a constant extension. Match front and back armhole arcs to corresponding sleeve arcs. Shape biceps and forearm taper separately; mirror with explicit orientation. Use cubic controls where curvature is visible, not extra vertices everywhere.
- **Cuff and hem:** revise `cuff_on` and `band_set`. Define attachment length, relaxed length, finished depth and intended gather ratio independently. Recompute mates, placement and seam sampling together. Test the narrowest accepted cuff around wrist/hand and reject impossible stretch. A gathered elastic casing is not necessarily a rib-knit band; disclose approximations.
- **Hood:** revise `hood`. Fit neck base to the full measured neckline including sleeve contributions. Control back depth, crown radius, face opening, chin rise and head clearance. Compare smooth two-panel and centre-strip alternatives if supported by evidence. Avoid a point at the crown by enforcing tangent continuity away from deliberate corners.
- **Exit:** CPU tests for matched arc lengths, mirrored tangent directions, deliberate ease, no self-crossings, panel orientation, clearance, remeshing and stable replay. Compare short/regular/long arms and at least three avatar builds. A sleeve change cannot silently leave the cuff behind.

### P4 — Separate construction from finishing

- Add an explicit workflow: bare shell → sleeve and hood → fit and gather → closure mechanics → decorative tracks and finishing. In `garment_spec.rs`, defer creation of locking visual trims; keep the intended seam logic throughout. Represent tracks by stable panel/edge IDs and normalized material arc length plus inset. Reconstruct only generated tracks. For user-authored free paths, preserve the original or refuse if safe migration is unknown.
- Validate `front-center` stop positions, opening direction and closed fraction. A secondary zip must match its actual orientation, location and function. If a pocket bag or functioning two-way zip is unsupported, report it as such instead of drawing a substitute silently.
- **Exit:** widening a zipped jacket in preview no longer requires hand-deleting trim IDs. Exactly one intended centre closure, no duplicated visual runs, free hood rim, valid internal paths. Failure leaves the previous project untouched.

### P5 — Add safe trial, check and restore

- Stage a complete candidate outside the live project. Recompute dependent geometry, drape placement and cached data. Use the existing CPU VBD + OGC path, checks and limits. Do not derive rest coordinates from draped vertices or skip initial separation checks. Run short screening simulations, then validate finalists to settling at fixed final resolution.
- Keep an immutable start state and best accepted candidate. Compare feasibility before similarity. Never replace a valid candidate with a higher-scoring invalid one. If nothing passes, return a diagnostic preview and ask before committing a partial result. Apply the accepted project in one undoable transaction, with source-revision checks; discard stale work if the user edits meanwhile.
- On cancellation, timeout, provider failure, failed geometry or OGC refusal, preserve existing data. Stop repeated point pulls; report affected panel pairs and the rejected parameter change. Never clear unrelated pins or save over the user's project.
- **Exit:** regression tests for an invalid cuff after a valid shell, a trim lock, collision on placement, cancellation, more than 32 edits and manual edits during a trial. Check template and drape restoration, not merely the Undo count.

### P6 — Close the comparison loop with bounded optimization

- Build a stable flat-view capture and overlays of reference vs candidate: transparent masks, signed contour deviations, named landmarks and paired lengths. Report the three largest discrepancies with suggested **parameter** changes. Validate capture geometry independently before enabling automatic scoring.
- Start with a deterministic coordinate search over a low-dimensional jacket block, not unrestricted point edits. Order: torso volume and length → sleeve reach and width → hood → gathers → zip details. Use sensitivity tests to choose direction and shrink steps after a rejection. Compare two topology hypotheses only when the evidence justifies them.
- Pilot budget: at most 12 cheap draft previews and 3 full drapes per request; stop on a verified pass, exhaustion, two successive gains below 1 point, or repeated infeasibility. Track cost separately for model, geometry, simulation and rendering. Treat the budget as provisional and request consent for longer runs.
- **Exit:** trace shows why each candidate was kept or rejected. A negative-control case cannot win by matching colour, changing the camera, hiding a view or overfitting one sleeve. Report best feasible result and residual limitations even below 90.

### P7 — Make the result reproducible and usable

- Add an Assistant review card: reference / candidate / overlay, front and back, dimensional differences, confidence, seam gaps, safety status, unsupported details, **Apply best**, **Keep original**. Keep the 2D board and 3D selection synchronized by authored boundary IDs. Localize new strings.
- Retain the existing 12-case interpretation bench. Proposed first geometry corpus: 8 known-pattern synthetic cases and 12 real jackets with measurements for calibration, then 20 independent held-out jackets across silhouettes, fabrics, poses and sizes. Split by garment, not by image. Publish no user photos without explicit rights. Use simple fixtures in CI; keep model calls and GPU work opt-in.
- **Exit:** report results separately for the owner's jacket and unseen garments. Run each held-out case three times under the same budget. Count a case as passing only if at least two of three runs pass all gates. For a pilot claim of >90% case success require at least 19/20 held-out cases; publish the count, uncertainty interval, median, worst case, invalid-rate and all failures. This small pilot is not proof of population-wide reliability. Freeze and enlarge an independent test set before any general claim.

## 5. Priorities and checkpoints

| Checkpoint | Work | Decision |
|---|---|---|
| A — Evidence | P0 + P1, initial flat capture feasibility | Can two reviewers define a comparable target? If not, request missing shots/measurements. |
| B — Editable jacket | P2 + P3 + deferred trim from P4 | Do measurements and seams follow the same design change? No optimizer until yes. |
| C — Safe fitting | Remaining P4 + P5 | Can a failed experiment leave a known good garment untouched? |
| D — Verified resemblance | P6 + review card | Can the target jacket exceed 90 with the independent fit gates? If not, publish the gap, not a pass. |
| E — Generalization | P7 holdouts, then new garment families | Expand to bombers and hoodies before coats; repeat calibration for trousers and dresses. |

Each increment starts on current approved main, with focused tests, `cargo fmt --all --check`, `cargo build --locked -j 2`, CPU checks with at most two test threads, independent review, handoff and explicit owner approval before merging. Changes to tool contracts include recorded session fixtures. Keep existing project formats compatible. The photo comparator, parameter search and review card above are planned, not currently shipped.

## Workflow references

Dan Dedekind's [jacket](https://www.youtube.com/watch?v=OW1EFmx2QBY&t=88s), [hoodie](https://www.youtube.com/watch?v=RNtH0vbsLds&t=30s) and [one-piece hood](https://www.youtube.com/watch?v=oEhxUDErVs4) tutorials inform construction order, paired lengths, symmetry and finishing. The measurement protocol, ranking, thresholds and budgets are independent proposals, not claims about CLO3D internals.
