"""Run one isolated CPU jacket trial. Only an explicit --save-sample writes a project.

python3 trial.py SPEC.json NEW_DIRECTORY --seconds 2.3 [--reference CASE.json]
This is a diagnostic: no comparison score and no automatic project replacement.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess


def sleeve_review(preview):
    """Keep raglan pairing, band intake and open circumference distinct."""
    panels = preview['panels']
    def edge(panel, name):
        return panels.get(panel, {}).get('edge_cm', {}).get(name)

    def delta(a, b):
        return None if a is None or b is None else round(a - b, 1)

    result = {}
    for side in ('left', 'right'):
        sleeve, cuff = 'sleeve-' + side, 'cuff-' + side
        if sleeve not in panels:
            continue
        hem, attach = edge(sleeve, 'hem'), edge(cuff, 'attach')
        front = edge(sleeve, 'raglan-front')
        back = edge(sleeve, 'raglan-back')
        result[side] = {
            'raglan_front_cm': front, 'raglan_back_cm': back,
            'back_minus_front_cm': delta(back, front),
            'sleeve_hem_cm': hem, 'band_attach_cm': attach,
            'hem_minus_attach_cm': delta(hem, attach),
            'free_opening_cm': edge(cuff, 'free') if cuff in panels else hem,
        }
    return {'panel_sides': result, 'basis': 'Rounded rest edges, not worn reach, elastic tension or hand clearance.'}


def diagnostic(built, check):
    seams = check['seams']
    gaps = {r['seam']: r['gap_mm'] for r in seams['open']}
    reasons = []
    if (built.get('stopped') not in ('at rest', 'after the seconds given') or
            built.get('problem') is not None or not built.get('simulated_seconds', 0) > 0):
        reasons.append('incomplete_run')
    if not built.get('seam_ramp') or built['seam_ramp'][-1] != 1:
        reasons.append('unverified_ramp')
    if not seams['total'] or gaps or built['seams']['closed'] != seams['total']:
        reasons.append('open_seams')
    for key in ('pressure_over_limit', 'strain_over_limit', 'inside_body', 'problems'):
        if check.get(key) != []:
            reasons.append(key)
    if check['settling'].get('settled') is not True:
        reasons.append('moving')
    if not all(check.get(field) is True for field in ('ok', 'simulated', 'pressure_measured')):
        reasons.append('fit_not_verified')
    return {'schema': 'fashioncraft.jacket-trial/1', 'stop': built['stopped'],
            'simulation_seconds': built['simulated_seconds'], 'wall_seconds': built['wall_seconds'],
            'open_mm': gaps, 'seam_count': seams['total'], 'settling': check['settling'],
            'peak_zone_p95_kpa': check['comfort'].get('peak_p95_kpa'),
            'hotspots': [{'piece': r['piece'], 'cause': r.get('cause'), 'p95_kpa': r['p95_kpa']}
                         for r in check['pressure_over_limit'][:5]],
            'blockers': reasons, 'status': 'rejected' if reasons else 'needs_review',
            'visual_score': None, 'applied': False}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('spec', type=Path)
    p.add_argument('out', type=Path)
    p.add_argument('--cli', type=Path, default=Path('target/debug/fashioncraft-cli'))
    p.add_argument('--reference', type=Path)
    p.add_argument('--seconds', type=float, default=2.3)
    p.add_argument('--save-sample', action='store_true')
    args = p.parse_args()
    if not 0.1 <= args.seconds <= 30 or not math.isfinite(args.seconds):
        p.error('Choose 0.1 to 30 simulation seconds')
    spec = json.loads(args.spec.read_text())
    if spec.get('kind') != 'jacket' or 'mode' in spec:
        p.error('Expected a standalone jacket spec, without mode')
    out = args.out.resolve()
    out.mkdir(mode=0o700, exist_ok=False)
    env = dict(os.environ, RAYON_NUM_THREADS='2', FASHIONCRAFT_DATA_DIR=str(out / 'session'))
    if args.reference:
        env['FASHIONCRAFT_REFERENCE_CASE'] = str(args.reference.resolve(strict=True))
    cli = args.cli.resolve(strict=True)
    command = [str(cli), 'mcp', '--headless', '--documents', str(out), '--sim-seconds', str(args.seconds)]
    def store(name, value):
        (out / (name + '.json')).write_text(json.dumps(value, indent=2, allow_nan=False) + '\n')
    store('spec', spec)
    with subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        def call(name, arguments):
            request = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                       'params': {'name': name, 'arguments': arguments}}
            proc.stdin.write(json.dumps(request) + '\n')
            proc.stdin.flush()
            response = json.loads(proc.stdout.readline())
            result = response['result']
            text = result['content'][0]['text']
            if result.get('isError'):
                store('error', {'tool': name, 'error': text, 'visual_score': None})
                raise RuntimeError(text)
            value = text if name == 'save_project' else json.loads(text)
            store(name, value)
            return value
        if args.reference:
            call('reference_case', {})
        preview = call('preview_pattern', spec)
        call('walk_seams', spec)
        built = call('garment_spec', spec)
        report = diagnostic(built, call('check_garment', {'details': True}))
        report['sleeve_review'] = sleeve_review(preview)
        report['cli_sha256'] = hashlib.sha256(cli.read_bytes()).hexdigest()
        report['spec_sha256'] = hashlib.sha256((out / 'spec.json').read_bytes()).hexdigest()
        store('report', report)
        if args.save_sample and 'incomplete_run' not in report['blockers']:
            call('save_project', {'name': 'Exploratory.fcraft', 'overwrite': False})
        proc.stdin.close()
        if proc.wait():
            raise RuntimeError('Headless worker failed')
    print(json.dumps(report, indent=2))
    return 1 if report['blockers'] else 0


if __name__ == '__main__':
    raise SystemExit(main())
