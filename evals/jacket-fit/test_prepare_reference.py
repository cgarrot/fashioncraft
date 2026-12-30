"""CPU controls: python3 -B -m unittest discover -s evals/jacket-fit -p test_prepare_reference.py"""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import numpy as np
from PIL import Image, ImageDraw

import prepare_reference as ref


def cutout():
    image = Image.new("RGB", (160, 128), "white")
    draw = ImageDraw.Draw(image)
    draw.rectangle((48, 16, 111, 111), fill="navy")
    draw.rectangle((16, 32, 143, 55), fill="navy")
    draw.rectangle((72, 24, 87, 39), fill="white")
    draw.rectangle((1, 1, 3, 3), fill="black")  # unrelated speck
    return image


class EvidenceTests(unittest.TestCase):
    def test_pixel_extrema_profile_and_concave_contour(self):
        view, mask = ref.prepare_view(cutout())
        self.assertEqual(view["status"], "ok")
        self.assertEqual(view["method"], "cpu_white_background")
        self.assertEqual(view["bbox_xyxy"], [16, 16, 143, 111])
        self.assertEqual(view["extrema_px"], {"top": [48, 16], "bottom": [48, 111],
                                             "left": [16, 32], "right": [143, 32]})
        self.assertEqual(view["area_px"], 64 * 96 + 64 * 24 - 16 * 16)
        self.assertFalse(mask[2, 2])
        self.assertFalse(mask[30, 80])
        self.assertIn([48, 56], view["contour_px"])
        self.assertTrue(all(mask[y, x] for x, y in view["contour_px"]))
        rows = [r for r in view["width_profile"] if 32 <= r["y_px"] <= 39]
        self.assertTrue(rows)
        for row in rows:
            self.assertEqual((row["left_px"], row["right_px"]), (16, 143))
            self.assertEqual((row["width_px"], row["foreground_px"]), (128, 112))

    def test_invalid_cutouts_do_not_create_geometry(self):
        two = cutout()
        ImageDraw.Draw(two).rectangle((120, 64, 154, 120), fill="black")
        clipped = cutout()
        ImageDraw.Draw(clipped).rectangle((0, 40, 16, 44), fill="black")
        for image, reason in [(two, "multiple_components"), (clipped, "touches_frame"),
                              (Image.new("L", (100, 100), 255), "empty_mask"),
                              (Image.new("L", (100, 100), 80), "nonwhite_border")]:
            with self.subTest(reason=reason):
                view, mask = ref.prepare_view(image)
                self.assertIsNone(mask)
                self.assertEqual(view["status"], "needs_input")
                self.assertIn(reason, view["quality_flags"])
                self.assertIsNone(view["bbox_xyxy"])
                self.assertFalse(view["width_profile"] or view["extrema_px"] or view["contour_px"])

    def test_reject_bad_proposals_without_inference(self):
        self.assertEqual(ref.parse_box("[50,100,900,1000]", (200, 300)), [10, 30, 180, 300])
        fenced = '```json\n[{"bbox_2d":[50,100,900,1000],"label":"item"}]\n```'
        self.assertEqual(ref.parse_box(fenced, (200, 300)), [10, 30, 180, 300])
        for text in ("", "{}", "[{\"bbox_2d\":[1,2,3,4]},{}]","untrusted [0,0,1,1]",  "[true,0,9,9]", "[0,0,1001,500]", "[50,0,10,90]", "[0,1,1,1]"):
            with self.assertRaises(ValueError):
                ref.parse_box(text, (100, 200))
        image = cutout()
        baseline, valid = ref.prepare_view(image)
        mismatch = np.zeros_like(valid)
        mismatch[50:95, 10:60] = True
        for proposal in (None, valid.T, np.zeros_like(valid), np.ones_like(valid),
                         np.full(valid.shape, np.nan), mismatch):
            view, mask = ref.prepare_view(image, proposal, gpu=True)
            self.assertIn("cpu_fallback", view["quality_flags"])
            self.assertEqual(view["method"], baseline["method"])
            np.testing.assert_array_equal(mask, valid)

    def test_global_agreement_cannot_hide_a_lost_opening(self):
        _, proxy = ref.prepare_view(cutout())
        np.testing.assert_array_equal(ref.checked_prediction(proxy, proxy), proxy)
        filled = proxy.copy()
        filled[24:40, 72:88] = True
        self.assertGreater(proxy.sum() / filled.sum(), 0.96)
        with self.assertRaisesRegex(ref.BadMask, "gpu_local_disagreement"):
            ref.checked_prediction(filled, proxy)

    def test_sample_limits_on_jagged_edges(self):
        mask = np.zeros((3000, 256), dtype=bool)
        mask[10:-10, 12:-12] = True
        mask[10:-10:2, 11] = True
        evidence = ref.geometry(mask)
        self.assertEqual(len(evidence["contour_px"]), 512)
        self.assertEqual(len(evidence["width_profile"]), 65)
        self.assertLess(len(json.dumps([evidence, evidence])), 128 * 1024)


class CliTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.front = self.root / "unpublished-source-name.jpg"
        self.back = self.root / "other.jpg"
        cutout().save(self.front, quality=100, subsampling=0)
        exif = Image.Exif()
        exif[274] = 6  # 90 degrees clockwise
        exif[270] = "metadata not for export"
        cutout().save(self.back, quality=100, subsampling=0, exif=exif)

    def invoke(self, out):
        return subprocess.run([sys.executable, "-B", ref.__file__, "--front", self.front,
                               "--back", self.back, "--out", self.root / out],
                              capture_output=True, timeout=15)

    def test_cpu_round_trip_determinism_and_artifacts(self):
        run = self.invoke("first")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stderr, b"")
        self.assertEqual(run.stdout, self.invoke("second").stdout)
        out = self.root / "first"
        self.assertEqual(run.stdout, (out / "case.json").read_bytes())
        self.assertLessEqual(len(run.stdout), 128 * 1024)
        self.assertNotIn(self.front.name.encode(), run.stdout)
        self.assertNotIn(str(self.root).encode(), run.stdout)
        case = json.loads(run.stdout)
        self.assertEqual(case["schema"], "fashioncraft.reference-case/1")
        self.assertEqual(case["scale_status"], "unknown")
        self.assertTrue(case["independent_of_candidate"])
        self.assertEqual(case["independent_validation"], "not_reviewed")
        self.assertEqual(set(case["views"]), {"front", "back"})
        for name, size, bbox in [("front", (160, 128), [16, 16, 143, 111]),
                                 ("back", (128, 160), [16, 16, 111, 143])]:
            view = case["views"][name]
            self.assertEqual(view["status"], "ok")
            self.assertEqual((view["width_px"], view["height_px"]), size)
            self.assertEqual(view["bbox_xyxy"], bbox)
            with Image.open(out / f"{name}-crop.png") as crop:
                self.assertEqual(crop.size, (bbox[2] - bbox[0] + 1, bbox[3] - bbox[1] + 1))
                self.assertFalse(crop.getexif())
            with Image.open(out / f"{name}-overlay.png") as overlay:
                self.assertEqual(overlay.size, size)
                for xy in view["extrema_px"].values():
                    self.assertEqual(overlay.getpixel(tuple(xy)), (255, 0, 0))
        with Image.open(out / "front-mask.png") as mask:
            self.assertFalse(mask.getpixel((80, 30)))
            self.assertTrue(mask.getpixel((80, 50)))
        self.assertNotEqual(self.invoke("first").returncode, 0)
        self.assertEqual(run.stdout, (out / "case.json").read_bytes())

    def test_per_view_failure_and_bad_jpeg(self):
        Image.new("RGB", (96, 96), "white").save(self.back)
        run = self.invoke("partial")
        self.assertEqual(run.returncode, 0, run.stderr)
        views = json.loads(run.stdout)["views"]
        self.assertEqual(views["front"]["status"], "ok")
        self.assertEqual(views["back"]["status"], "needs_input")
        self.assertFalse(list((self.root / "partial").glob("back-*")))
        self.front.write_bytes(b"not a jpeg")
        run = self.invoke("bad")
        self.assertNotEqual(run.returncode, 0)
        self.assertFalse(run.stdout)
        self.assertNotIn(self.front.name.encode(), run.stderr)
        self.assertFalse((self.root / "bad").exists())


if __name__ == "__main__":
    unittest.main()
