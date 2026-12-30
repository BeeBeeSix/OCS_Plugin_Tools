//! 3B - make breaklines, ported from MAKEBREAK.DVB (MakeBreak and its "Make Breaklines" form).
//!
//! Pick a 3D polyline or a 2D polyline, give a start and an end elevation, and the object
//! becomes a 3D polyline whose elevation runs evenly along its plan length from the start to
//! the end. "Repeat" goes on to the next polyline, which starts where the last one ended and
//! ends one contour interval further on - the form's "Contour Prediction".

use crate::jobs::{self, Edits};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::entities::Polyline3D;
use ocs_plugin_api::host::document::types::Vector3;
use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, InteractiveCommand, PreviewWire,
};
use std::collections::HashMap;
use std::sync::Mutex;

pub fn command(name: &str) -> bool {
    name.eq_ignore_ascii_case("3B")
}

/// The form keeps its values between uses: the last end elevation and the contour interval.
static LAST: Mutex<(f64, f64)> = Mutex::new((0.0, 1.0));

const INTERVALS: [f64; 14] =
    [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, -1.0, -2.0, -5.0, -10.0, -20.0, -50.0, -100.0];

/// The elevation of each vertex when it runs evenly with plan distance from `start` to `end`.
/// `None` for a polyline with no plan length.
pub fn breakline(xy: &[[f64; 2]], start: f64, end: f64) -> Option<Vec<f64>> {
    let mut cum = vec![0.0];
    for w in xy.windows(2) {
        let d = ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        cum.push(cum.last().copied().unwrap_or(0.0) + d);
    }
    let total = *cum.last()?;
    if xy.len() < 2 || total <= 0.0 {
        return None;
    }
    Some(cum.iter().map(|c| start + c / total * (end - start)).collect())
}


/// The "Make Breaklines" dialog for the last end elevation and contour interval.
fn dialog((last_end, interval): (f64, f64)) -> DialogDef {
    let default_index = INTERVALS.iter().position(|i| *i == interval).unwrap_or(0);
    DialogDef::new("Make Breaklines")
        .with_control(DialogControl::Number {
            id: "start".to_string(),
            label: "Start elevation".to_string(),
            default: last_end,
            min: None,
            max: None,
            step: Some(1.0),
        })
        .with_control(DialogControl::Checkbox {
            id: "pick_start".to_string(),
            label: "Pick the start elevation from a point".to_string(),
            default: false,
        })
        .with_control(DialogControl::Number {
            id: "end".to_string(),
            label: "End elevation".to_string(),
            default: last_end + interval,
            min: None,
            max: None,
            step: Some(1.0),
        })
        .with_control(DialogControl::Checkbox {
            id: "pick_end".to_string(),
            label: "Pick the end elevation from a point".to_string(),
            default: false,
        })
        .with_control(DialogControl::Choice {
            id: "interval".to_string(),
            label: "Contour interval (the next polyline ends this far above its start)".to_string(),
            options: INTERVALS.iter().map(|i| crate::contours::show(*i)).collect(),
            default_index,
        })
        .with_control(DialogControl::Checkbox {
            id: "repeat".to_string(),
            label: "Repeat for the next polyline".to_string(),
            default: true,
        })
}

struct Target {
    handle: Handle,
    entity: EntityType,
    xy: Vec<[f64; 2]>,
    first: [f64; 3],
    last: [f64; 3],
}

fn target_of(handle: Handle, e: &EntityType) -> Option<Target> {
    let (xy, z0, z1): (Vec<[f64; 2]>, f64, f64) = match e {
        EntityType::Polyline3D(p) if p.vertices.len() > 1 => (
            p.vertices.iter().map(|v| [v.position.x, v.position.y]).collect(),
            p.vertices[0].position.z,
            p.vertices[p.vertices.len() - 1].position.z,
        ),
        EntityType::LwPolyline(p) if p.vertices.len() > 1 => (
            p.vertices.iter().map(|v| [v.location.x, v.location.y]).collect(),
            0.0,
            0.0,
        ),
        _ => return None,
    };
    let (a, b) = (xy[0], xy[xy.len() - 1]);
    Some(Target { handle, entity: e.clone(), first: [a[0], a[1], z0], last: [b[0], b[1], z1], xy })
}

fn candidates(doc: &ocs_plugin_api::host::Document) -> HashMap<Handle, EntityType> {
    doc.entities()
        .filter(|e| matches!(e, EntityType::Polyline3D(_) | EntityType::LwPolyline(_)))
        .map(|e| (e.common().handle, e.clone()))
        .collect()
}

pub fn start(host: &mut dyn HostApi) {
    let snapshot = candidates(host.document());
    if snapshot.is_empty() {
        host.push_error("3B: there are no polylines in this drawing.");
        return;
    }
    host.start_interactive(Box::new(Break::new(snapshot)));
}

enum Rebuilt {
    /// A 3D polyline keeps its place and properties; only the elevations change.
    InPlace(EntityType),
    /// A 2D polyline is replaced by a 3D polyline on the same layer.
    Replaces(EntityType),
}

fn rebuild(t: &Target, start: f64, end: f64) -> Option<Rebuilt> {
    let zs = breakline(&t.xy, start, end)?;
    Some(match &t.entity {
        EntityType::Polyline3D(p) => {
            let mut out = p.clone();
            for (vx, z) in out.vertices.iter_mut().zip(&zs) {
                vx.position.z = *z;
            }
            Rebuilt::InPlace(EntityType::Polyline3D(out))
        }
        EntityType::LwPolyline(lw) => {
            let pts = t.xy.iter().zip(&zs).map(|(p, z)| Vector3::new(p[0], p[1], *z)).collect();
            let mut p = Polyline3D::from_points(pts);
            p.common.layer = lw.common.layer.clone();
            p.flags.closed = lw.is_closed;
            Rebuilt::Replaces(EntityType::Polyline3D(p))
        }
        _ => return None,
    })
}

struct Values {
    start: f64,
    end: f64,
    interval: f64,
    repeat: bool,
    pick_start: bool,
    pick_end: bool,
}

struct Break {
    snapshot: HashMap<Handle, EntityType>,
    target: Option<Target>,
    values: Option<Values>,
    hint: Option<String>,
}

impl Break {
    fn new(snapshot: HashMap<Handle, EntityType>) -> Self {
        Self { snapshot, target: None, values: None, hint: None }
    }

    /// Which elevation still has to be picked from a point.
    fn picking(&self) -> Option<bool> {
        let v = self.values.as_ref()?;
        if v.pick_start {
            Some(true)
        } else if v.pick_end {
            Some(false)
        } else {
            None
        }
    }

    fn finish(&mut self) -> CommandStep {
        let (Some(t), Some(v)) = (self.target.take(), self.values.take()) else {
            return CommandStep::Cancel;
        };
        let mut edits = Edits::default();
        let Some(changed) = rebuild(&t, v.start, v.end) else {
            edits.error = Some("3B: that polyline has no length in plan.".to_string());
            return jobs::submit(edits);
        };
        match changed {
            Rebuilt::InPlace(e) => edits.updates.push(e),
            Rebuilt::Replaces(e) => {
                edits.adds.push(e);
                edits.removes.push(t.handle);
            }
        }
        edits.message = Some(format!("3B: elevations {} to {}.", crate::contours::show(v.start), crate::contours::show(v.end)));
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = (v.end, v.interval);
        if v.repeat {
            edits.restart = Some(Box::new(|host| {
                let snapshot = candidates(host.document());
                host.start_interactive(Box::new(Break::new(snapshot)));
            }));
        }
        jobs::submit(edits)
    }
}

impl InteractiveCommand for Break {
    fn prompt(&self) -> String {
        if let Some(h) = &self.hint {
            return h.clone();
        }
        match (&self.values, &self.target, self.picking()) {
            (None, _, _) => "3B  enter the elevations in the dialog".to_string(),
            (Some(_), None, _) => "3B  select the polyline to make a breakline:".to_string(),
            (Some(_), Some(_), Some(true)) => "3B  pick a point with the required START elevation:".to_string(),
            (Some(_), Some(_), _) => "3B  pick a point with the required END elevation:".to_string(),
        }
    }

    /// The host asks for the dialog when the command starts (and after a dialog answer), not
    /// after a pick - so the dialog comes first and the polyline is picked afterwards.
    fn needs_object_pick(&self) -> bool {
        self.values.is_some() && self.target.is_none()
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        self.values.is_none().then(|| dialog(*LAST.lock().unwrap_or_else(|e| e.into_inner())))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(v) = response else {
            return CommandStep::Cancel;
        };
        let num = |k: &str| match v.get(k) {
            Some(DialogValue::Number(n)) if n.is_finite() => Some(*n),
            _ => None,
        };
        let flag = |k: &str| matches!(v.get(k), Some(DialogValue::Bool(true)));
        let (Some(start), Some(end)) = (num("start"), num("end")) else {
            return CommandStep::Cancel;
        };
        let interval = match v.get("interval") {
            Some(DialogValue::Choice { index, .. }) => INTERVALS.get(*index).copied().unwrap_or(1.0),
            _ => 1.0,
        };
        self.values = Some(Values {
            start,
            end,
            interval,
            repeat: flag("repeat"),
            pick_start: flag("pick_start"),
            pick_end: flag("pick_end"),
        });
        // Next: the polyline.
        CommandStep::NeedPoint
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.target.is_none() {
            return CommandStep::NeedPoint;
        }
        match (self.picking(), self.values.as_mut()) {
            (Some(true), Some(v)) => {
                v.start = pt[2];
                v.pick_start = false;
            }
            (Some(false), Some(v)) => {
                v.end = pt[2];
                v.pick_end = false;
            }
            _ => return CommandStep::NeedPoint,
        }
        if self.picking().is_some() {
            CommandStep::NeedPoint
        } else {
            self.finish()
        }
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        match self.snapshot.get(&handle).and_then(|e| target_of(handle, e)) {
            Some(t) => {
                self.hint = None;
                self.target = Some(t);
                if self.picking().is_some() {
                    return CommandStep::NeedPoint;
                }
                return self.finish();
            }
            None => self.hint = Some("3B  that is not a polyline - select a 3D polyline or a 2D polyline:".to_string()),
        }
        CommandStep::NeedPoint
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match (&self.target, self.picking()) {
            (Some(t), Some(true)) => vec![PreviewWire::line(t.first, pt, None)],
            (Some(t), Some(false)) => vec![PreviewWire::line(t.last, pt, None)],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elevation_runs_evenly_with_plan_distance() {
        // 10 along, then 10 up the page: total 20.
        let zs = breakline(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], 100.0, 110.0).unwrap();
        assert_eq!(zs, [100.0, 105.0, 110.0]);
    }

    #[test]
    fn uneven_segments_share_the_climb_by_length() {
        let zs = breakline(&[[0.0, 0.0], [3.0, 4.0], [3.0, 14.0]], 0.0, 15.0).unwrap();
        // lengths 5 and 10: the climb is 1/3 then 2/3.
        assert!((zs[1] - 5.0).abs() < 1e-12 && (zs[2] - 15.0).abs() < 1e-12, "{zs:?}");
    }

    #[test]
    fn a_falling_breakline_and_degenerate_input() {
        assert_eq!(breakline(&[[0.0, 0.0], [4.0, 0.0]], 10.0, 6.0).unwrap(), [10.0, 6.0]);
        assert!(breakline(&[[1.0, 1.0], [1.0, 1.0]], 0.0, 1.0).is_none());
        assert!(breakline(&[[1.0, 1.0]], 0.0, 1.0).is_none());
    }

    #[test]
    fn a_2d_polyline_is_replaced_by_a_3d_one_on_its_layer() {
        use ocs_plugin_api::host::document::entities::LwPolyline;
        use ocs_plugin_api::host::document::types::Vector2;
        let mut lw = LwPolyline::from_points(vec![Vector2::new(0.0, 0.0), Vector2::new(10.0, 0.0)]);
        lw.common.layer = "RIVER".to_string();
        let t = target_of(Handle::NULL, &EntityType::LwPolyline(lw)).unwrap();
        let Some(Rebuilt::Replaces(EntityType::Polyline3D(p))) = rebuild(&t, 1.0, 3.0) else { panic!() };
        let zs: Vec<f64> = p.vertices.iter().map(|v| v.position.z).collect();
        assert_eq!(zs, [1.0, 3.0]);
        assert_eq!(p.common.layer, "RIVER");
    }

    #[test]
    fn a_3d_polyline_changes_in_place_and_keeps_its_layer() {
        let mut p3 = Polyline3D::from_points(vec![Vector3::new(0.0, 0.0, 9.0), Vector3::new(0.0, 8.0, 9.0), Vector3::new(0.0, 16.0, 9.0)]);
        p3.common.layer = "BREAK".to_string();
        let t = target_of(Handle::NULL, &EntityType::Polyline3D(p3)).unwrap();
        assert_eq!((t.first[2], t.last[2]), (9.0, 9.0));
        let Some(Rebuilt::InPlace(EntityType::Polyline3D(out))) = rebuild(&t, 100.0, 104.0) else { panic!() };
        let zs: Vec<f64> = out.vertices.iter().map(|v| v.position.z).collect();
        assert_eq!(zs, [100.0, 102.0, 104.0]);
        assert_eq!(out.common.layer, "BREAK");
        // No plan length: nothing to rebuild.
        let flat = Polyline3D::from_points(vec![Vector3::new(1.0, 1.0, 0.0), Vector3::new(1.0, 1.0, 5.0)]);
        assert!(rebuild(&target_of(Handle::NULL, &EntityType::Polyline3D(flat)).unwrap(), 0.0, 1.0).is_none());
    }

    #[test]
    fn the_last_values_carry_over() {
        let d = dialog((12.0, 5.0));
        let defaults: Vec<f64> = d
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Number { default, .. } => Some(*default),
                _ => None,
            })
            .collect();
        assert_eq!(defaults, [12.0, 17.0]);
        // The interval choice opens on the remembered interval (5 is the third).
        assert!(d.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Choice { default_index: 2, .. })));
    }

    #[test]
    fn only_3b_is_the_command() {
        assert!(command("3b") && command("3B") && !command("3pb"));
    }
}
