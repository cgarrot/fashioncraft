//! Optional pattern controls for photo-based jackets. All lengths at this boundary are cm.
use super::{Collar, Compiled, Cuffs, GarmentSpec, HemBand, Kind, Silhouette, SleeveStyle, Straps};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The default (no controls) retains the legacy draft exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JacketFit {
    pub chest_ease_cm: Option<f64>,
    pub sleeve_extra_cm: Option<f64>,
    pub upper_arm_cm: Option<f64>,
    pub forearm_bow_cm: Option<f64>,
    pub raglan_bow_cm: Option<f64>,
    pub hood_height_cm: Option<f64>,
    pub hood_back_extra_cm: Option<f64>,
    pub cuff_ratio: Option<f64>,
    pub hem_ratio: Option<f64>,
    pub zip_closed: Option<f64>,
}

impl JacketFit {
    fn fields(self) -> [(&'static str, Option<f64>, f64, f64, &'static str); 10] {
        [
            (
                "chest_ease_cm",
                self.chest_ease_cm,
                8.,
                44.,
                "Added to the avatar bust circumference for the jacket block, not a flat half-width",
            ),
            (
                "sleeve_extra_cm",
                self.sleeve_extra_cm,
                -6.,
                16.,
                "Adjust the long raglan sleeve drop in cm, moving its cuff with it",
            ),
            (
                "upper_arm_cm",
                self.upper_arm_cm,
                32.,
                64.,
                "Raglan sleeve flat pattern span between underarm points, before taper",
            ),
            (
                "raglan_bow_cm",
                self.raglan_bow_cm,
                0.,
                2.,
                "Matched raglan curvature: midpoint inset of shell with complementary sleeve arc",
            ),
            (
                "forearm_bow_cm",
                self.forearm_bow_cm,
                0.,
                3.,
                "Outward horizontal widening at the middle of each raglan underarm edge",
            ),
            (
                "hood_height_cm",
                self.hood_height_cm,
                24.,
                48.,
                "Hood base to crown in the flat pattern",
            ),
            (
                "hood_back_extra_cm",
                self.hood_back_extra_cm,
                0.,
                9.,
                "Extra rear crown control reach; preserves the neck seam length",
            ),
            (
                "cuff_ratio",
                self.cuff_ratio,
                0.85,
                1.,
                "Rib cuff length divided by sleeve hem length; below 1 only for knits",
            ),
            (
                "zip_closed",
                self.zip_closed,
                0.,
                1.,
                "With front_opening zip, use a seam-bound slider instead of fixed visual trims. Fraction zipped from bottom to top (1 = shut)",
            ),
            (
                "hem_ratio",
                self.hem_ratio,
                0.8,
                1.,
                "Rib hem band length divided by its attachment length",
            ),
        ]
    }

    pub(super) fn schema() -> Value {
        let mut properties = json!({});
        for (key, _, min, max, description) in Self::default().fields() {
            properties[key] =
                json!({"type":"number", "minimum":min,"maximum":max,"description":description});
        }
        json!({"type":"object", "description":"Jackets only. Numeric pattern controls; omit silhouette. Preview before building. Not a fit guarantee.","additionalProperties":false,"properties":properties})
    }

    pub(super) fn validate(self, spec: &GarmentSpec) -> Result<(), String> {
        if spec.kind != Kind::Jacket || spec.silhouette != Silhouette::default() {
            return Err(
                "jacket_fit requires a jacket; omit silhouette and use chest_ease_cm instead"
                    .into(),
            );
        }
        if self.zip_closed.is_some() && spec.front_opening != Some(super::FrontOpening::Zip) {
            return Err("jacket_fit.zip_closed requires front_opening zip".into());
        }
        for (key, value, min, max, _) in self.fields() {
            if let Some(v) = value
                && !(min..=max).contains(&v)
            {
                return Err(format!("jacket_fit.{key} must be in {min}..={max}"));
            }
        }
        if (self.upper_arm_cm.is_some()
            || self.forearm_bow_cm.is_some()
            || self.raglan_bow_cm.is_some()
            || self.sleeve_extra_cm.is_some())
            && (spec.sleeve_style != Some(SleeveStyle::Raglan)
                || spec.straps != Straps::LongSleeves)
        {
            return Err(
                "jacket_fit sleeve controls require sleeve_style raglan and straps long_sleeves"
                    .into(),
            );
        }
        if (self.hood_height_cm.is_some() || self.hood_back_extra_cm.is_some())
            && spec.collar != Some(Collar::Hood)
        {
            return Err("jacket_fit hood controls require collar hood".into());
        }
        if self.cuff_ratio.is_some()
            && (spec.cuffs != Some(Cuffs::Rib) || spec.straps == Straps::Sleeveless)
        {
            return Err("jacket_fit.cuff_ratio requires sleeves and cuffs rib".into());
        }
        if self.hem_ratio.is_some() && spec.hem_band != Some(HemBand::Rib) {
            return Err("jacket_fit.hem_ratio requires hem_band rib".into());
        }
        Ok(())
    }
}

impl Compiled {
    /// A preview describes material-space geometry only. It never simulates or modifies a project.
    pub fn pattern_preview(&self, spec: &GarmentSpec) -> Result<Value, String> {
        use crate::agent_ops::cm;
        let mut panels = json!({});
        let mut flat_chest_cm = None;
        for panel in &self.template.panels {
            let polygon = panel
                .polygon
                .as_ref()
                .ok_or("Pattern preview requires polygon pieces")?;
            if spec.kind == Kind::Jacket && panel.id == "bodice-back" {
                // Width between the two underarm ends, not the wider hem or the avatar girth.
                let underarm = |name| {
                    let i = polygon.edges.iter().position(|edge| edge == name)?;
                    let a = polygon.points[i];
                    let b = polygon.points[(i + 1) % polygon.points.len()];
                    Some(if a.y < b.y { a.x } else { b.x })
                };
                if let (Some(a), Some(b)) = (underarm("side-left"), underarm("side-right")) {
                    flat_chest_cm = Some(cm((a - b).abs()));
                }
            }
            let mut edges = json!({});
            let mut curves = Vec::new();
            for edge in &polygon.edges {
                edges[edge] = json!(cm(crate::authoring::edge_length(polygon, edge)?));
                if polygon.curves.contains_key(edge) {
                    curves.push(edge);
                }
            }
            let (lo, hi) = polygon.points.iter().fold(
                (
                    glam::DVec2::splat(f64::INFINITY),
                    glam::DVec2::splat(f64::NEG_INFINITY),
                ),
                |(a, b), &q| (a.min(q), b.max(q)),
            );
            panels[&panel.id] = json!({"anchor_span_cm":[cm(hi.x-lo.x),cm(hi.y-lo.y)],"edge_cm":edges,"curved":curves});
        }
        Ok(
            json!({"preview":true,"simulated":false,"fit_verified":false,"summary":self.summary,"notes":self.notes,
            "requested":spec.jacket_fit,"flat_chest_cm":flat_chest_cm,"panels":panels,"seams":crate::agent_ops::describe_seams(&self.template,None),
            "visual_trim_count":self.template.trims.len()+crate::garment::trims::zipper_trims(&self.template).len()}),
        )
    }
}
