import unittest
import numpy as np
from wrist_reach import islands, reach


class WristTests(unittest.TestCase):
    def test_components_are_not_assumed_contiguous(self):
        faces = np.array([[1, 3, 5], [2, 4, 6], [0, 6, 2]])
        self.assertEqual([x.tolist() for x in islands(7, faces)], [[0, 2, 4, 6], [1, 3, 5]])
        with self.assertRaises(ValueError):
            islands(6, faces)

    def test_short_and_long_are_signed_and_ambiguous_is_rejected(self):
        marks = {'joint-l-hand': [.5, 1, 0], 'joint-l-elbow': [.25, 1, 0],
                 'joint-r-hand': [-.5, 1, 0], 'joint-r-elbow': [-.25, 1, 0]}
        p = np.array([[.4, 1, 0]] * 6 + [[-.52, 1, 0]] * 6)
        g = [np.arange(6), np.arange(6, 12)]
        p[:6, 1] += [-.03, .03, -.03, .03, 0, 0]
        p[:6, 2] += [-.04, -.04, .04, .04, 0, 0]
        r = reach(p, g, marks)
        self.assertEqual(r['wearer_left']['transverse_envelope_min_max_cm'], [6., 10.])
        self.assertEqual(r['wearer_left']['axis_to_convex_envelope_margin_cm'], 3.)
        p[:6, 1] += .04
        self.assertEqual(reach(p, g, marks)['wearer_left']['axis_to_convex_envelope_margin_cm'], -1.)
        self.assertEqual(r['wearer_left']['band_center_short_cm'], 10)
        self.assertEqual(r['wearer_right']['band_center_short_cm'], -2)
        with self.assertRaises(ValueError):
            reach(p, g + [g[0]], marks)
