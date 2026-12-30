//! 3PB / 3PP / 3PV - RL blocks and points on a 3D polyline, ported from POLY2BLK.BAS,
//! POLY2PNT.BAS and P3TOBLOCKS.BAS.
//!
//! 3PB asks for an elevation increment, then puts the `PNT` block (its attribute holds the RL)
//! on layer `PID` at every level the selected 3D polyline crosses. 3PP does the same with
//! points. 3PV puts the `BH1` block, with the RL to 3 decimals, at every vertex.
//!
//! The levels are every multiple of the increment above the lower end of a segment, up to and
//! including its upper end, with the position interpolated along the segment. (The VBA put every
//! block at the point you clicked on the polyline, and mis-placed levels on segments running
//! exactly north-south; this places each one at its level.)

use crate::blocks::{dimscale, BlockTemplate};
use crate::jobs::{self, Edits};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::entities::Point;
use ocs_plugin_api::host::document::types::Vector3;
use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, HostSettingValue, InteractiveCommand, LayerConfig,
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Blocks,
    Points,
    Vertices,
}

pub fn command(name: &str) -> Option<Cmd> {
    match name.to_ascii_uppercase().as_str() {
        "3PB" => Some(Cmd::Blocks),
        "3PP" => Some(Cmd::Points),
        "3PV" => Some(Cmd::Vertices),
        _ => None,
    }
}

const LEVEL_BLOCK: &str = "PNT";
const LEVEL_LAYER: &str = "PID";
const VERTEX_BLOCK: &str = "BH1";

/// Every point where the polyline passes a multiple of `inc` in elevation.
pub fn level_points(verts: &[[f64; 3]], inc: f64) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    if inc <= 0.0 {
        return out;
    }
    let eps = inc * 1e-9;
    for w in verts.windows(2) {
        let (a, b) = if w[0][2] <= w[1][2] { (w[0], w[1]) } else { (w[1], w[0]) };
        let dz = b[2] - a[2];
        if dz.abs() < 1e-12 {
            continue;
        }
        let mut k = ((a[2] + eps) / inc).floor() + 1.0;
        while k * inc <= b[2] + eps {
            let z = k * inc;
            let t = (z - a[2]) / dz;
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), z]);
            k += 1.0;
        }
    }
    out
}

/// Decimal places of the level text for an increment (the VBA's `#0`, `#0.0`, `#0.00`).
pub fn decimals_for(inc: f64) -> usize {
    if inc > 0.9 {
        0
    } else if inc < 0.1 {
        2
    } else {
        1
    }
}

fn fmt(z: f64, decimals: usize) -> String {
    format!("{:.*}", decimals, z)
}

fn polylines(doc: &ocs_plugin_api::host::Document) -> HashMap<Handle, Vec<[f64; 3]>> {
    doc.entities()
        .filter_map(|e| match e {
            EntityType::Polyline3D(p) => Some((
                p.common.handle,
                p.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect(),
            )),
            _ => None,
        })
        .collect()
}

pub fn start(host: &mut dyn HostApi, cmd: Cmd) {
    let tag = match cmd {
        Cmd::Blocks => "3PB",
        Cmd::Points => "3PP",
        Cmd::Vertices => "3PV",
    };
    let current = match host.system_variable("CLAYER") {
        Some(HostSettingValue::Text(t)) if !t.is_empty() => t,
        _ => "0".to_string(),
    };
    let (polys, scale, template) = {
        let doc = host.document();
        let block = match cmd {
            Cmd::Blocks => Some(LEVEL_BLOCK),
            Cmd::Vertices => Some(VERTEX_BLOCK),
            Cmd::Points => None,
        };
        let template = match block.map(|b| BlockTemplate::load(doc, b)) {
            Some(Err(e)) => {
                host.push_error(&format!("{tag}: {e}."));
                return;
            }
            Some(Ok(t)) => Some(t),
            None => None,
        };
        (polylines(doc), dimscale(doc), template)
    };
    if polys.is_empty() {
        host.push_error(&format!("{tag}: there are no 3D polylines in this drawing."));
        return;
    }
    if cmd == Cmd::Points {
        // The lisp ends with PDMODE 32, PDSIZE 1 so the points can be seen.
        host.execute_command("SETVAR PDMODE 32");
        host.execute_command("SETVAR PDSIZE 1");
    }
    host.start_interactive(Box::new(Pick {
        cmd,
        tag,
        polys,
        template,
        scale,
        layer: if cmd == Cmd::Blocks { LEVEL_LAYER.to_string() } else { current },
        inc: None,
        hint: None,
    }));
}

struct Pick {
    cmd: Cmd,
    tag: &'static str,
    polys: HashMap<Handle, Vec<[f64; 3]>>,
    template: Option<BlockTemplate>,
    scale: f64,
    layer: String,
    inc: Option<f64>,
    hint: Option<String>,
}

impl Pick {
    fn wants_increment(&self) -> bool {
        self.cmd != Cmd::Vertices
    }
}

impl InteractiveCommand for Pick {
    fn prompt(&self) -> String {
        self.hint.clone().unwrap_or_else(|| {
            let what = match self.cmd {
                Cmd::Blocks => "place RL blocks",
                Cmd::Points => "place points",
                Cmd::Vertices => "label with blocks",
            };
            format!("{}  select the 3D polyline to {what}:", self.tag)
        })
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.wants_increment() && self.inc.is_none()).then(|| {
            DialogDef::new(format!("{} - elevation increment", self.tag)).with_control(DialogControl::Number {
                id: "inc".to_string(),
                label: "Elevation increment".to_string(),
                default: 1.0,
                min: Some(0.0001),
                max: None,
                step: Some(0.5),
            })
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        match response {
            DialogResponse::Submitted(v) => match v.get("inc") {
                Some(DialogValue::Number(n)) if *n > 0.0 && n.is_finite() => {
                    self.inc = Some(*n);
                    CommandStep::NeedPoint
                }
                _ => CommandStep::Cancel,
            },
            _ => CommandStep::Cancel,
        }
    }

    fn needs_object_pick(&self) -> bool {
        !self.wants_increment() || self.inc.is_some()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        let Some(verts) = self.polys.get(&handle) else {
            self.hint = Some(format!("{}  that is not a 3D polyline - select a 3D polyline:", self.tag));
            return CommandStep::NeedPoint;
        };
        let mut edits = Edits::default();
        let count;
        match self.cmd {
            Cmd::Blocks | Cmd::Points => {
                let inc = self.inc.unwrap_or(1.0);
                let pts = level_points(verts, inc);
                count = pts.len();
                let decimals = decimals_for(inc);
                for p in &pts {
                    edits.adds.push(match (&self.template, self.cmd) {
                        (Some(t), Cmd::Blocks) => t.instance(*p, self.scale, 0.0, &self.layer, &fmt(p[2], decimals)),
                        _ => {
                            let mut pt = Point::new();
                            pt.location = Vector3::new(p[0], p[1], p[2]);
                            pt.common.layer = self.layer.clone();
                            EntityType::Point(pt)
                        }
                    });
                }
                if self.cmd == Cmd::Blocks {
                    edits.layers.push(LayerConfig { name: LEVEL_LAYER.to_string(), ..Default::default() });
                }
            }
            Cmd::Vertices => {
                count = verts.len();
                if let Some(t) = &self.template {
                    for p in verts {
                        edits.adds.push(t.instance(*p, self.scale, 0.0, &self.layer, &fmt(p[2], 3)));
                    }
                }
            }
        }
        edits.message = Some(match self.cmd {
            Cmd::Points => format!("{}: placed {count} point(s).", self.tag),
            _ => format!("{}: placed {count} block(s).", self.tag),
        });
        jobs::submit(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[[f64; 3]], b: &[[f64; 3]]) {
        assert_eq!(a.len(), b.len(), "{a:?} vs {b:?}");
        for (p, q) in a.iter().zip(b) {
            assert!((0..3).all(|i| (p[i] - q[i]).abs() < 1e-9), "{a:?} != {b:?}");
        }
    }

    #[test]
    fn levels_along_a_rising_segment() {
        let v = [[0.0, 0.0, 0.0], [10.0, 0.0, 10.0]];
        close(
            &level_points(&v, 2.5),
            &[[2.5, 0.0, 2.5], [5.0, 0.0, 5.0], [7.5, 0.0, 7.5], [10.0, 0.0, 10.0]],
        );
    }

    #[test]
    fn levels_along_a_falling_segment_are_the_same_points() {
        let v = [[10.0, 0.0, 10.0], [0.0, 0.0, 0.0]];
        let mut got = level_points(&v, 5.0);
        got.sort_by(|a, b| a[2].total_cmp(&b[2]));
        close(&got, &[[5.0, 0.0, 5.0], [10.0, 0.0, 10.0]]);
    }

    #[test]
    fn levels_not_on_a_vertex() {
        // 7.2 -> 12.9: levels at 10 only, found 4/5.7 of the way along.
        let v = [[0.0, 0.0, 7.2], [5.7, 0.0, 12.9]];
        let got = level_points(&v, 10.0);
        assert_eq!(got.len(), 1);
        assert!((got[0][2] - 10.0).abs() < 1e-9 && (got[0][0] - 2.8).abs() < 1e-9, "{got:?}");
    }

    /// The VBA put every point of a segment running exactly north-south at its start; this
    /// interpolates in both directions.
    #[test]
    fn levels_on_a_north_south_segment_move_in_y() {
        let v = [[0.0, 0.0, 0.0], [0.0, 10.0, 10.0]];
        close(&level_points(&v, 5.0), &[[0.0, 5.0, 5.0], [0.0, 10.0, 10.0]]);
    }

    #[test]
    fn flat_segments_and_a_level_on_the_lower_vertex_give_nothing_extra() {
        assert!(level_points(&[[0.0, 0.0, 4.0], [9.0, 0.0, 4.0]], 1.0).is_empty());
        // Rising from exactly 10: the vertex is not repeated, the next level is 15.
        let got = level_points(&[[0.0, 0.0, 10.0], [10.0, 0.0, 20.0]], 5.0);
        close(&got, &[[5.0, 0.0, 15.0], [10.0, 0.0, 20.0]]);
        assert!(level_points(&[[0.0, 0.0, 0.0], [1.0, 0.0, 1.0]], 0.0).is_empty());
    }

    #[test]
    fn a_climb_through_a_level_at_a_vertex_is_placed_once() {
        let v = [[0.0, 0.0, 5.0], [5.0, 0.0, 10.0], [10.0, 0.0, 15.0]];
        let got = level_points(&v, 5.0);
        // 10 (end of the first segment), 15 (end of the second); not 10 twice.
        close(&got, &[[5.0, 0.0, 10.0], [10.0, 0.0, 15.0]]);
    }

    #[test]
    fn rl_text_decimals_follow_the_increment() {
        assert_eq!(decimals_for(5.0), 0);
        assert_eq!(decimals_for(1.0), 0);
        assert_eq!(decimals_for(0.9), 1);
        assert_eq!(decimals_for(0.5), 1);
        assert_eq!(decimals_for(0.1), 1);
        assert_eq!(decimals_for(0.05), 2);
        assert_eq!(fmt(124.9999999, 0), "125");
        assert_eq!(fmt(12.5, 1), "12.5");
        assert_eq!(fmt(12.0, 3), "12.000");
    }

    #[test]
    fn names() {
        assert_eq!(command("3pb"), Some(Cmd::Blocks));
        assert_eq!(command("3PP"), Some(Cmd::Points));
        assert_eq!(command("3pv"), Some(Cmd::Vertices));
        assert_eq!(command("3p2p"), None);
    }
}
