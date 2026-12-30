//! S2P - spline to 3D polyline, after SplineTo3DPoly.lsp.
//!
//! Asks for the distance between vertices (0 for automatic, by curvature) and whether to delete
//! the original spline, then converts the splines you have selected - or the one you pick. The
//! polyline keeps the spline's layer and colour.

use crate::jobs::{self, Edits};
use crate::splines::spline_points;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::entities::Polyline3D;
use ocs_plugin_api::host::document::types::Vector3;
use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, InteractiveCommand};
use std::collections::HashMap;
use std::sync::Mutex;

pub fn command(name: &str) -> bool {
    name.eq_ignore_ascii_case("S2P")
}

/// The distance asked for last time.
static LAST_SPACING: Mutex<f64> = Mutex::new(0.0);

pub struct Outcome {
    pub adds: Vec<EntityType>,
    pub removes: Vec<Handle>,
    pub converted: usize,
    pub skipped: usize,
    pub vertices: usize,
}

/// Convert each spline of `picked` (others, and splines this cannot follow, are counted as
/// skipped).
pub fn convert_all(picked: &[(Handle, EntityType)], spacing: f64, delete: bool) -> Outcome {
    let mut out = Outcome { adds: Vec::new(), removes: Vec::new(), converted: 0, skipped: 0, vertices: 0 };
    for (h, e) in picked {
        let EntityType::Spline(s) = e else {
            out.skipped += 1;
            continue;
        };
        let Some(points) = spline_points(s, spacing) else {
            out.skipped += 1;
            continue;
        };
        out.vertices += points.len();
        let mut p = Polyline3D::from_points(points.iter().map(|q| Vector3::new(q[0], q[1], q[2])).collect());
        p.common.layer = s.common.layer.clone();
        p.common.color = s.common.color;
        out.adds.push(EntityType::Polyline3D(p));
        if delete {
            out.removes.push(*h);
        }
        out.converted += 1;
    }
    out
}

pub fn start(host: &mut dyn HostApi) {
    let selected = host.selection();
    let doc = host.document();
    let picked: Vec<(Handle, EntityType)> = selected
        .into_iter()
        .filter_map(|h| match doc.get_entity(h) {
            Some(e @ EntityType::Spline(_)) => Some((h, e.clone())),
            _ => None,
        })
        .collect();
    let snapshot: HashMap<Handle, EntityType> = doc
        .entities()
        .filter(|e| matches!(e, EntityType::Spline(_)))
        .map(|e| (e.common().handle, e.clone()))
        .collect();
    if snapshot.is_empty() {
        host.push_error("S2P: there are no splines in this drawing.");
        return;
    }
    host.start_interactive(Box::new(S2p { picked, snapshot, opts: None, hint: None }));
}

struct S2p {
    picked: Vec<(Handle, EntityType)>,
    snapshot: HashMap<Handle, EntityType>,
    /// The dialog's answers: distance, delete the originals.
    opts: Option<(f64, bool)>,
    hint: Option<String>,
}

impl S2p {
    fn finish(&mut self) -> CommandStep {
        let (spacing, delete) = self.opts.unwrap_or((0.0, true));
        let r = convert_all(&self.picked, spacing, delete);
        let mut edits = Edits { adds: r.adds, removes: r.removes, ..Default::default() };
        let how = if spacing > 0.0 {
            format!("a vertex every {}", crate::contours::show(spacing))
        } else {
            "automatic vertices".to_string()
        };
        let mut msg = format!("S2P: {} spline(s) converted to 3D polylines ({} vertices, {how}).", r.converted, r.vertices);
        if r.skipped > 0 {
            msg.push_str(&format!(
                "\n{} object(s) were not converted (not splines, or closed / periodic splines, which are not done yet).",
                r.skipped
            ));
        }
        edits.message = Some(msg);
        jobs::submit(edits)
    }
}

impl InteractiveCommand for S2p {
    fn prompt(&self) -> String {
        if let Some(h) = &self.hint {
            return h.clone();
        }
        match self.opts {
            None => "S2P  set the vertex distance in the dialog".to_string(),
            Some(_) => "S2P  select the spline to convert:".to_string(),
        }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.opts.is_none().then(|| {
            DialogDef::new("S2P - spline to 3D polyline")
                .with_control(DialogControl::Number {
                    id: "spacing".to_string(),
                    label: "Distance between vertices (0 = automatic, by curvature)".to_string(),
                    default: *LAST_SPACING.lock().unwrap_or_else(|e| e.into_inner()),
                    min: Some(0.0),
                    max: None,
                    step: Some(1.0),
                })
                .with_control(DialogControl::Checkbox {
                    id: "delete".to_string(),
                    label: "Delete the original spline".to_string(),
                    default: true,
                })
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(v) = response else {
            return CommandStep::Cancel;
        };
        let spacing = match v.get("spacing") {
            Some(DialogValue::Number(n)) if n.is_finite() && *n >= 0.0 => *n,
            _ => return CommandStep::Cancel,
        };
        let delete = matches!(v.get("delete"), Some(DialogValue::Bool(true)));
        *LAST_SPACING.lock().unwrap_or_else(|e| e.into_inner()) = spacing;
        self.opts = Some((spacing, delete));
        if self.picked.is_empty() {
            CommandStep::NeedPoint
        } else {
            self.finish()
        }
    }

    fn needs_object_pick(&self) -> bool {
        self.opts.is_some() && self.picked.is_empty()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        match self.snapshot.get(&handle) {
            Some(e) => {
                self.picked = vec![(handle, e.clone())];
                self.finish()
            }
            None => {
                self.hint = Some("S2P  that is not a spline - select a spline:".to_string());
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::document::entities::{Line, Spline};
    use ocs_plugin_api::host::document::types::Color;

    fn fit_spline() -> Spline {
        let mut s = Spline::from_fit_points(vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(4.0, 3.0, 1.0),
            Vector3::new(8.0, 0.0, 2.0),
            Vector3::new(12.0, 3.0, 3.0),
        ]);
        s.common.layer = "SPL".to_string();
        s.common.color = Color::from_index(5);
        s
    }

    /// The case that did nothing before: a spline drawn through fit points has no control points.
    #[test]
    fn a_fit_point_spline_is_converted_with_its_layer_and_colour() {
        let s = fit_spline();
        assert!(s.control_points.is_empty());
        let r = convert_all(&[(Handle::NULL, EntityType::Spline(s))], 0.0, true);
        assert_eq!((r.converted, r.skipped), (1, 0));
        let EntityType::Polyline3D(p) = &r.adds[0] else { panic!() };
        assert!(p.vertices.len() > 4);
        assert_eq!(p.common.layer, "SPL");
        assert_eq!(p.common.color, Color::from_index(5));
        assert_eq!(r.removes.len(), 1);
        assert_eq!(r.vertices, p.vertices.len());
    }

    #[test]
    fn evenly_spaced_vertices_and_keeping_the_original() {
        let r = convert_all(&[(Handle::NULL, EntityType::Spline(fit_spline()))], 2.0, false);
        let EntityType::Polyline3D(p) = &r.adds[0] else { panic!() };
        let first_gaps: Vec<f64> = p
            .vertices
            .windows(2)
            .take(p.vertices.len() - 2)
            .map(|w| {
                let d = [w[1].position.x - w[0].position.x, w[1].position.y - w[0].position.y, w[1].position.z - w[0].position.z];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
            })
            .collect();
        assert!(first_gaps.iter().all(|g| *g > 1.8 && *g <= 2.0 + 1e-6), "{first_gaps:?}");
        assert!(r.removes.is_empty(), "the original is kept");
    }

    #[test]
    fn other_objects_and_closed_splines_are_counted_as_skipped() {
        let line = EntityType::Line(Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0)));
        let mut closed = fit_spline();
        closed.flags.closed = true;
        let r = convert_all(&[(Handle::NULL, line), (Handle::NULL, EntityType::Spline(closed))], 0.0, true);
        assert_eq!((r.converted, r.skipped), (0, 2));
        assert!(r.adds.is_empty() && r.removes.is_empty());
    }

    #[test]
    fn only_s2p_is_the_command() {
        assert!(command("s2p") && command("S2P") && !command("S2"));
    }
}
