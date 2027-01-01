"""Compare a reset control and opposite sleeve placements on trusted portable projects.

Each trial has a fresh CPU MCP process, profile and project copy. No save or network.
Run from the repository root. Results are private diagnostics, not fit certification.
"""

import argparse
import hashlib
import json
import math
import os
import shutil
import subprocess
import tempfile
from pathlib import Path


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def store(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


def number(v):
    return type(v) in (float, int) and math.isfinite(v)


def summarize(run, check):
    blockers = []

    def require(condition, reason):
        if not condition:
            blockers.append(reason)

    require(
        run.get("execution") == "headless_cpu" and run.get("gpu_requested") is False,
        "unverified_backend",
    )
    elapsed = run.get("simulated_seconds")
    require(
        run.get("stopped") == "at rest"
        and not run.get("problem")
        and number(elapsed)
        and elapsed > 0
        and not check.get("simulation_paused"),
        "incomplete",
    )
    ramp = run.get("seam_ramp")
    require(isinstance(ramp, list) and ramp and ramp[-1] == 1, "unverified_ramp")
    seams = check["seams"]
    require(
        seams["total"] > 0
        and seams["open"] == []
        and run["seams"]["open"] == []
        and run["seams"]["closed"] == run["seams"]["total"] == seams["total"],
        "assembly",
    )
    require(check["settling"].get("settled") is True, "moving")
    require(
        all(check.get(k) is True for k in ("pressure_measured", "simulated", "ok")),
        "fit",
    )
    for key in ("pressure_over_limit", "strain_over_limit", "inside_body", "problems"):
        require(check.get(key) == [], key)
    comfort = check.get("comfort") or {}
    spots = comfort.get("hotspots")
    peak = comfort.get("peak_p95_kpa")
    ratio = comfort.get("worst_ratio")
    valid = (
        check.get("pressure_measured") is True
        and check.get("simulated") is True
        and comfort.get("zone_weighting") is True
        and isinstance(spots, list)
        and all(
            number(s.get("p95_kpa"))
            and s["p95_kpa"] >= 0
            and number(s.get("ratio"))
            and s["ratio"] >= 0
            and type(s.get("over_limit")) is bool
            for s in spots
        )
        and number(peak)
        and peak == max((s["p95_kpa"] for s in spots), default=0)
        and number(ratio)
        and ratio == max((s["ratio"] for s in spots), default=0)
    )
    require(valid, "missing_pressure_evidence")
    require(
        number(peak)
        and peak >= 0
        and number(ratio)
        and 0 <= ratio <= 1
        and isinstance(spots, list)
        and all(
            s.get("over_limit") is False
            and number(s.get("ratio"))
            and 0 <= s["ratio"] <= 1
            for s in spots
        ),
        "comfort",
    )
    require((run.get("check") or {}).get("review_required") is False, "review_required")
    require(check["rest_review"].get("review_count") == 0, "rest_review")
    return {
        "stop": run.get("stopped"),
        "simulated_seconds": elapsed,
        "wall_seconds": run.get("wall_seconds"),
        "seams": seams,
        "peak_p95_kpa": peak,
        "worst_ratio": ratio,
        "pressure_alerts": [
            {
                "zone": s.get("zone"),
                "cause": s.get("cause"),
                "p95_kpa": s.get("p95_kpa"),
            }
            for s in spots or []
            if s.get("over_limit") or (s.get("ratio") or 0) > 1
        ],
        "strain_alerts": check["strain_over_limit"],
        "side_fins": check["side_fins"],
        "blockers": blockers,
    }


def compare_drapes(rows):
    """Never treat a missing, moving or rejected trial as a successful placement."""
    arms = [r["degrees"] for r in rows]
    if not arms or arms[0] != 0 or len(rows) < 3 or arms[1] <= 0 or arms[2] != -arms[1]:
        raise ValueError("Expected control, positive and matching negative pitch")
    if any(a != 0 for a in arms[3:]):
        raise ValueError("Only repeat controls after the opposite trials")
    if any(
        r.get("error")
        or not r.get("rest_digest")
        or r["rest_digest"] != rows[0].get("rest_digest")
        or not number(r.get("peak_p95_kpa"))
        or r.get("stop") != "at rest"
        or set(r["blockers"]).intersection(
            {
                "assembly",
                "moving",
                "incomplete",
                "inside_body",
                "missing_pressure_evidence",
                "unverified_backend",
                "unverified_ramp",
            }
        )
        for r in rows
    ):
        return {"status": "incomplete", "peak_span_kpa": None, "control_span_kpa": None}
    peaks = [r["peak_p95_kpa"] for r in rows]
    controls = [p for a, p in zip(arms, peaks) if a == 0]
    return {
        "status": "rejected" if any(r["blockers"] for r in rows) else "needs_review",
        "peak_span_kpa": round(max(peaks[:3]) - min(peaks[:3]), 3),
        "control_span_kpa": round(max(controls) - min(controls), 3)
        if len(controls) > 1
        else None,
        "peak_delta_from_control_kpa": [round(p - peaks[0], 3) for p in peaks],
    }


def verify_motion(original, edit, motion, panel, degrees):
    dz = motion["hem_midpoint_delta_world_cm"][2]
    if (
        motion.get("panel") != panel
        or not number(motion.get("degrees"))
        or motion["degrees"] != degrees
        or motion.get("rest_changed") is not False
        or not number(dz)
        or dz * degrees <= 0
        or edit["fields"]["placement"] == original["placement"]
    ):
        raise ValueError("Unverified pitch intervention")


def trial(cli, project, dest, panel, degrees, seconds, expected):
    dest.mkdir(mode=0o700)
    row = {"degrees": degrees}
    try:
        with tempfile.TemporaryDirectory(dir=dest) as work:
            copy = Path(shutil.copyfile(project, Path(work) / "input.fcraft"))
            if digest(copy) != expected:
                raise ValueError("Input changed")
            transcript = []

            def call(tool, **kw):
                transcript.append(
                    {
                        "jsonrpc": "2.0",
                        "id": len(transcript) + 1,
                        "method": "tools/call",
                        "params": {"name": tool, "arguments": kw},
                    }
                )
                store(dest / "requests.json", transcript)
                proc.stdin.write(json.dumps(transcript[-1]) + "\n")
                proc.stdin.flush()
                response = json.loads(proc.stdout.readline())
                if response.get("id") != len(transcript):
                    raise ValueError("Unexpected response id")
                result = response["result"]
                text = result["content"][0]["text"]
                if result.get("isError"):
                    raise ValueError(f"{tool}: {text[:500]}")
                return text if tool in ("command_run", "edit") else json.loads(text)

            cmd = [
                str(cli),
                "mcp",
                "--headless",
                "--project",
                str(copy),
                "--documents",
                work,
                "--sim-seconds",
                str(seconds),
            ]
            env = dict(os.environ, RAYON_NUM_THREADS="2", FASHIONCRAFT_DATA_DIR=work)
            with subprocess.Popen(
                cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env
            ) as proc:
                before = call("preview_refit")
                original = call("piece_detail", piece=panel)["placement"][
                    "arrange_fields"
                ]
                if degrees:
                    preview = call(
                        "preview_refit",
                        sleeve_pitch={"panel": panel, "degrees": degrees},
                    )
                    row["motion"] = preview["placement_trial"]
                    edit = preview["edit_if_accepted"]
                    verify_motion(original, edit, row["motion"], panel, degrees)
                else:
                    edit = {"op": "Arrange", "fields": original}
                if (
                    edit["op"] != "Arrange"
                    or edit["fields"]["panel"] != panel
                    or edit["fields"].get("wrap") != original.get("wrap")
                ):
                    raise ValueError("Not a placement-only edit")
                row["edit"] = call("edit", **edit)
                row["reset"] = call("command_run", key="simulation.reset")
                if (
                    call("preview_refit") != before
                    or call("piece_detail", piece=panel)["placement"]["arrange_fields"]
                    != edit["fields"]
                ):
                    raise ValueError("Rest walk or requested placement changed")
                store(dest / "rest.json", before)
                row["rest_digest"] = digest(dest / "rest.json")
                run = call("simulate", until_settled=True)
                store(dest / "simulate.json", run)
                check = call("check_garment", details=True)
                store(dest / "check.json", check)
                row.update(summarize(run, check))
                proc.stdin.close()
                if proc.wait():
                    raise ValueError("Headless worker failed")
    except (OSError, ValueError, TypeError, KeyError, IndexError) as err:
        row.update(
            error=str(err)[:600] or type(err).__name__, blockers=["failed_trial"]
        )
    store(dest / "result.json", row)
    return row


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("project", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--panel", default="sleeve-right")
    p.add_argument("--degrees", type=float, default=1.0)
    p.add_argument("--seconds", type=float, default=6.0)
    p.add_argument("--repeat-control", action="store_true")
    p.add_argument("--cli", type=Path, default=Path("target/debug/fashioncraft-cli"))
    a = p.parse_args()
    if not (
        0.1 <= a.degrees <= 5
        and 0.1 <= a.seconds <= 30
        and a.project.suffix == ".fcraft"
    ):
        p.error("Choose .fcraft, positive pitch 0.1–5° and 0.1–30 simulated seconds")
    cli = a.cli.resolve(strict=True)
    project = a.project.resolve(strict=True)
    report = {
        "schema": "fashioncraft.placement-trials/1",
        "project_sha256": digest(project),
        "cli_sha256": digest(cli),
        "panel": a.panel,
        "budget_seconds": a.seconds,
        "applied": False,
        "visual_score": None,
        "runs": [],
    }
    a.out.mkdir(mode=0o700, exist_ok=False)
    schedule = [0, a.degrees, -a.degrees] + ([0] if a.repeat_control else [])
    for index, degrees in enumerate(schedule):
        if digest(cli) != report["cli_sha256"]:
            raise RuntimeError("Executable changed during experiment")
        row = trial(
            cli,
            project,
            a.out / str(index),
            a.panel,
            degrees,
            a.seconds,
            report["project_sha256"],
        )
        report["runs"].append(row)
        print(index, degrees, row.get("peak_p95_kpa"), row["blockers"], flush=True)
    report.update(compare_drapes(report["runs"]))
    store(a.out / "report.json", report)
    print(report["status"])
    return 0 if report["status"] == "needs_review" else 1


if __name__ == "__main__":
    raise SystemExit(main())
