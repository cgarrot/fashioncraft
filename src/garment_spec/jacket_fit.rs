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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stretch_cuffs: Option<bool>,
    pub hem_ratio: Option<f64>,
    pub zip_closed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip_bottom_open: Option<f64>,
    pub zip_neck_offset_cm: Option<f64>,
    pub back_hem_ratio: Option<f64>,
    pub hem_depth_cm: Option<f64>,
    pub cuff_depth_cm: Option<f64>,
    pub hood_face_extra_cm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hood_throat_cm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hood_brow_extra_cm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hood_crown_extra_cm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hood_open_throat: Option<bool>,
}

impl JacketFit {
    fn fields(self) -> [(&'static str, Option<f64>, f64, f64, &'static str); 19] {
        [
            (
                "hood_brow_extra_cm",
                self.hood_brow_extra_cm,
                0.,
                8.,
                "Additional forward reach at the brow above the face, cm. Requires hood_throat_cm.",
            ),
            (
                "hood_crown_extra_cm",
                self.hood_crown_extra_cm,
                0.,
                6.,
                "Peak extra rearward displacement on the upper crown, cm, tapering into the nape. Requires hood_throat_cm.",
            ),
            (
                "hood_throat_cm",
                self.hood_throat_cm,
                4.,
                14.,
                "Raised front of a rounded hood, zipped from neckline towards chin unless hood_open_throat is true. Requires hood and two sliders. Leave at least 23.5 cm above throat.",
            ),
            (
                "zip_bottom_open",
                self.zip_bottom_open,
                0.,
                0.5,
                "Opt in to two sliders: lower opening as fraction of full front length including rib band, 0 at hem, 0.5 at middle. Requires zip_closed 0.5..1 for upper slider. Omit for one slider.",
            ),
            (
                "zip_neck_offset_cm",
                self.zip_neck_offset_cm,
                -6.,
                6.,
                "Signed shift at the neck from a centred hem, in front view: negative towards image left, positive right. Requires zip_closed and hood or no collar",
            ),
            (
                "back_hem_ratio",
                self.back_hem_ratio,
                0.80,
                1.,
                "Back rib length divided by back attachment length; hem_ratio controls the front",
            ),
            (
                "hem_depth_cm",
                self.hem_depth_cm,
                1.5,
                7.,
                "Finished depth of the rib hem band, cm",
            ),
            (
                "cuff_depth_cm",
                self.cuff_depth_cm,
                2.,
                8.,
                "Requested rib cuff depth in cm, shortened if necessary to fit the arm",
            ),
            (
                "hood_face_extra_cm",
                self.hood_face_extra_cm,
                0.,
                5.,
                "Forward extension of the hood face curve controls, cm, keeping the base and crown seams",
            ),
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
        properties["stretch_cuffs"] = json!({
            "type":"boolean", "default":false,
            "description":"Use a separate approximate stretch knit for both raglan wrist bands, not the shell. Requires long sleeves, cuffs rib and explicit cuff_ratio. Not an elastic casing."
        });
        properties["hood_open_throat"] = json!({
            "type":"boolean", "default":false,
            "description":"Leave the raised throat unsewn and stop the two-way zipper at the neckline. Requires hood_throat_cm."
        });
        json!({"type":"object", "description":"Jackets only. Pattern controls; omit silhouette. Preview before building. Not a fit guarantee.","additionalProperties":false,"properties":properties})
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
        if self.hood_throat_cm.is_none()
            && (self.hood_brow_extra_cm.is_some()
                || self.hood_crown_extra_cm.is_some()
                || self.hood_open_throat.is_some())
        {
            return Err("hood_brow_extra_cm, hood_crown_extra_cm and hood_open_throat require hood_throat_cm".into());
        }
        if self.hood_throat_cm.is_some()
            && (spec.collar != Some(Collar::Hood) || self.zip_bottom_open.is_none())
        {
            return Err(
                "hood_throat_cm requires collar hood and zip_bottom_open with zip_closed".into(),
            );
        }
        if self.zip_bottom_open.is_some()
            && (!self.zip_closed.is_some_and(|v| v >= 0.5)
                || matches!(spec.hem_band, Some(HemBand::Waistband))
                || !matches!(spec.collar, None | Some(Collar::None | Collar::Hood)))
        {
            return Err("zip_bottom_open needs zip_closed 0.5..1, a hood or no collar, and rib or no hem band".into());
        }
        if self.zip_neck_offset_cm.is_some()
            && (self.zip_closed.is_none()
                || !matches!(spec.collar, None | Some(Collar::None | Collar::Hood)))
        {
            return Err("zip_neck_offset_cm requires zip_closed with a hood or no collar".into());
        }
        if self.hood_face_extra_cm.is_some() && spec.collar != Some(Collar::Hood) {
            return Err("hood_face_extra_cm requires collar hood".into());
        }
        if (self.hem_depth_cm.is_some() || self.back_hem_ratio.is_some())
            && spec.hem_band != Some(HemBand::Rib)
        {
            return Err("hem_depth_cm and back_hem_ratio require hem_band rib".into());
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
        if self.stretch_cuffs == Some(true)
            && (spec.sleeve_style != Some(SleeveStyle::Raglan)
                || spec.straps != Straps::LongSleeves
                || spec.cuffs != Some(Cuffs::Rib)
                || self.cuff_ratio.is_none())
        {
            return Err(
                "stretch_cuffs requires long raglan sleeves, cuffs rib and cuff_ratio".into(),
            );
        }
        if (self.cuff_ratio.is_some() || self.cuff_depth_cm.is_some())
            && (spec.cuffs != Some(Cuffs::Rib) || spec.straps == Straps::Sleeveless)
        {
            return Err("jacket_fit cuff controls require sleeves and cuffs rib".into());
        }
        if self.hem_ratio.is_some() && spec.hem_band != Some(HemBand::Rib) {
            return Err("jacket_fit.hem_ratio requires hem_band rib".into());
        }
        Ok(())
    }
}

/// Two existing one-way seams, each sewn from the midpoint outwards. No torn
/// stitches or special collision exclusions. The right edge runs from hem to
/// neck; the left runs from neck to hem. Both stops are full-run fractions.
pub(super) fn split_zip(
    t: &mut crate::garment::GarmentTemplate,
    upper: f64,
    bottom: f64,
    rib: bool,
) -> Result<(), String> {
    use crate::garment::template::SeamZipper;
    let simple = |id: &str, edge: &str, right: &str, left: &str| {
        t.seams
            .iter()
            .find(|s| {
                s.id == id
                    && s.a.panel == right
                    && s.b.panel == left
                    && s.reverse_b
                    && s.notches.is_empty()
                    && s.a_tail.is_empty()
                    && s.b_tail.is_empty()
                    && s.references().all(|r| {
                        r.edge.as_deref() == Some(edge) && !r.reversed && r.range == [0., 1.]
                    })
            })
            .cloned()
            .ok_or_else(|| format!("Two-way zipper needs an intact {id} seam"))
    };
    let mut top = simple(
        "front-center",
        "front-center",
        "bodice-front-right",
        "bodice-front-left",
    )?;
    let band = if rib {
        Some(simple(
            "hem-band-front-right-centre",
            "end-centre",
            "hem-band-front-right",
            "hem-band-front-left",
        )?)
    } else {
        None
    };
    let length = |r: &crate::garment::seam::BoundaryRef| {
        let poly = t
            .panels
            .iter()
            .find(|p| p.id == r.panel)
            .and_then(|p| p.polygon.as_ref())
            .ok_or("Missing zipper panel")?;
        crate::authoring::edge_length(poly, r.edge.as_deref().ok_or("Missing zipper edge")?)
    };
    let throat = if t.seams.iter().any(|s| s.id == "hood-throat") {
        Some(simple("hood-throat", "throat", "hood-right", "hood-left")?)
    } else {
        None
    };
    let rise = throat
        .as_ref()
        .map(|s| length(&s.a))
        .transpose()?
        .unwrap_or(0.);
    let body = length(&top.a)?;
    let hem = band
        .as_ref()
        .map(|s| length(&s.a))
        .transpose()?
        .unwrap_or(0.);
    if !(body > hem && (length(&top.b)? - body).abs() < 1e-8) {
        return Err("Two-way zipper needs matching fronts longer than the band".into());
    }
    let pivot = (body + rise - hem) / (2. * body);
    if !(0. < pivot && pivot < 1.) {
        return Err("Zipper midpoint must fall on the jacket body".into());
    }
    if let Some(s) = &throat
        && (length(&s.b)? - rise).abs() > 1e-8
    {
        return Err("Mismatched hood throat lengths".into());
    }
    let mut lower = top.clone();
    lower.id = "front-center-lower".into();
    top.a.range = [pivot, 1.];
    top.b.range = [0., 1. - pivot];
    lower.a.range = [0., pivot];
    lower.b.range = [1. - pivot, 1.];
    lower.a.reversed = true;
    lower.reverse_b = false;
    if let Some(mut band) = band {
        if (length(&band.b)? - hem).abs() > 1e-8 {
            return Err("Two-way zipper needs matching band ends".into());
        }
        t.seams.retain(|s| s.id != band.id);
        band.a.reversed = true;
        lower.a_tail.push(band.a);
        lower.b_tail.push(band.b);
    }
    if let Some(mut throat) = throat {
        // Right throat runs chin to base; left runs base to chin. The B chain
        // is reversed as a whole, so its throat must precede the shell.
        t.seams.retain(|s| s.id != throat.id);
        throat.a.reversed = true;
        throat.b.reversed = true;
        top.a_tail.push(throat.a);
        top.b_tail.push(std::mem::replace(&mut top.b, throat.b));
    }
    let index = t
        .seams
        .iter()
        .position(|s| s.id == top.id)
        .ok_or("Missing zip seam")?;
    for (s, closed) in [(&top, 2. * upper - 1.), (&lower, 1. - 2. * bottom)] {
        t.seam_zippers.insert(
            s.id.clone(),
            SeamZipper {
                closed,
                width_m: 0.016,
            },
        );
    }
    t.seams[index] = top;
    t.seams.push(lower);
    Ok(())
}

/// Include interior extrema of the actual cubic, not the control polygon or mesh samples.
fn include_cubic_extrema(p: [glam::DVec2; 4], lo: &mut glam::DVec2, hi: &mut glam::DVec2) {
    for axis in 0..2 {
        let [v0, v1, v2, v3] = p.map(|q| q[axis]);
        // B'(t)/3 = a*t² + b*t + c. Use the product of roots for the smaller root.
        let c = v1 - v0;
        let b = 2. * (v2 - v1 - c);
        let a = v3 - v2 - b - c;
        let discriminant = b * b - 4. * a * c;
        if discriminant <= 0. {
            continue; // A stationary inflection does not extend the bounds.
        }
        let q = -0.5 * (b + discriminant.sqrt().copysign(b));
        for t in [c / q, if a == 0. { 0. } else { q / a }] {
            if t > 0. && t < 1. {
                let value = crate::garment::curves::cubic(p, t)[axis];
                lo[axis] = lo[axis].min(value);
                hi[axis] = hi[axis].max(value);
            }
        }
    }
}

impl Compiled {
    /// A preview describes material-space geometry only. It never simulates or modifies a project.
    pub fn pattern_preview(&self, spec: &GarmentSpec) -> Result<Value, String> {
        use crate::agent_ops::cm;
        let mut panels = json!({});
        let mut flat_chest_cm = None;
        let mut zip_neck_offset_cm = None;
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
            if panel.id == "bodice-front-right"
                && self.template.seam_zippers.contains_key("front-center")
            {
                let i = polygon
                    .edges
                    .iter()
                    .position(|edge| edge == "front-center")
                    .ok_or("Missing front zipper edge")?;
                let a = polygon.points[i];
                let b = polygon.points[(i + 1) % polygon.points.len()];
                zip_neck_offset_cm = Some(cm(if a.y > b.y { b.x - a.x } else { a.x - b.x }));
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
            let (mut min, mut max) = (lo, hi);
            for (i, edge) in polygon.edges.iter().enumerate() {
                if let Some(&[a, b]) = polygon.curves.get(edge) {
                    let start = polygon.points[i];
                    let end = polygon.points[(i + 1) % polygon.points.len()];
                    include_cubic_extrema([start, a, b, end], &mut min, &mut max);
                }
            }
            panels[&panel.id] = json!({
                "anchor_span_cm":[cm(hi.x-lo.x),cm(hi.y-lo.y)],
                "true_span_cm":[cm(max.x-min.x),cm(max.y-min.y)],
                "edge_cm":edges,"curved":curves,"fabric":panel.fabric
            });
        }
        let stops = self.template.seam_zippers.get("front-center-lower").and_then(|lower| {
            let upper=self.template.seam_zippers.get("front-center")?;
            Some(json!({"lower_from_hem":(1.-lower.closed)/2.,"upper_from_hem":(1.+upper.closed)/2.}))
        });
        Ok(
            json!({"preview":true,"two_way_stops":stops,"simulated":false,"fit_verified":false,"summary":self.summary,"notes":self.notes,
            "requested":spec.jacket_fit,"zip_neck_offset_cm":zip_neck_offset_cm,"flat_chest_cm":flat_chest_cm,"panels":panels,"seams":crate::agent_ops::describe_seams(&self.template,None),
            "visual_trim_count":self.template.trims.len()+crate::garment::trims::zipper_trims(&self.template).len()}),
        )
    }
}
