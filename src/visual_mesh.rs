//! Transient, CPU-only presentation geometry. Never use these triangles for
//! simulation, contact, measurements or pattern output. Rebuild on remesh.
//!
//! Each refinement splits a triangle into four with one shared midpoint per
//! indexed edge. Evaluating the midpoint bindings in creation order gives
//! dyadic barycentric interpolation without a spatial search or UV welding.

use crate::garment::CompiledGarment;
use glam::{DVec2, DVec3};
use std::collections::HashMap;

pub const MAX_LEVEL: u8 = 4;
pub const MAX_VERTICES: usize = 500_000;
pub const MAX_TRIANGLES: usize = 1_000_000;

struct Split {
    edge: [usize; 2],
    first: usize,
    // Opposite corner across an interior edge. None locks the linear midpoint.
    second: Option<usize>,
}

impl Split {
    fn evaluate(&self, x: &[DVec3], smooth: bool) -> DVec3 {
        let [a, b] = self.edge.map(|i| x[i]);
        let mid = a * 0.5 + b * 0.5;
        let Some(other) = self.second.filter(|_| smooth) else {
            return mid;
        };
        // Pull slightly into a fold along the bisector of the two in-face
        // directions perpendicular to the edge. On a flat patch they cancel,
        // even for unequal triangles. Bound the offset by 1/8 of the shortest
        // of the edge and its two altitudes; collapsed faces give zero pull.
        let axis = (b - a).normalize_or_zero();
        let side = |i: usize| {
            let d = x[i] - mid;
            d - axis * axis.dot(d)
        };
        let (u, v) = (side(self.first), side(other));
        let scale = a.distance(b).min(u.length()).min(v.length());
        mid + (u.normalize_or_zero() + v.normalize_or_zero()) * (scale / 16.0)
    }
}

/// Bindings and topology for one immutable compiled garment. Physical vertices
/// are the unchanged prefix of both the UVs and each evaluated position array.
pub struct VisualMesh<'a> {
    source: &'a CompiledGarment,
    factor: usize,
    uv: Vec<DVec2>,
    triangles: Vec<[usize; 3]>,
    splits: Vec<Split>,
}

impl<'a> VisualMesh<'a> {
    /// Level zero is the original triangulation. Refuse excessive refinement
    /// rather than silently changing the requested resolution.
    pub fn new(source: &'a CompiledGarment, level: u8) -> Result<Self, String> {
        if level > MAX_LEVEL {
            return Err(format!("Visual level must be in 0..={MAX_LEVEL}"));
        }
        let mesh = &source.mesh;
        let factor = 4usize.pow(level.into());
        if mesh.triangles.is_empty() {
            return Err("No garment triangles to preview".into());
        }
        if mesh.triangles.len() > MAX_TRIANGLES / factor {
            return Err(format!(
                "Visual mesh exceeds {MAX_TRIANGLES} triangles; reduce the level"
            ));
        }
        if mesh.uv.len() > MAX_VERTICES || mesh.uv.iter().any(|p| !p.is_finite()) {
            return Err(format!(
                "Expected at most {MAX_VERTICES} finite material UVs"
            ));
        }
        let mut triangles = Vec::with_capacity(mesh.triangles.len());
        let mut next_vertex = 0;
        for panel in &source.panels {
            if panel.vertices.start != next_vertex
                || panel.vertices.end > mesh.uv.len()
                || panel.vertices.is_empty()
                || panel.triangles.start != triangles.len()
                || panel.triangles.end > mesh.triangles.len()
                || panel.triangles.is_empty()
            {
                return Err(format!("Invalid mesh ranges for panel {}", panel.id));
            }
            for t in &mesh.triangles[panel.triangles.clone()] {
                let [a, b, c] = t.vertices;
                if a == b
                    || b == c
                    || c == a
                    || !t.vertices.iter().all(|i| panel.vertices.contains(i))
                {
                    return Err(format!("Invalid triangle in panel {}", panel.id));
                }
                triangles.push(t.vertices);
            }
            next_vertex = panel.vertices.end;
        }
        if next_vertex != mesh.uv.len() || triangles.len() != mesh.triangles.len() {
            return Err("Incomplete compiled panel ranges".into());
        }
        let mut visual = Self {
            source,
            factor,
            uv: mesh.uv.clone(),
            triangles,
            splits: Vec::new(),
        };
        let mut previous_start = 0;
        for _ in 0..level {
            let start = visual.splits.len();
            visual.refine(previous_start)?;
            previous_start = start;
        }
        Ok(visual)
    }

    fn refine(&mut self, previous_start: usize) -> Result<(), String> {
        let base = self.source.mesh.uv.len();
        let start = self.splits.len();
        let key = |a: usize, b: usize| [a.min(b), a.max(b)];
        let mut edges = HashMap::<[usize; 2], usize>::new();
        let mut midpoint = |a, b, opposite| -> Result<usize, String> {
            let edge = key(a, b);
            if let Some(&index) = edges.get(&edge) {
                let split = &mut self.splits[index];
                if split.second.is_some() || split.first == opposite {
                    return Err("Non-manifold or duplicate visual triangle".into());
                }
                split.second = Some(opposite);
                return Ok(base + index);
            }
            if self.uv.len() >= MAX_VERTICES {
                return Err(format!(
                    "Visual mesh exceeds {MAX_VERTICES} vertices; reduce the level"
                ));
            }
            let index = self.splits.len();
            edges.insert(edge, index);
            self.splits.push(Split {
                edge,
                first: opposite,
                second: None,
            });
            self.uv.push(self.uv[a] * 0.5 + self.uv[b] * 0.5);
            Ok(base + index)
        };
        let mut children = Vec::with_capacity(4 * self.triangles.len());
        for &[a, b, c] in &self.triangles {
            let ab = midpoint(a, b, c)?;
            let bc = midpoint(b, c, a)?;
            let ca = midpoint(c, a, b)?;
            children.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
        }
        // Open rims (including holes) already lack a second face. Named
        // chains may also be *internal* seams or folds with cloth on both sides.
        let (old, new) = self.splits.split_at_mut(start);
        let mut lock = |a, b| -> Result<(), String> {
            let &index = edges
                .get(&key(a, b))
                .ok_or("Missing visual boundary edge")?;
            new[index - start].second = None;
            Ok(())
        };
        if start == 0 {
            for panel in &self.source.panels {
                for chain in panel.boundaries.values() {
                    for pair in chain.windows(2) {
                        lock(pair[0], pair[1])?;
                    }
                }
            }
        } else {
            for (i, split) in old.iter().enumerate().skip(previous_start) {
                if split.second.is_none() {
                    for endpoint in split.edge {
                        lock(endpoint, base + i)?;
                    }
                }
            }
        }
        self.triangles = children;
        Ok(())
    }

    /// Panel-local material coordinates in metres, not a packed atlas.
    pub fn uv(&self) -> &[DVec2] {
        &self.uv
    }

    pub fn triangles(&self) -> &[[usize; 3]] {
        &self.triangles
    }

    /// Panel IDs and triangles in original order, with global visual indices.
    pub fn panels(&self) -> impl Iterator<Item = (&str, &[[usize; 3]])> {
        self.source.panels.iter().map(move |p| {
            let range = p.triangles.start * self.factor..p.triangles.end * self.factor;
            (p.id.as_str(), &self.triangles[range])
        })
    }

    /// Evaluate a new frame from the same compiled topology. A position slice
    /// alone cannot identify a same-size remesh. Smoothing is visual only: it
    /// can leave the physical surface and does not guarantee clearance.
    pub fn positions(&self, x: &[DVec3], smooth: bool) -> Result<Vec<DVec3>, String> {
        if x.len() != self.source.mesh.uv.len() || x.iter().any(|p| !p.is_finite()) {
            return Err("Expected one finite position per physical vertex".into());
        }
        let mut out = Vec::with_capacity(self.uv.len());
        out.extend_from_slice(x);
        for split in &self.splits {
            let point = split.evaluate(&out, smooth);
            if !point.is_finite() {
                return Err("Non-finite visual position".into());
            }
            out.push(point);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::garment::GarmentTemplate;
    use glam::DQuat;

    #[test]
    fn shared_midpoints_preserve_winding_uvs_and_separate_sewn_panels() {
        let g = GarmentTemplate::two_panel_demo().compile().unwrap();
        let original = VisualMesh::new(&g, 0).unwrap();
        assert_eq!(original.uv(), g.mesh.uv);
        assert_eq!(
            original.positions(&g.initial_state.x, true).unwrap(),
            g.initial_state.x
        );
        let mesh = VisualMesh::new(&g, 2).unwrap();
        // Rectangular grids (3x4 and 4x7), each axis refined by four.
        assert_eq!(mesh.uv().len(), 13 * 17 + 17 * 29);
        assert_eq!(mesh.triangles().len(), 16 * g.mesh.triangles.len());
        let mut x = vec![DVec3::ZERO; g.mesh.uv.len()];
        x[g.panels[1].vertices.clone()].fill(DVec3::Y);
        let constant = mesh.positions(&x, true).unwrap();
        // Coincident panels in a second frame must still have distinct indices.
        let flat: Vec<_> = g.mesh.uv.iter().map(|uv| uv.extend(0.0)).collect();
        let planar = mesh.positions(&flat, true).unwrap();
        for (i, (id, faces)) in mesh.panels().enumerate() {
            assert_eq!(id, g.panels[i].id);
            assert_eq!(faces.len(), 16 * g.panels[i].triangles.len());
            for face in faces {
                let [a, b, c] = face.map(|v| {
                    assert_eq!(constant[v], DVec3::Y * i as f64);
                    assert!(planar[v].distance(mesh.uv()[v].extend(0.0)) < 1e-12);
                    mesh.uv()[v]
                });
                assert!((b - a).perp_dot(c - a) > 0.0);
            }
        }
    }

    #[test]
    fn reused_bindings_follow_rigid_motion_and_lock_rims_and_named_edges() {
        let mut g = GarmentTemplate::two_panel_demo().compile().unwrap();
        // The first cell's shared diagonal stands in for an internal sewing line.
        g.panels[0].boundaries.insert("join".into(), vec![0, 5]);
        let mesh = VisualMesh::new(&g, 3).unwrap();
        let mut x = g.initial_state.x.clone();
        x[5].z += 0.1;
        let linear = mesh.positions(&x, false).unwrap();
        let rounded = mesh.positions(&x, true).unwrap();
        assert_eq!(&rounded[..x.len()], &x);
        assert!(
            rounded
                .iter()
                .zip(&linear)
                .any(|(a, b)| a.distance(*b) > 1e-5)
        );
        let mut on_join = 0;
        let (_, faces) = mesh.panels().next().unwrap();
        let vertices: std::collections::BTreeSet<_> = faces.iter().flatten().copied().collect();
        for i in vertices {
            let uv = mesh.uv()[i];
            if uv.x == 0.0
                || uv.y == 0.0
                || (uv.x - 0.4).abs() < 1e-12
                || (uv.y - 0.6).abs() < 1e-12
            {
                assert_eq!(rounded[i], linear[i]);
            }
            let t = uv.x / g.mesh.uv[5].x;
            if t <= 1.0 && (uv.y - t * g.mesh.uv[5].y).abs() < 1e-12 {
                assert!(rounded[i].distance(x[0].lerp(x[5], t)) < 1e-12);
                on_join += 1;
            }
        }
        assert_eq!(on_join, 9);
        let rotation = DQuat::from_rotation_y(0.72);
        let rigid = |p: DVec3| rotation * p + DVec3::new(1.0, -0.5, 0.2);
        let moved: Vec<_> = x.iter().copied().map(rigid).collect();
        for (smooth, expected) in [(false, linear), (true, rounded)] {
            let actual = mesh.positions(&moved, smooth).unwrap();
            for (p, q) in actual.iter().zip(expected) {
                assert!(p.distance(rigid(q)) < 1e-12);
            }
        }
    }

    #[test]
    fn rejects_bad_frames_cross_panel_faces_and_excessive_work() {
        let mut template = GarmentTemplate::two_panel_demo();
        let mut g = template.compile().unwrap();
        assert!(VisualMesh::new(&g, u8::MAX).is_err());
        let mesh = VisualMesh::new(&g, 1).unwrap();
        let mut x = g.initial_state.x.clone();
        assert!(mesh.positions(&x[1..], false).is_err());
        x[0].z = f64::NAN;
        assert!(mesh.positions(&x, true).is_err());
        g.mesh.triangles[0].vertices[0] = g.panels[1].vertices.start;
        assert!(VisualMesh::new(&g, 1).is_err());
        template.panels[0].pattern.nx = 64;
        template.panels[0].pattern.ny = 64;
        let large = template.compile().unwrap();
        assert!(VisualMesh::new(&large, MAX_LEVEL).is_err());
    }
}
