import base64
import json
import os
import tempfile
import unittest
from pathlib import Path

from visual_gallery import pack


class Gallery(unittest.TestCase):
    def test_numeric_only_shared_scene(self):
        with tempfile.TemporaryDirectory() as d:
            src = Path(d) / "private-sample.obj"
            out = Path(d) / "review.html"
            src.write_text(
                "# FashionCraft visual preview; metres\nv 0 0 0\nv 1 0 0\nv 0 1 0\ng </script>private\nf 1/1 2/2 3/3\n"
            )
            pack([src, src], out)
            if os.name == "posix":
                self.assertEqual(out.stat().st_mode & 0o077, 0)
            page = out.read_text()
            self.assertNotIn("private-sample", page)
            self.assertNotIn("</script>private", page)
            self.assertIn("default-src 'none'", page)
            data = json.loads(page.split("const variants=")[1].split(".map(")[0])
            self.assertEqual(len(data), 2)
            self.assertEqual(len(base64.b64decode(data[0][0])), 36)
            self.assertEqual(len(base64.b64decode(data[0][1])), 12)
            with self.assertRaises(FileExistsError):
                pack([src], out)
            self.assertEqual(out.read_text(), page)

    def test_invalid_geometry(self):
        with tempfile.TemporaryDirectory() as d:
            src = Path(d) / "test.obj"
            out = Path(d) / "review.html"
            for bad in ["v nan 0 0", "f 1 2 4", "f 1 1 1", "mtllib arbitrary"]:
                src.write_text(
                    "# FashionCraft visual preview; metres\nv 0 0 0\nv 1 0 0\nv 0 1 0\n"
                    + bad
                )
                with self.assertRaises(ValueError):
                    pack([src], out)
                self.assertFalse(out.exists())
