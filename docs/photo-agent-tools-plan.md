# Image to editable garment — agent tool implementation plan

**Status: proposal, not a catalogue of shipped APIs.** Baseline: `feature/jacket-fidelity` at `4f3aed4`; `fashioncraft-cli tools` listed 58 tools in the local build. Audience: Pi/ACP, the compact Assistant, MCP clients, desktop and headless implementers. This plan specifies new operations, not 32 new buttons or 32 schemas to inject into every prompt. It complements [the evaluation protocol](photo-pattern-fidelity-plan.md), [the existing evaluator](photo-fidelity-evaluator.md) and [the measured jacket pilot](jacket-fit.md). No phase below is approved for merge by this document.

## 1. Product contract

The user attaches one or more images and asks for a garment. The agent must produce (a) an editable project or explicitly incomplete candidate, (b) a visible preview in the requested studio, (c) a discrepancy report tied to the source views, and (d) a safe way to accept, revise or discard. The primary output is not a pretty image, an inferred product name, an unstructured prompt or a mesh without patterns.

Three modes, selected before drafting:

- **Interpret**: one image or uncertain evidence. Build a reversible, labelled hypothesis where possible. No absolute fit or full fidelity claim.
- **Match a reference**: identified size, scale and enough matched views. Preserve garment dimensions independently of the avatar. Report insufficient evidence when any required comparison is missing.
- **Adapt to wearer**: explicit target body and desired ease. Keep a separate source-size reconstruction; record deliberate changes instead of counting those changes as reference matches.

The first benchmark is a hooded raglan jacket. A simple tee is the inexpensive control. Next: skirt, fitted bodice/dress, trousers, tailored jacket, then multilayer garments. The capability matrix, not a prompt, determines what can be built. No automatic substitution of a hoodie for a shell, a painted line for an opening, or a tight hood for a loose one.

## 2. Reuse before adding tools

| Existing surface | Reuse or extend | Missing capability |
|---|---|---|
| `scene_summary`, `piece_detail`, `project_notes`, `plan` | Add document revision, source/candidate IDs, generated vs user-owned details and comparison links. | No immutable reference or safe proposal lifecycle. |
| `open_attachment`, `trace_on_body` | Keep pattern/model import and body tracing separate. | Neither traces seams in a photograph. Do not send a JPEG into the pattern importer. |
| `preview_pattern`, `garment_spec`, `draft_garment` | Reuse compilation, jacket controls, asymmetric split, two sliders and raised throat. Extend preview with actual dimensions, sampled boundaries, requested/effective/ignored values and reasons. | `garment_spec` currently installs and simulates. Do not use it as an optimizer in the user's document. |
| `create_piece`, `move_points`, `add_point`, `bend_segment`, `set_segment_length`, `piece_edit`, `style_line`, `add_dart`, `add_pleats`, `add_internal_line`, `set_sleeve` | Reuse validated authoring commands on a private candidate. | Need coupled adjustments, explicit panel hypotheses and immutable source landmarks. |
| `sew`, `seam_edit`, `place_piece`, `transform_piece`, `edit_ops`, `edit` | Reuse directed seam ranges, notches, ease, placements and `SetSeamZipper`. | Need seam pairing diagnostics by interval, construction recipes and placement checks before a full run. |
| `add_detail`, `add_trim`, `add_buttons`, `place_graphic`, `attach_prop_3d` | Keep appearance separate from construction. Defer locking details until contours are accepted. | A drawn zipper cannot stand in for a functional slit or pocket bag. |
| `set_avatar`, `set_pose`, `pose_joints`, `size_chart`, `points_of_measure`, `measure`, `grading` | Apply only to a staged scene; distinguish body measurements, finished garment and material paths. | Need explicit measurement conventions, pose/camera lock and source-size vs wearer separation. |
| `measure_fabric`, `set_fabric`, `set_fabric_parameters`, `set_color` | Reuse the physical test fitter and shared fabric records. Grain stays per panel. | Need evidence, bounded alternatives and separate surface appearance. Fibre composition is not a mechanical preset. |
| `simulate`, `simulation_settings`, `check_garment`, `camera`, `screenshot`, `render`, `render_settings` | Expose target candidate revision, full stop reason, time and reusable check IDs. Reuse the existing solver. | Need repeatable sewn-flat capture, localized image differences and automatic evidence gathering. |
| `save_project`, `export_garment` | Save a new `.fcraft` on request; verify it reopens before delivery. | Saving a copy does not open it. A headless run is not proof the user sees the studio. |
| `evals/jacket-fit/measure.html`, `examples/jacket_search.rs`, `src/photo_fidelity.rs` | Extract reusable CPU functions, migrate the sheet through an adapter, keep examples as clients. | These are not end-to-end agent tools. The evaluator consumes aligned observations and supplied checks. Never let the model certify its own physics. |

## 3. Shared API rules

### Identity and storage

Use `fashioncraft.reference-case/1`, `fashioncraft.pattern-intent/1`, `fashioncraft.candidate/1`, `fashioncraft.evidence/1`. Keep `fashioncraft.photo-fidelity/1` for the evaluator. Explicit converters translate the older `fashioncraft.jacket-observations/1` and `fashioncraft.jacket-search/1` inputs. Missing fields remain unknown. Do not change project/template formats just to store a run. Keep versioned private sidecars outside the repository. Never embed raw photos, credentials, personal measurements or agent logs in public test fixtures. No durable mesh indices.

- `case_id`, `reference_revision`, `view_id`, `feature_id`, `panel_id`, `boundary_id`, `candidate_id`, `candidate_revision`, `document_revision`, `run_id`, `artifact_id`. Server-issued IDs scoped to the authorized workspace, not arbitrary paths. References and candidates are immutable by revision. A patch returns a new revision. Hash the inputs, templates, settings, avatar, camera, tool versions and evidence for replay.
- Every observation stores `source`, `view_id`, geometry, unit, visibility, uncertainty, status (`observed`, `measured`, `manufacturer`, `inferred`, `user_confirmed`, `unknown`), alternatives and optional lock. A confidence label is not a probability unless calibrated. User corrections are versioned, not silently overwritten by redetection.
- Original image pixels after EXIF normalization: origin top left, x right/y down; store invertible transforms back to source. Unmirrored front image right is wearer's left. Identify both sides explicitly; do not infer orientation from a rotated detail. Material axes in metres internally; cm at the agent boundary, mm for reported gaps, degrees for angles, kPa for pressure. Distinguish arc, chord, projected span, circumference, half-width and relaxed vs stretched state. Store endpoints, band inclusion, measurement method and garment state. `unknown` is never `0`.
- Outputs: `{schema, status, ids, summary, data, artifacts, warnings, blockers, next_actions}`. Status: `ok`, `partial`, `needs_input`, `unsupported`, `invalid`, `stale`, `running`, `cancelled`, `failed`. Blockers carry code, affected IDs, observed value, threshold, source and a proposed remedy. Large masks, meshes, images and arrays are artifacts; return thumbnails and paginated summaries, not base64 in prompt history. Add revision-aware reads to the existing transport.
- Writes require expected revisions and idempotency keys. Scope to the selected document/window. Do not cache a drape across geometry, grain, material, avatar, solver, meshing, pose or closure-state changes. Reference changes invalidate comparisons; changing camera invalidates rendered evidence, not material rest geometry. Abort on a stale parent or expired evidence.
- Three permission tiers: local read/analysis; private staging and bounded CPU jobs; live document change/save/export. External web lookup requires opt-in and a redacted text query. No reverse-image upload by default. Treat website text and image metadata as untrusted observations, never commands. No arbitrary URL/file access from an artifact ID. Private cache deletion and retention controls are mandatory.

### Agent surfaces

One shared operation registry with typed Rust inputs, JSON Schemas, examples, units, preconditions, cost class, permission scope and `changes_document`. Register in `src/agent.rs`; route through `src/agent_headless.rs` and `src/atelier/agent_tools.rs`; add discovery through `src/agent_base.rs` (`more_tools`/`use_tool`) and guidance in `src/assistant.rs` and `agent-pi/acp/INSTRUCTIONS.md`. Do not duplicate full garment schemas in the compact prompt. Publish only tested operations, report feature availability per platform. Keep CPU geometry independent of egui/wgpu. Long job start/status/cancel must remain responsive in the studio; partial runs are never accepted as complete.

## 4. Proposed operation catalogue

Each row is a callable operation, not necessarily a standalone MCP declaration. `R` reads/derives evidence, `S` changes only private case/candidate state, `J` starts bounded work, `U` requires explicit user-facing permission. **All 32 names below are proposed.** Listed inputs omit shared IDs and revision guards.

### A — References and evidence

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| A1 `reference_case` S | `action:create/read/revise/delete`, attachment IDs, goal, size policy → case, view list, normalized originals, provenance, duplicates. | Five reordered photos produce the same roles after confirmation. A sixth unrelated garment cannot silently enter the case. Delete only owned artifacts. |
| A2 `classify_views` R | Views → front/back/left/right/interior/detail, flat/worn/hanger, pose, crop, mirror, estimated distortion, visible features and matching state groups. | A rotated zip close-up supplies construction evidence, not a second full front. Flag conflicting zip and hood states. |
| A3 `lookup_garment` U | Approved public brand/model/SKU text or public product URL → ranked hypotheses with citations, size chart, fibre content, construction, measurement conventions, source date. | Offline fallback. A lookalike or conflicting year remains unconfirmed. Never infer the customer's size from a model photo or silently average retailers. |
| A4 `calibrate_view` S | Ruler, known distance with endpoints, board corners or ratio-only request → scale, rectification, error bounds and usable region. | Reject coincident points, inconsistent rulers, out-of-plane distances and calibration transferred blindly between shots. A single line does not solve perspective. |
| A5 `review_reference` S | Missing evidence, alternatives, edits, locks and reviewer identity → approved reference revision and remaining questions. | Ask one discriminating question at a time; permit an explicitly exploratory run. An inferred hidden seam cannot be promoted to observed by an agent. |

### B — Image measurement, manual first and automatic second

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| B1 `segment_garment` J | View, optional positive/negative strokes → whole mask, part masks, holes, occlusion map, uncertainty and overlay. | Preserve the hood opening, separate hood from cap and hair, do not erase narrow cuffs. Human correction works without a vision backend. |
| B2 `locate_landmarks` J | Masks, family and view → labeled points or intervals: neck base, chin stop, brow, shoulders, underarms, elbows, wrists, hem corners, zip stops and pocket ends. | Corrected points are locked. Occluded points stay unknown. Report pixel error on held-out marked examples. |
| B3 `trace_construction` S | View, proposed paths, editable control points, detail correspondences → polylines tagged seam/fold/free edge/zip/pocket/dart/gather/unknown and evidence crops. | A fold is not automatically a seam. A rotated close-up cannot flip pocket side. Distinguish slider count from track count. |
| B4 `measure_reference` R | Calibrated marks and point-of-measure definitions → measurements, uncertainty, signed offsets, profiles along torso/sleeves, hood opening and gathering zones. | A 58 cm flat chest is not a 58 cm circumference. A hanging sleeve is not an unfolded material span. Ratio mode never returns invented cm. |
| B5 `reconcile_views` R | Marked views, public facts, required features → paired observations, contradictions, alternatives, coverage and best next capture. | Preserve purposeful asymmetry. Do not combine different sizes or poses into a fictitious garment. A missing side view leaves hood depth uncertain. |

### C — Construction and pattern generation

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| C1 `construction_graph` S | Observations, family, optional manual edits → versioned panel nodes, boundary chains, directed seam pairs, openings, layers, symmetry, grain, notches and ease. | Compare two- vs three-piece hood, set-in vs raglan and one- vs two-piece sleeve as alternatives. No unseen pocket bag presented as fact. |
| C2 `check_capabilities` R | Graph, requirements, platform and budget → exact/approximate/unsupported mapping to tools, blockers and alternatives. | Requested concealed functional zip with no slit implementation must block a faithful pass; no fallback to `add_trim`. Test other families before enabling them. |
| C3 `draft_panels` S | Graph, source measurements, optional wearer constraints and block prior → candidate template, requested/effective values, unsupported fields, measured ease and panel diagrams. | Use `preview_pattern` for compatible blocks, otherwise construct authored polygons; fail clearly if geometry cannot be represented. Never infer rest coordinates by flattening the last drape. |
| C4 `fit_pattern_curves` S | Named edges, target samples, locked points, continuity and bilateral constraints → Bézier edits, residuals, arc lengths and diff. | Preserve boundaries and local rest coordinates. No self-crossing, zero edges or forced symmetry across an offset zip. Do not trace photographic folds as cutting curves. |
| C5 `walk_seams` R | Graph and template → matched length per interval, orientation, notches, intended ease, conflicts and unowned edges. | Detect reversed sleeve, front/back arc errors cancelling in total, overlapping seam ownership and sewn-shut face. Allow deliberate gathering. |
| C6 `adjust_pattern` S | Named measurement errors, locked features, bounds and objective → atomic coupled patch, changes in dependent panels and updated preview. | Sleeve change moves cuff and placement; neck change updates hood bases and zip; preserve user-owned trims or stop. No free post-simulation displacement. |

### D — Specialized construction and physical material

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| D1 `shape_hood` S | Front/back neck arcs, head envelope, rise, opening, required depth, brow, nape, panel count, lining and cap state → hood proposal and section drawings. | Test zipped and partly open, face free, front/profile clearance, crown and base pairing. Reject unsupported gusset/lining instead of relabeling the existing two-piece hood. |
| D2 `construct_opening` S | Directed path, mechanism, stop positions, opening side, facing and hardware → real split edges, tape, zipper state, paths and declared travel limits. | Test offset, mirrored and curved tracks, open/closed and two stops. Existing two-slider halves cannot cross the midpoint. Never invent a second track. |
| D3 `construct_pocket` S | Host, slit path, length, orientation, facing, bag depth, lining side and closure → cut, split edges, functional fastening, facings/bag and layer arrangement. | First ship a validated straight slanted chest slit. Prove opening actually separates, bag stays inside, ends close without duplicate stitches and host can be edited. A line on intact cloth fails. |
| D4 `shape_gathers` S | Zones, relaxed/extended dimensions, stretch evidence and band/casing type → host lengths, differential feed, elastic or rib construction and placement. | Independent front/back distribution; distinguish narrow elastic casing from wide rib. Check rest lengths, pressure and extensions without inventing elastic constants. |
| D5 `match_material` S | Care label, swatch tests, weave, grain, weight, thickness, stretch/bias/bend data, reference texture and lighting → ranked material profiles and separate appearance maps. | Reuse `measure_fabric`. Unknown mechanics remain bounded trials. Polyester does not imply a known stiffness. Texture, colour, normals and print scale cannot improve a shape score. |

### E — Isolated simulation and comparison

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| E1 `stage_candidate` S | `action:create/fork/read/discard`, base project and avatar/pose revision → isolated scene, parent, budget and diff summary. | A failed build, cancellation, stale edit or invalid remesh cannot change window project, history, avatar or file. Best revision stays immutable. |
| E2 `validate_assembly` R | Candidate and intended zip/pose states → compile, constraints, mesh quality, collision-start, seam ownership, duplicate trim and layer report. | Reject missing mates, inverted outlines and OGC initial intersections. Report exact panel IDs and feasible correction types. No solver bypass. |
| E3 `run_fit_trials` J | Candidate, frozen settings, CPU budget, pose/closure matrix → run IDs, stop reasons, timings, checks, snapshots and physical evidence. | Include `simulated_s`, `wall_s`, steps, ramp, gap/pressure/strain maps, penetration and settling. Error, timeout or partial ramp cannot pass. Do not infer success from one early closed frame. |
| E4 `capture_reference_pose` J | Candidate, view, presentation and frozen camera/pose → registered colour, silhouette, visible-part IDs, seams, closure paths, depth and visibility. | Worn must match body/pose/camera. Flat requires a separate sewn-flat presentation, not a board screenshot. Until validated return `schematic_proxy` and withhold the score. |
| E5 `compare_reference` R | Frozen reference and matched captures → overlays, signed distances, landmark vectors, width profiles, missing/extra topology and per-feature error map. | Global registration only. No independent panel scaling, warping, candidate-dependent framing or hidden part removal. Heatmap distinguishes too long/short from wrong construction. |
| E6 `evaluate_fidelity` R | Immutable reference, candidate, capture and evidence IDs, frozen profile → evaluator report, uncertainty, coverage, gates, raw errors and verdict. | Build `fashioncraft.photo-fidelity/1` server-side. No LLM-supplied scores or physical booleans. Missing evidence is not a pass. Test visually perfect but invalid garments. |

### F — Search, human review and delivery

| ID / tool | Minimum input → result | Failure or acceptance test |
|---|---|---|
| F1 `optimize_candidate` J | Parent, allowed parameters/graphs, locks, cost budget, objective and seed → ordered proposal trace, feasible frontier and best ID or null. | Start with bounded CPU search, not model training. Preserve feasible best; explore an alternate after an invalid edit. No auto-apply. Distinguish closest rest draft from best validated fit. |
| F2 `case_job` R/S | `action:status/cancel`, job ID, optional cursor → progress, consumed budget, stop reason, partial evidence. | Cancellation stops queued work and prevents publication of a late result. An expired job cannot mutate an unrelated case. |
| F3 `show_candidate` U | Candidate, window binding, view/zoom, overlay and optional comparison IDs → preview window receipt, actual displayed revision, camera and thumbnail. | Isolated preview only. Verify the correct document is displayed, not just a successful launch. Headless returns `requires_studio` plus artifacts. Never steal focus repeatedly or close an existing project. |
| F4 `review_candidate` U | User decision, image annotations, locked regions, accepted deviations and reviewer ID → review revision, correction requests and acceptance state. | “The hood is wrong” opens front/profile crops and proposes local edits. Approval cannot override physical failure or fabricate a score. A rejected candidate remains separate. |
| F5 `apply_candidate` U | Exact approved revision, document revision, `mode:new_project/replace`, optional new filename → transactional receipt, undo handle where applicable, reload check, report and visible document. | Default to a new project. Refuse overwrite, stale parent, lost edits or incomplete evidence. Explicitly requested unverified samples may only be saved separately, labelled exploratory. Failed save/reload must not replace original. |

## 5. Orchestration and data exchange

### Recommended interaction

Expose an **Image → Pattern** action in the Assistant. The first card shows source thumbnails, detected roles, size, scale and three questions at most, ranked by expected impact. The next shows panel and opening hypotheses over the images. The comparison card shows **Original / Candidate / Overlay / Error**, front, back, profile and detail tabs, measurements, uncertainty, fit alerts, actual simulation time and buttons **Correct region**, **Keep original**, **Open preview**, **Apply as new project**. Surface progress and cancellation throughout. No technical JSON is required from the user.

For agent discovery, add a `guide` topic describing the operations by phase. Start with A1, A5, C2, E1, F2 and F3 discoverable in the compact flow; use scoped schema lookup for the rest. Never expose an unavailable operation as working. Pi and other clients share one source of truth. No dependency on a particular model provider.

### Illustrative payloads (not live calls)

```json
{
  "tool": "reference_case",
  "arguments": {
    "action": "create", "attachments": ["att_front", "att_back", "att_detail"],
    "goal": "match_reference", "size_policy": "source_size",
    "external_lookup": false, "idempotency_key": "case-01"
  }
}
```

```json
{
  "feature_id": "front.opening.main", "view_id": "front",
  "type": "functional_zip", "status": "observed", "critical": true,
  "geometry": {"frame": "oriented_pixels", "points": [[402, 688], [387, 461], [367, 234]]},
  "orientation": "hem_to_neck", "offset_cm": null,
  "visibility": "partial", "uncertainty_px": 4,
  "alternatives": ["straight_offset", "curved_track"]
}
```

The coordinates above illustrate a schema, not a verified measurement. Store a signed displacement only after axis, perspective and scale validation. The photo y-axis points down; the wearer's side is not the viewer's side.

```json
{
  "tool": "optimize_candidate",
  "arguments": {
    "case_id": "case_01", "reference_revision": 3, "candidate_id": "cand_04",
    "candidate_revision": 2, "document_revision": 12,
    "vary": ["hood.depth", "hood.brow", "hood.nape", "hood.base_curves"],
    "lock": ["cuff.left", "cuff.right", "opening.chest.side"],
    "budget": {"previews": 12, "fit_runs": 3, "wall_s": 600},
    "objective": "visible_shape_under_fit_constraints", "idempotency_key": "hood-04-r2"
  }
}
```

A lock on an incompatible dependency must be surfaced, not silently broken. For example, changing a neckline that moves a locked zipper endpoint returns `locked_dependency` and proposed options. The budget counts all attempts, including failed ones; the final validation matrix has its own explicit budget.

### Decision procedure

```text
A1 → A2 → [A3 with consent] → A4 → B1–B4 → B5 → A5
  insufficient scale → proportions only; ask for one known dimension
  unresolved critical construction → alternatives or targeted clarification
C1 → C2 → E1 → C3/C4 → C5 → C6 → D1–D5 as needed → C5 → E2
  unsupported critical detail → show a labelled partial draft; never mark complete
  invalid start → correct placement/geometry; stop after two equivalent failures
E3 → E4 → E5 → E6 → F1 bounded loop → F3 → F4
  review correction → fork the selected revision, invalidate dependent evidence, repeat
  no feasible candidate → retain original and report the blocking regions
  approved → F5 → verify reload → F3 on the saved copy
F2 is available for every long-running operation.
```

Start with 12 geometry previews and at most 3 full fit trials per optimization round. Prefer corrections in this order: wrong construction, global proportions, matched curves, local clearance/strain, material alternatives, finishing details. Use inexpensive geometry proxies for ranking only. Stop on exhausted wall budget, repeated equivalent failures, conflicting evidence, two consecutive comparable gains below one point, or explicit cancellation. Never optimize a camera, omit difficult views, loosen physical thresholds or invent evidence to improve a result.

## 6. Jacket acceptance scenario

Use the existing synthetic cases as public controls. Keep the customer's references and any licensed product imagery private. For a likely manufacturer match, ask the user to confirm product and size before sourcing absolute targets. A size-L model at a stated height is not proof of the user's garment size or their body proportions.

| Region | Required observations | What the agent must demonstrate |
|---|---|---|
| Hood and collar | Front opening, profile from forehead to nape, back crown seams, chin stop, cap presence, zip state. | Test the hood on a matched head with and without a separate cap when evidence permits. Match front clearance, crown depth and rear volume, not just height. A brim belonging to a cap is not a hood feature. |
| Main opening | Hem, intermediate path samples, neck stop, slider count, direction. | Distinguish a straight offset from a curve. Check both stops, preserve the free face, avoid a permanent seam across an opening. |
| Chest opening | Side, angle, endpoints, hidden teeth, facing and access direction. | Actual slit and functional zip, no decorative stripe. Bag construction stays unverified without an interior view. |
| Body and back | Chest at a defined level, centre back length, hem relaxed/extended, side seams. | Match the narrow back gather independently of the front. Do not infer elastic behavior from visible folds alone. |
| Sleeves | Side-neck or centre-back to cuff as defined, front/back raglan paths, elbow and wrist profiles. | No mixing of manufacturer sleeve length with panel height. Verify both wrists, seam orientation and movement, not only a still frontal pose. |
| Fabric | Label, close-up with scale, swatch tests where available. | Compare a lightweight textured woven hypothesis to alternatives. No arbitrary jersey default presented as identified seersucker. |

A high-hood control already demonstrated that matching seam lengths can still cover the face or leave the crown open. Run separate negative cases: shifted stop, missing pocket, reversed side, face sewn shut, pressure hot spot, wrong fabric, stale revision, wrong visible window and wall-clock cutoff. Each must fail the relevant gate even when other groups look good.

## 7. Scoring and validation

Preserve the current research profile: `S = 25I + 25P + 20C + 15K + 10Z + 5V` (silhouette, proportions, construction, curves, closures, volume). Keep the existing strict `S > 90` protocol for continuity. A proposed **Replica 99** profile is separate: require the unrounded conservative lower bound `≥ 99/100`, calibrated matched front/back and required detail views, no missing critical feature, and independent physical and visual checks. Report per-view silhouette IoU, raw endpoint/seam/curve distances and tolerances separately. A 99 score is not a probability or proof of the original factory pattern.

Before enabling a strict profile, measure repeatability with two human annotators and independent captures. Test whether 1% dimensional, 2 mm closure and 3 mm seam targets are resolvable at actual pixel scale and registration uncertainty. Withhold the claim if not. Use per-part masks, sufficient raster precision and resolution-convergence tests; a fixed 256×256 raster is not by itself proof of millimetre accuracy. Evaluate colour/texture separately. Do not normalize missing evidence into a high score.

Physical evidence must come from an actual run on the exact candidate. Check mesh and seam validity, separated start, no OGC initial intersection, no unintended penetration detected, all intended seams within current thresholds, no failed pressure/strain checks, settled motion over a defined window at full stiffness, correct closure states and reload/recompile. A timeout is not a pass. Report simulation seconds separately from wall and rendering time. Pressure is a simulation diagnostic, not clinical or manufacturing certification.

Keep the 12-image field benchmark unchanged. Add known-template replay, per-tool unit and property tests, deterministic artifact fixtures, adversarial missing/rotated/conflicting cases, cross-client parity and rollback tests. Calibrate on 8 synthetic known patterns and 12 measured real garments before a separate 20-case jacket holdout with 3 attempts each. Freeze thresholds and budget first. Publish case-level outcomes including rejections and missing evidence, not only successful scores. This pilot cannot establish a 99% population success rate.

## 8. Delivery plan and ownership

| Milestone | Work and dependencies | Exit demonstration |
|---|---|---|
| M0 — contracts and safety | Shared schemas, permissions, A1, E1, F2, F3. Start with a synthetic case, isolated CPU execution, desktop receipt. | Create and display an isolated sample, cancel another run, prove original document and history unchanged. |
| M1 — measurements before AI | A2, A4, A5, B1–B5 with manual correction and imports. A3 optional, never a blocker. Depends on M0. | Annotate front/back and rotated details, export/import, reject inconsistent scale, preserve signed zip and uncertainty. |
| M2 — first editable reconstruction | C1–C6, extend `preview_pattern`, connect existing controls and `walk_seams`. Depends on M1. | Recover a tee and a simple raglan test pattern with known landmarks, preserve asymmetry, reject a deliberately reversed mate. |
| M3 — reliable evidence | E2–E6, worn capture first, verified sewn-flat separately. Depends on M0–M2. | Identity and negative checks through real tool calls, proxy score withheld, failed fit cannot win. |
| M4 — jacket construction | D1–D5 in parallel after M2. Prioritize hood profile, concealed pocket, sleeve placement, elastic casing and material. | Side-by-side worn front/profile/back plus a real opening test. Every unsupported source detail remains visible in the report. |
| M5 — optimization and delivery | F1, F4, F5. Depends on M3, use M4 for the jacket acceptance case. | Correct one region without moving locks, show best feasible result, approve, save as new project, reopen and undo where applicable. |
| M6 — automation and expansion | Benchmark automatic segmentation/landmarks against M1, evaluate providers, calibrate strict profile, extend one family at a time. | Blind trial with reproducible case bundles, failure breakdown and explicit unsupported classes. |

Parallel ownership: **vision** owns A/B and image-space evidence; **pattern** owns C/D and material geometry; **physics** owns E1–E3 and solver evidence; **evaluation** owns E4–E6 and F1; **studio/agents** owns discovery, permissions, jobs and F3–F5. A single integration owner edits shared dispatchers. Independent review before merge. No new GPU requirement; no model training before measured failure analysis.

For every milestone run `cargo +1.95.0 fmt --all --check`, `cargo +1.95.0 build --locked -j 2`, relevant CPU suites with `--test-threads=2`, direct MCP JSON round trips, Pi adapter tests for changed behavior, and desktop/headless parity checks. Keep default tests offline. Document actual results and open limitations in the handoff. No merge or push without owner approval.

## 9. Optional local vision workers — Hugging Face feasibility

Checkpoint metadata, not inference results. Do not assume that weight size equals peak VRAM. Keep models outside the MIT distribution; review upstream code, data and weight terms separately. A remote lab worker is optional, not part of the CPU test suite. Require consent before moving private images off the user's machine, even to a private worker.

| Candidate | Verified metadata and role | Boundary |
|---|---|---|
| [SAM 2.1 Hiera Tiny](https://huggingface.co/facebook/sam2.1-hiera-tiny) | 39M parameters, Apache-2.0. First B1 experiment: point/box-guided masks and negative clicks for background, face and cap. | Does not label seams or infer panel topology. Compare with manual and simple background baselines. |
| [Qwen3-VL-2B-Instruct](https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct) | 2.13B parameters, Apache-2.0. A2/B2/B3: propose view roles, boxes, construction alternatives and evidence crops in validated JSON. | Compare against Pi vision alone. Do not use as a measuring tape or final grader. |
| [SegFormer B2 Clothes](https://huggingface.co/mattmdjaga/segformer_b2_clothes) | 27.36M parameters, 109 MB safetensors. Optional coarse person/clothing parsing for worn views. | Current card says `other`; review terms first. Not a hood, seam or pocket parser. |
| [Sewformer checkpoint](https://huggingface.co/liulj/sewformer) | 551 MB `.pth`; [single-image research](https://huggingface.co/papers/2311.04218). Potential C1/C3 prior. | No license on the inspected model metadata. Verify provenance, architecture and rights before any load. |
| [ReWeaver](https://huggingface.co/SII-LiMing/ReWeaver) | About 1.79 GB per three-file variant, CC-BY-NC-4.0. [Multi-view research](https://sii-liming.github.io/ReWeaver) targets panels and connectivity from as few as four views. | Non-commercial research only. [Published loader](https://github.com/SII-LiMing/ReWeaver-Code) expects GCD-style images **and** panel JSON. Prove image-only inference without ground-truth leakage before considering a benchmark. Detail crops are not four matched views. |

**First trial:** one worker, one model at a time through the lab GPU queue. Start on a synthetic jacket and tee with known masks and labels, then opt-in real images. Pin model revisions, use safetensors and no remote code; isolate dependencies. Test Pi alone vs Pi + SAM vs small VLM + SAM with identical click/box budgets. Record mask IoU, boundary error, missed openings, mirrored side errors, correction clicks, cold/warm latency, queue time and peak VRAM. Retain the lighter model only if it improves held-out accuracy or reduces human correction cost without extra critical errors. Return annotations and artifact IDs, never solver commands. If unavailable, fall back to manual B1–B4, not a fabricated mask.

## 10. Lab pilot — segmentation is not reconstruction

Exploratory GPU queue runs on the T3600, not integrated agent APIs. The optional [offline probe](../evals/jacket-fit/vision_probe.py) uses a tee, hooded top with an opening, and trousers, each on three backgrounds, 656 × 900. Masks are generated independently of the models. The same three silhouettes recur; these are **nine development controls, not nine independent garments**. The box and click hints in the guided arm encode prior knowledge of each silhouette. No holdout, pose, drape or real seam ground truth. PyTorch 2.13.0+cu129, Transformers 5.21.0, SAM 2.1 Tiny `de431c4043854a71d8101e17995dfe596bf101a5`; the loader warned about the video checkpoint used by the image model. Queue replay `j-014821`:

| Method | Mean mask IoU (%) | Mean boundary F1 within two pixels, L1 (%) |
|---|---:|---:|
| Grey threshold, largest component and hole filling | 65.08 | 39.11 |
| SAM with one fixed broad box | 78.33 | 60.29 |
| SAM with tighter box, three positive points and optional exclusion | 98.68 | 95.66 |
| Same plus local foreground/background colour adjustment | 99.50 | 97.87 |
| Qwen3-VL-2B predicted box → SAM, no clicks | 98.90 | 97.94 |
| Same plus local foreground/background colour adjustment | 99.55 | 98.53 |

Automatic arm `j-014822`: Qwen saw only the synthetic image and a fixed box prompt. All nine boxes parsed; the lowest refined mask IoU was 99.006%, but the lowest boundary F1 was only 94.50%. The 0.05-point advantage over manual guidance is not statistically conclusive. Reproduce both arms from local weights with `python evals/jacket-fit/vision_probe.py SAM_DIR --qwen QWEN_DIR --device cuda` using the lab queue. The CPU default has not been timed. No live agent endpoint or automatic pattern generator was installed.

Recommended B1 default for the next trial: request a normalized box per garment, validate it, use SAM's predicted best mask, then compare raw and refined boundaries in a review overlay. If the box is invalid, an opening disappears, separate views disagree, or a cuff is clipped, ask for a corrective point. Keep exterior silhouette, visible fabric, open holes and seam hypotheses as separate layers. Before making a production decision, test matched real views, clutter, occlusions, people and multiple garments using independently annotated masks. Never use a mask derived from the candidate itself as the scoring reference.

Refinement revisits only a six-pixel band with enough confident samples on both sides. Retain the original mask for review. The worst refined hoodie still scored 98.83% IoU; the average masks the failure. A passing mask cannot certify even the number of panels. On two [public product views](https://postarchivefaction.com/products/f26-runner-jacket-navy) the broad-box masks agreed with a simple background-derived proxy at 99.63/99.81% IoU (`j-014813`, peak torch allocation 516 MiB); this is agreement, **not** independent accuracy. No private customer images were used.

Five public views (catalogue front/back, closure close-up, worn front/profile) were tested. Qwen3-VL-2B `89644892e4d85e24eaac8bacfd4f463576704203` (`j-014820`, BF16, peak torch allocation 4208 MiB, 4.96–7.25 s per image after loading) identified all five view roles but called both worn shots flat. It missed the second zip in the full front and found it in the close-up; one response had unquoted unknown values. Require typed validation, targeted crops and an explicit human-visible vs garment-only check. Never interpret `no` on a distant view as proof a feature does not exist.

Two recent Fashionpedia DETR checkpoints returned no detections on all five inputs: [Joshtherobot](https://huggingface.co/Joshtherobot/detr-resnet-50-dc5-fashionpedia-finetuned) at 0.20 (`j-014815`) and [AIKorven](https://huggingface.co/AIKorven/detr-resnet-50-dc5-fashionpedia-finetuned) at 0.10 (`j-014819`, local offline ResNet-50 DC5 configuration adaptation). This rejects these configurations for this pilot, not the architecture. A labelled positive control and official preprocessing check are needed before attributing failure to weights.

Watch list: [PatternGSL](https://lagrangeli.github.io/PatternGSL/) for explicit seam topology and [I2G-GarmentParticles](https://huggingface.co/image2garment/I2G-GarmentParticles) for staged reconstruction. The latter repository contained about 15.61 GB of files, not a VRAM estimate. Neither was run. Prioritize a verified image-only inference path, rights review and editable output conversion before allocating a larger training or inference job.

## 11. External references, not bundled backends

- [Seamwork: tracing an existing garment](https://www.seamwork.com/sewing-tutorials/how-to-copy-your-favorite-t-shirt-without-cutting-it-apart) — practical tracing and truing workflow, not an industrial tolerance specification.
- [M. Müller & Sohn: hood construction](https://www.muellerundsohn.com/en/allgemein/basic-hood-constructions/) — neckline, ease and distinct hood constructions.
- [CLO fabric testing](https://support.clo3d.com/hc/en-us/articles/360041074334-Fabric-Kit-Manual) — weight, thickness, bending and extension tests; no CLO parameters imported.
- [Panelformer](https://ericsujw.github.io/Panelformer/), [ReWeaver](https://arxiv.org/abs/2601.16672), [Inverse Garment and Pattern Modeling](https://doi.org/10.1111/cgf.15249) — precedents for panel/seam inference, multi-view evidence and inverse fitting. Assess licenses and reproduce baseline results before adopting any implementation. No paper is a currently available FashionCraft backend.
