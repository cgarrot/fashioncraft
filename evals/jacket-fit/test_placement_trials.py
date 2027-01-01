import unittest

from placement_trials import compare_drapes, summarize, verify_motion


def sample(angle=0, peak=0.5):
    run = {
        "execution": "headless_cpu",
        "gpu_requested": False,
        "simulated_seconds": 3.0,
        "wall_seconds": 12.0,
        "stopped": "at rest",
        "problem": None,
        "seam_ramp": [0.25, 0.6, 1.0],
        "seams": {"total": 1, "closed": 1, "open": []},
        "check": {"review_required": False},
    }
    check = {
        "seams": {"total": 1, "open": []},
        "settling": {"settled": True},
        "ok": True,
        "pressure_measured": True,
        "simulated": True,
        "pressure_over_limit": [],
        "strain_over_limit": [],
        "inside_body": [],
        "problems": [],
        "rest_review": {"review_count": 0},
        "side_fins": [],
        "comfort": {
            "zone_weighting": True,
            "hotspots": [{"ratio": peak, "p95_kpa": peak, "over_limit": peak > 1}],
            "peak_p95_kpa": peak,
            "worst_ratio": peak,
        },
    }
    return run, check


def row(angle, peak):
    return dict(degrees=angle, rest_digest="same", **summarize(*sample(angle, peak)))


class Trials(unittest.TestCase):
    def test_intervention(self):
        m = {
            "panel": "right",
            "degrees": 1,
            "rest_changed": False,
            "hem_midpoint_delta_world_cm": [0, 0, 1],
        }
        original = {"placement": [0]}
        edit = {"fields": {"placement": [1]}}
        verify_motion(original, edit, m, "right", 1)
        for field, value in [
            ("degrees", -1),
            ("rest_changed", True),
            ("panel", "left"),
            ("hem_midpoint_delta_world_cm", [0, 0, -1]),
        ]:
            with self.assertRaises(ValueError):
                verify_motion(original, edit, {**m, field: value}, "right", 1)
        with self.assertRaises(ValueError):
            verify_motion(original, {"fields": original}, m, "right", 1)

    def test_missing_pressure_suppresses_spread(self):
        for key in ["spots", "pressure_measured", "simulated"]:
            run, check = sample()
            if key == "spots":
                check["comfort"]["hotspots"] = []
            else:
                check[key] = False
            arm = dict(degrees=1, rest_digest="same", **summarize(run, check))
            report = compare_drapes([row(0, 0.5), arm, row(-1, 0.35)])
            self.assertIsNone(report["peak_span_kpa"])

    def test_control_spread_is_not_a_pitch_effect(self):
        rows = [row(0, 0.5), row(1, 0.7), row(-1, 0.35), row(0, 0.95)]
        report = compare_drapes(rows)
        self.assertEqual("needs_review", report["status"])
        self.assertEqual(0.35, report["peak_span_kpa"])
        self.assertEqual(0.45, report["control_span_kpa"])
        self.assertEqual([0, 0.2, -0.15, 0.45], report["peak_delta_from_control_kpa"])
        self.assertIsNone(compare_drapes(rows[:3])["control_span_kpa"])

    def test_no_best_of_three(self):
        self.assertEqual(
            "rejected", compare_drapes([row(0, 0.5), row(1, 2), row(-1, 0.2)])["status"]
        )
        run, check = sample()
        check["comfort"]["hotspots"] = [
            {"zone": "axilla", "over_limit": True, "ratio": 1.0}
        ]
        self.assertIn("comfort", summarize(run, check)["blockers"])
        check["comfort"] = None
        self.assertIn("comfort", summarize(run, check)["blockers"])

    def test_incomplete_arm_disables_comparison(self):
        for extra in [
            {"error": "OGC"},
            {"rest_digest": "different"},
            {"stop": "cap"},
            {"peak_p95_kpa": None},
            {"blockers": ["assembly"]},
        ]:
            arm = row(-1, 0.3)
            arm.update(extra)
            result = compare_drapes([row(0, 0.5), row(1, 0.6), arm])
            self.assertEqual("incomplete", result["status"])
            self.assertIsNone(result["peak_span_kpa"])
        with self.assertRaises(ValueError):
            compare_drapes([row(0, 0.5), row(1, 0.6), row(-2, 0.6)])

    def test_no_fallback_to_coarse_ok(self):
        for key, value in [
            ("pressure_measured", False),
            ("inside_body", [{}]),
            ("strain_over_limit", [{}]),
            ("settling", {"settled": False}),
            ("rest_review", {"review_count": 2}),
        ]:
            run, check = sample()
            check[key] = value
            self.assertTrue(summarize(run, check)["blockers"], key)
        for key, value in [
            ("execution", "studio"),
            ("seam_ramp", None),
            ("simulated_seconds", 0),
            ("stopped", "at the wall-clock cap"),
            ("check", {}),
        ]:
            run, check = sample()
            run[key] = value
            self.assertTrue(summarize(run, check)["blockers"], key)
