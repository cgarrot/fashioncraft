//! Short controlled experiment. Two fresh solvers start at the same observed state.
//! Nothing is written back, even on cancellation, timeout or solver failure.
use crate::{
    avatar::MeshCollider,
    fitting::FittingScene,
    garment::CompiledGarment,
    model::State,
    vbd::{Grab, VbdSettings, VbdSolver, grab::surface_patch},
};
use glam::{DVec2, DVec3};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const PULL: usize = 6;
const STEPS: usize = 14;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    piece: String,
    at_cm: [f64; 2],
    pull_cm: [f64; 3],
}

pub struct Probe {
    garment: Arc<CompiledGarment>,
    collider: Arc<MeshCollider>,
    initial: State,
    settings: VbdSettings,
    grab: Grab,
    request: Request,
    timeout: Duration,
}

impl Probe {
    pub fn snapshot(
        scene: &FittingScene,
        settings: &VbdSettings,
        args: &Value,
    ) -> Result<Self, String> {
        let request: Request = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
        let pull = DVec3::from_array(request.pull_cm);
        if !(0.1..=3.).contains(&pull.length()) {
            return Err("Use a 0.1–3 cm world-space pull".into());
        }
        let g = &scene.garment;
        let state = &scene.state;
        if !crate::agent_headless::at_rest(&state.v)
            || state.time <= 0.
            || !state
                .x
                .iter()
                .zip(&g.initial_state.x)
                .any(|(x, p)| x.distance(*p) > 0.002)
        {
            return Err("Simulate to rest before probing cloth".into());
        }
        let uv = DVec2::from_array(request.at_cm) / 100.;
        let hit = g
            .material_point(&request.piece, uv)
            .filter(|w| !w.is_empty() && w.len() <= 3)
            .ok_or("No cloth at that material point")?;
        // material_point clamps outside coordinates for interactive picking. A
        // measurement must never silently move to a boundary or across a hole.
        let resolved: DVec2 = hit.iter().map(|&(i, w)| g.mesh.uv[i] * w).sum();
        if !resolved.is_finite() || resolved.distance(uv) > 1e-8 {
            return Err("Requested material point is outside the cloth".into());
        }
        let range = g
            .panels
            .iter()
            .find(|p| p.id == request.piece)
            .ok_or("Missing cloth panel")?;
        // A hit on a vertex or edge has fewer than three nonzero weights.
        // Recover a real incident triangle in mesh order for the surface brush.
        let vertices = g.mesh.triangles[range.triangles.clone()]
            .iter()
            .find(|t| hit.iter().all(|(v, _)| t.vertices.contains(v)))
            .ok_or("No triangle for that cloth point")?
            .vertices;
        let weights = vertices.map(|v| hit.iter().find(|(j, _)| *j == v).map_or(0., |(_, w)| *w));
        let point: DVec3 = hit.iter().map(|&(i, w)| state.x[i] * w).sum();
        let patch = surface_patch(
            &g.mesh,
            &state.x,
            range.triangles.clone(),
            vertices,
            point,
            0.03,
        );
        let grab = Grab {
            vertices,
            weights,
            patch,
            target: point,
            stiffness: 150.,
        };
        Ok(Self {
            garment: g.clone(),
            collider: scene.collider.clone(),
            initial: state.clone(),
            settings: settings.clone(),
            grab,
            request,
            timeout: Duration::from_secs(45),
        })
    }

    pub fn with_wall_cap(mut self, seconds: f64) -> Self {
        self.timeout = self
            .timeout
            .min(Duration::from_secs_f64(seconds.max(0.1).min(45.)));
        self
    }

    fn compute(mut self, cancel: &AtomicBool) -> Result<Value, String> {
        let start = Instant::now();
        let guard = || {
            if cancel.load(Ordering::Relaxed) || start.elapsed() > self.timeout {
                Err("Probe cancelled or exceeded its time budget; no result".to_string())
            } else {
                Ok(())
            }
        };
        let new_solver = || {
            VbdSolver::new(
                self.garment.clone(),
                Some(&self.collider.surface),
                &self.initial,
            )
        };
        guard()?;
        let mut control_solver = new_solver()?;
        guard()?;
        let mut pull_solver = new_solver()?;
        let mut control = self.initial.clone();
        let mut trial = self.initial.clone();
        let vertices = self.grab.vertices;
        let weights = self.grab.weights;
        let point =
            |s: &State| -> DVec3 { vertices.iter().zip(weights).map(|(&v, w)| s.x[v] * w).sum() };
        let origin = point(&trial);
        let pull = DVec3::from_array(self.request.pull_cm) / 100.;
        let mut frames = Vec::with_capacity(STEPS);
        for i in 1..=STEPS {
            guard()?;
            let baseline = control_solver.step(&mut control, &self.settings, None)?;
            guard()?;
            self.grab.target = origin + pull * (i.min(PULL) as f64 / PULL as f64);
            let loaded = i <= PULL;
            let metrics =
                pull_solver.step(&mut trial, &self.settings, loaded.then_some(&self.grab))?;
            guard()?;
            let at = point(&trial);
            let force = if loaded {
                let mut f = self.grab.point_stiffness() * (self.grab.target - at);
                for a in &self.grab.patch {
                    f += self.grab.patch_stiffness()
                        * a.weight
                        * (self.grab.target + a.offset - trial.x[a.vertex]);
                }
                f.length()
            } else {
                0.
            };
            let delta = at - point(&control);
            let mut max_other = 0_f64;
            for p in &self.garment.panels {
                if p.id != self.request.piece {
                    for j in p.vertices.clone() {
                        max_other = max_other.max(trial.x[j].distance(control.x[j]));
                    }
                }
            }
            frames.push(json!({"elapsed_s":trial.time-self.initial.time,"loaded":loaded,
                "relative_mm":(delta*1000.).to_array(),"relative_distance_mm":1000.*delta.length(),
                "control_drift_mm":1000.*point(&control).distance(origin),"spring_resultant_n":force,
                "max_other_panel_delta_mm":1000.*max_other,"max_gap_mm":1000.*metrics.max_seam_gap_m,
                "control_max_gap_mm":1000.*baseline.max_seam_gap_m}));
        }
        Ok(
            json!({"execution":"isolated_cpu_pair","applied":false,"fit_verified":false,"piece":self.request.piece,
            "at_cm":self.request.at_cm,"pull_cm":self.request.pull_cm,"stiffness_n_m":self.grab.stiffness,
            "requested_radius_cm":3,"patch_vertices":self.grab.patch.len(),"point_only":self.grab.patch.is_empty(),"pull_steps":PULL,"release_steps":STEPS-PULL,"wall_seconds":start.elapsed().as_secs_f64(),
            "frames":frames,"note":"Trial minus free control on the same initial snapshot. World axes. Spring resultant is not contact pressure or measured fabric stiffness. Short release does not establish equilibrium. No scene changes."}),
        )
    }

    pub fn run(self, cancel: &AtomicBool) -> Result<Value, String> {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .map_err(|e| e.to_string())?
            .install(|| self.compute(cancel))
    }
}

/// The UI polls this worker; dropping the request cancels at the next step boundary.
pub struct PendingProbe {
    pub result: mpsc::Receiver<Result<Value, String>>,
    cancel: Arc<AtomicBool>,
}
impl PendingProbe {
    pub fn start(probe: Probe) -> Result<Self, String> {
        let (tx, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::Builder::new()
            .name("cloth-probe".into())
            .spawn(move || {
                let _ = tx.send(probe.run(&flag));
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { result, cancel })
    }
}
impl Drop for PendingProbe {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
