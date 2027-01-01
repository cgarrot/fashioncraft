# Wardrobe-inspired workflow — implementation and validation plan

The goal is an editable garment, not just a convincing viewer. [Wardrobe](https://wardrobe-physika.floralbox256.chatgpt.site/) demonstrated separate presentation and motion data, local pulling and pose export. Its Thermocline packet headers advertised 216,054 visual vertices and 5,867 controls, with 330 frames at 30 Hz. These are observations, not performance or fidelity targets. No site code, clothes or third-party assets are to be copied. [Voyager Physika](https://github.com/voyager-so/physika) is an external comparison candidate, not an installed backend.

## Delivery sequence

1. **P0 — repeatability first.** Run the same trusted project in isolated headless CPU sessions with identical settings, reset control and opposite changes to one sleeve's initial placement. Compare both sides and all zones, not only the best pressure. Save exact commands, input identities, stop reason, simulated and elapsed time, signed rest differences, physical failures and missing evidence. A failed arm stays in the report. Never select, overwrite or silently rescue a result. Repeat the control to estimate baseline variation. Extend to the Studio worker and PAF P/R parity before attributing divergence to a solver.
2. **P0 — visual mesh.** Bind presentation vertices to the compiled surface; reuse bindings per topology and rebuild after remesh. First milestone: bounded CPU preview export with UVs, no changes to simulation, no welding across panels, tests for constant and rigid motion and boundary preservation. Then integrate optional Studio preview with cache invalidation and benchmark memory, mesh update and render times separately. Visual detail must not feed back into contacts, pressure or manufacturing exports.
3. **P1 — pull and release.** Reuse the material-relative grab and full VBD/OGC contacts. Resolve panel and material point; apply a bounded force ramp, release and measure displacement, transmitted load and recovery against a no-pull control on a copy. Handle cancellations and invalid placements. Expose measured evidence to Pi, not a purported material calibration.
4. **P1 — library.** Index only authorized templates with provenance, dimensions, material, grain, openings, panel/edge identities and seam topology. Rank by construction before textual similarity. Verify retrieved templates compile, explain differences and never confuse a mesh with an editable pattern. Give Pi search and inspection, not automatic project replacement.
5. **P1 — motion.** Key a bounded replay by template, topology, avatar, material, solver settings, clock and scenario. Validate frame timestamps and topology, reject stale records. Evaluate closure, contacts, strain peaks and recovery over time. Clearly label cache playback versus a new simulation.
6. **P2 — presentation.** Add fabric detail in shading only. Compare variants with identical camera, framing and lighting in a gallery with physical evidence and visible failures. Measure visual cost separately. Never let a render upgrade a rejected fit.
7. **P2 — external baseline.** Pin and inspect Physika version, licences, CPU requirements and units. Compare freely hanging, stretching and sewn fixtures via the solver challenge contract. Record unsupported physics and startup/step costs. No linked dependency, automatic install, GPU job or backend switch. No pressure equivalence without matching definitions.
8. **P3 — offline web preview.** Export a self-contained local review with bounded visual data, variant evidence, camera controls and no network calls or project paths. Verify offline operation and privacy; publication is separate and requires explicit approval.

## Running the first offline tools

From the repository root, use a trusted, portable `.fcraft` and new output paths only:

```sh
cargo build --locked -j 2
python3 -B evals/jacket-fit/placement_trials.py saved.fcraft new-trials --panel sleeve-right --degrees 0.5 --seconds 6 --repeat-control
cargo run --locked -j 2 --example visual_preview -- saved.fcraft original.obj 0
cargo run --locked -j 2 --example visual_preview -- saved.fcraft fine.obj 2 --smooth
python3 -B evals/jacket-fit/visual_gallery.py review.html original.obj fine.obj
```

The Python 3.11+ harness uses the existing `sleeve_pitch` scope and a no-change Arrange control. Each worker uses a temporary copy. `simulation.reset` discards the saved drape and may use normal bounded OGC separation; the comparison therefore includes recovery, not just a mathematical rigid transform. A refused edit is recorded, never forced. `report.json` retains failed arms, the hashes of the project and executable, and a digest of the rounded rest walk (not a full geometry signature). The signed peak deltas describe global P95 maxima, not necessarily the same body region. Inspect per-zone and per-piece alerts, side fins and detailed checks. A repeated control is optional but recommended. Exit 1 means rejected or incomplete; exit 0 still needs human review. Keep the output private. No grade of visual accuracy or automatic application.

The OBJ example reads a signature-checked saved position cache, which need not be settled. Level 0–4 produces 4^level triangles per physical triangle with fixed physical vertices and separate panel indices. Limit 500,000 vertices and 1,000,000 triangles. `--smooth` shifts new interior points only, possibly changing apparent clearance. Without smoothing refinement adds samples, not folds. No textures, trims or avatar. The offline WebGL 2 gallery takes 1–4 preview OBJs (192 MiB total input), renders geometry in input order at a shared scale and uses the same camera when switching. No server, remote resources, filenames or panel labels are needed. Geometry itself remains private. This is not Studio integration, a material renderer or a physical comparison.

## Gates

Each stage needs deterministic CPU tests, reproducible negative cases, a real smoke trial where possible and independent review. Keep original projects immutable. Headless results cannot certify Studio or a physical garment. Preserve 2D material geometry and existing OGC rules. Before merge run the locked desktop and headless suites at two jobs/threads, Pi and Python tests, check formatting and translations and obtain owner approval. Do not publish benchmarks with private assets or imply that passing a sample establishes general fidelity.
