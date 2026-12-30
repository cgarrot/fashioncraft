"""Offline diagnostic for the unposed PAF mannequin, not a generic fit certificate.

Read only trusted local trial archives. Select each outermost compact cloth island by
geometry, not by serialized mesh indices. Confirm the inferred bands visually.
"""
import argparse
import json
from zipfile import ZipFile

import numpy as np


def islands(count, triangles):
    if not triangles.size or triangles.max() >= count:
        raise ValueError('Invalid mesh')
    parent = np.arange(count)
    for _ in range(64):
        previous = parent.copy()
        low = parent[triangles].min(axis=1)
        for column in triangles.T:
            np.minimum.at(parent, column, low)
        parent = parent[parent]
        if np.array_equal(parent, previous):
            return [np.flatnonzero(parent == key) for key in np.unique(parent)]
    raise ValueError('Mesh islands did not converge')


def reach(points, groups, marks):
    result = {}
    for side, sign in [('l', 1), ('r', -1)]:
        wrist = np.array(marks[f'joint-{side}-hand'])
        elbow = np.array(marks[f'joint-{side}-elbow'])
        axis = wrist - elbow
        length = np.linalg.norm(axis)
        if not 0.1 < length < 0.5 or sign * wrist[0] <= 0:
            raise ValueError('Unsupported avatar frame')
        axis /= length
        # This specific shell has one compact band beyond each elbow.
        options = [points[index] for index in groups if len(index) >= 6
                   and sign * points[index, 0].mean() > sign * elbow[0]
                   and np.linalg.norm(np.ptp(points[index], axis=0)) < 0.27]
        if len(options) != 1:
            raise ValueError('Cuff island missing or ambiguous; inspect the drape')
        band = options[0]
        along = (wrist - band) @ axis
        delta = wrist - band.mean(axis=0)
        # The occupied envelope, not the inner opening or band perimeter.
        # Sample half a turn in the plane normal to the forearm, independent
        # of camera framing. Never materialize a quadratic pair-distance array.
        radial = np.cross(axis, np.eye(3)[np.argmin(np.abs(axis))])
        radial /= np.linalg.norm(radial)
        tangent = np.cross(axis, radial)
        angles = np.arange(180) * np.pi / 180
        u, v = (band - wrist) @ radial, (band - wrist) @ tangent
        spans = []
        margin = float('inf')
        for a in angles:
            projection = u * np.cos(a) + v * np.sin(a)
            spans.append(np.ptp(projection))
            margin = min(margin, projection.max(), -projection.min())
        result['wearer_left' if sign == 1 else 'wearer_right'] = {
            'transverse_envelope_min_max_cm': [round(float(100 * x), 2) for x in (min(spans), max(spans))],
            'axis_to_convex_envelope_margin_cm': round(float(100 * margin), 2),
            'band_center_short_cm': round(float(100 * along.mean()), 2),
            'furthest_vertex_short_cm': round(float(100 * along.min()), 2),
            'band_axis_offset_cm': round(float(100 * np.linalg.norm(delta - axis * along.mean())), 2),
        }
    return result


def inspect(path):
    with ZipFile(path) as archive:
        def read(name):
            if archive.getinfo(name).file_size > 8 * 1024 * 1024:
                raise ValueError('Not a small trial archive')
            return archive.read(name)
        template = json.loads(read('project.json'))['template']
        if not {'cuff-right', 'cuff-left'} <= {p['id'] for p in template['panels']}:
            raise ValueError('Expected paired jacket cuffs')
        names = [name for name in archive.namelist() if name.endswith('.measurements.json')]
        if len(names) != 1:
            raise ValueError('Expected one mannequin measurement record')
        marks = json.loads(read(names[0]))['landmarks']
        state = json.loads(read('cache/state.json'))
        points = np.frombuffer(read('cache/x.f64'), dtype='<f8').reshape(-1, 3)
        faces = np.frombuffer(read('cache/triangles.u32'), dtype='<u4').reshape(-1, 3)
        if not np.isfinite(points).all() or len(points) != state['vertex_count'] or not state['time_s'] > 0:
            raise ValueError('Invalid or undraped state')
        groups = islands(len(points), faces)
        if len(groups) != len(template['panels']):
            raise ValueError('Expected one island per panel')
        return {'time_s': round(state['time_s'], 3), 'bands': reach(points, groups, marks),
                'note': 'Rest-pose landmarks only. Positive is short of wrist along forearm. Inferred band vertex mean, not a pattern correction.'}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive')
    print(json.dumps(inspect(parser.parse_args().archive), indent=2))
