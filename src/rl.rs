//! RLD / RLG - RL difference and grade between two points, ported from BKD_RLDIFF and BKD_GRADE
//! (CONTOURS.BAS). Pick two points; a text and a line join them, on layer `RLDIFF` / `GRADE`.

use crate::blocks::dimscale;
use crate::jobs::{self, Edits};
use ocs_plugin_api::host::document::entities::{Line, Text};
use ocs_plugin_api::host::document::types::Vector3;
use ocs_plugin_api::host::{
    CommandStep, EntityType, HostApi, InteractiveCommand, LayerConfig, PreviewWire,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Diff,
    Grade,
}

pub fn command(name: &str) -> Option<Cmd> {
    match name.to_ascii_uppercase().as_str() {
        "RLD" => Some(Cmd::Diff),
        "RLG" => Some(Cmd::Grade),
        _ => None,
    }
}

/// What the two points say: the label, and the lines the lisp showed in a message box.
pub struct Reading {
    pub label: String,
    pub info: Vec<String>,
}

/// `Err` when the points have no grade (the lisp stopped with a division by zero).
pub fn read(cmd: Cmd, a: [f64; 3], b: [f64; 3]) -> Result<Reading, String> {
    let dz = b[2] - a[2];
    match cmd {
        Cmd::Diff => Ok(Reading { label: format!("{:.1}", dz), info: vec![format!("The RLDiff of the 2 points is: {:.1}", dz)] }),
        Cmd::Grade => {
            let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
            if dz == 0.0 || len == 0.0 {
                return Err("the two points have no grade (same elevation, or directly above each other)".to_string());
            }
            let slope = len / dz;
            let percent = 100.0 * dz / len;
            let angle = (dz / len).atan().to_degrees();
            Ok(Reading {
                label: format!("1: {:.3}", slope),
                info: vec![
                    "The slope of the 2 points is:".to_string(),
                    format!("1: {:.3}", slope),
                    format!("{:.3} %", percent),
                    format!("{:.1}", angle),
                ],
            })
        }
    }
}

pub fn start(host: &mut dyn HostApi, cmd: Cmd) {
    let scale = dimscale(host.document());
    host.start_interactive(Box::new(TwoPoints { cmd, first: None, scale }));
}

struct TwoPoints {
    cmd: Cmd,
    first: Option<[f64; 3]>,
    scale: f64,
}

impl InteractiveCommand for TwoPoints {
    fn prompt(&self) -> String {
        let tag = if self.cmd == Cmd::Diff { "RLD" } else { "RLG" };
        format!("{tag}  enter a point:")
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let Some(a) = self.first else {
            self.first = Some(pt);
            return CommandStep::NeedPoint;
        };
        let (layer, tag, height) = match self.cmd {
            Cmd::Diff => ("RLDIFF", "RLD", 2.5),
            Cmd::Grade => ("GRADE", "RLG", 2.5 * self.scale),
        };
        let mut edits = Edits::default();
        match read(self.cmd, a, pt) {
            Err(e) => edits.error = Some(format!("{tag}: {e}.")),
            Ok(r) => {
                edits.layers.push(LayerConfig { name: layer.to_string(), ..Default::default() });
                let mut text = Text::with_value(r.label, Vector3::new(a[0], a[1], a[2])).with_height(height);
                text.common.layer = layer.to_string();
                let mut line = Line::from_points(Vector3::new(a[0], a[1], a[2]), Vector3::new(pt[0], pt[1], pt[2]));
                line.common.layer = layer.to_string();
                edits.adds.push(EntityType::Text(text));
                edits.adds.push(EntityType::Line(line));
                edits.message = Some(r.info.join("\n"));
            }
        }
        jobs::submit(edits)
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.first {
            Some(a) => vec![PreviewWire::line(a, pt, None)],
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rl_difference_is_signed_with_one_decimal() {
        let r = read(Cmd::Diff, [0.0, 0.0, 10.0], [5.0, 0.0, 12.34]).unwrap();
        assert_eq!(r.label, "2.3");
        let r = read(Cmd::Diff, [0.0, 0.0, 10.0], [5.0, 0.0, 7.5]).unwrap();
        assert_eq!(r.label, "-2.5");
    }

    /// 10 m along, 2 m up: 1 in 5, 20 %, 11.3 degrees.
    #[test]
    fn grade_matches_the_lisp_formulae() {
        let r = read(Cmd::Grade, [0.0, 0.0, 0.0], [6.0, 8.0, 2.0]).unwrap();
        assert_eq!(r.label, "1: 5.000");
        assert_eq!(r.info, ["The slope of the 2 points is:", "1: 5.000", "20.000 %", "11.3"]);
    }

    #[test]
    fn a_falling_grade_is_negative() {
        let r = read(Cmd::Grade, [0.0, 0.0, 2.0], [10.0, 0.0, 0.0]).unwrap();
        assert_eq!(r.label, "1: -5.000");
        assert_eq!(r.info[2], "-20.000 %");
    }

    #[test]
    fn a_flat_grade_is_refused() {
        assert!(read(Cmd::Grade, [0.0, 0.0, 3.0], [9.0, 0.0, 3.0]).is_err());
        assert!(read(Cmd::Grade, [1.0, 1.0, 0.0], [1.0, 1.0, 5.0]).is_err());
    }
}
