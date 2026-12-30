import copy
import unittest
from trial import diagnostic, sleeve_review


class TrialTests(unittest.TestCase):
    def setUp(self):
        self.run = dict(stopped='after the seconds given', simulated_seconds=2.3,
                        wall_seconds=70, seam_ramp=[.25, .6, 1], seams={'closed': 26}, problem=None)
        self.check = dict(seams={'total': 26, 'open': []}, inside_body=[], problems=[],
                          strain_over_limit=[], pressure_over_limit=[], pressure_measured=True,
                          ok=True, simulated=True, settling={'settled': True}, comfort={})

    def test_sleeve_asymmetry_is_not_a_seam_gap_or_cuff_intake(self):
        preview = {'panels': {
            'sleeve-left': {'edge_cm': {'raglan-front': 35.2, 'raglan-back': 37, 'hem': 36.5}},
            'cuff-left': {'edge_cm': {'attach': 31, 'free': 29}},
            'sleeve-right': {'edge_cm': {'hem': 32}},
        }}
        sides = sleeve_review(preview)['panel_sides']
        self.assertEqual(sides['left']['back_minus_front_cm'], 1.8)
        self.assertEqual(sides['left']['hem_minus_attach_cm'], 5.5)
        self.assertEqual(sides['left']['free_opening_cm'], 29)
        self.assertEqual(sides['right']['free_opening_cm'], 32)
        self.assertIsNone(sides['right']['hem_minus_attach_cm'])
        self.assertIsNone(sides['right']['back_minus_front_cm'])
        preview['panels']['cuff-right'] = {'edge_cm': {}}
        self.assertIsNone(sleeve_review(preview)['panel_sides']['right']['free_opening_cm'])

    def test_even_a_clean_snapshot_is_not_visual_evidence(self):
        report = diagnostic(self.run, self.check)
        self.assertEqual(report['status'], 'needs_review')
        self.assertIsNone(report['visual_score'])
        self.assertFalse(report['applied'])

    def test_incomplete_or_failed_runs_cannot_win(self):
        for change in (dict(stopped='at the wall-clock cap'), dict(simulated_seconds=0),
                       dict(seam_ramp=[.25, .6]), dict(problem='initial intersection')):
            self.assertEqual(diagnostic(self.run | change, self.check)['status'], 'rejected')
        for change in (dict(pressure_measured=False), dict(inside_body=['hood']),
                       dict(strain_over_limit=['hood']), dict(settling={'settled': False})):
            self.assertEqual(diagnostic(self.run, self.check | change)['status'], 'rejected')

    def test_crown_gap_is_localized_without_modifying_input(self):
        check = copy.deepcopy(self.check)
        check['seams']['open'].append({'seam': 'hood-crown', 'gap_mm': 16})
        report = diagnostic(self.run, check)
        self.assertEqual(report['open_mm'], {'hood-crown': 16})
        self.assertIn('open_seams', report['blockers'])
        self.assertEqual(len(check['seams']['open']), 1)
