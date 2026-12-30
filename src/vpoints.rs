//! 3V - a point at every vertex of the selected 2D and 3D polylines, and at the ends of lines.
//!
//! The points go on the current layer. A position that comes up more than once (two lines
//! meeting, the closing vertex of a polyline) gets one point.

use crate::jobs::{self, Edits};
use ocs_plugin_api::host::document::entities::Point;
use ocs_plugin_api::host::document::types::Vector3;
use ocs_plugin_api::host::{EntityType, HostApi, HostSettingValue};
use std::collections::HashSet;

pub fn command(name: &str) -> bool {
    name.eq_ignore_ascii_case("3V")
}

/// The vertices of a polyline (2D, heavy 2D or 3D) or the two ends of a line; empty for anything
/// else.
pub fn vertices(e: &EntityType) -> Vec<[f64; 3]> {
    match e {
        EntityType::LwPolyline(p) => p.vertices.iter().map(|v| [v.location.x, v.location.y, p.elevation]).collect(),
        EntityType::Polyline2D(p) => p.vertices.iter().map(|v| [v.location.x, v.location.y, p.elevation]).collect(),
        EntityType::Polyline3D(p) => p.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect(),
        EntityType::Line(l) => vec![[l.start.x, l.start.y, l.start.z], [l.end.x, l.end.y, l.end.z]],
        _ => Vec::new(),
    }
}

/// The distinct positions, in the order met (positions within a micro-unit are the same).
pub fn distinct(points: impl IntoIterator<Item = [f64; 3]>) -> Vec<[f64; 3]> {
    let mut seen = HashSet::new();
    let key = |p: &[f64; 3]| (0..3).map(|i| (p[i] * 1e6).round() as i64).collect::<Vec<_>>();
    points.into_iter().filter(|p| seen.insert(key(p))).collect()
}

pub fn run(host: &mut dyn HostApi) {
    let selected = host.selection();
    if selected.is_empty() {
        host.push_error("3V: select the polylines and lines first, then run 3V.");
        return;
    }
    let layer = match host.system_variable("CLAYER") {
        Some(HostSettingValue::Text(t)) if !t.is_empty() => t,
        _ => "0".to_string(),
    };
    let (mut all, mut ignored) = (Vec::new(), 0usize);
    {
        let doc = host.document();
        for h in selected {
            let Some(e) = doc.get_entity(h) else { continue };
            let v = vertices(e);
            if v.is_empty() {
                ignored += 1;
            }
            all.extend(v);
        }
    }
    let total = all.len();
    let points = distinct(all);
    let mut edits = Edits::default();
    for p in &points {
        let mut pt = Point::new();
        pt.location = Vector3::new(p[0], p[1], p[2]);
        pt.common.layer = layer.clone();
        edits.adds.push(EntityType::Point(pt));
    }
    let mut msg = format!("3V: {} point(s) placed on layer {layer}.", points.len());
    if total > points.len() {
        msg.push_str(&format!("\n{} repeated position(s) got one point.", total - points.len()));
    }
    if ignored > 0 {
        msg.push_str(&format!("\n{ignored} selected object(s) were not polylines or lines and were ignored."));
    }
    edits.message = Some(msg);
    jobs::run(host, "3V", edits);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::document::entities::{Line, LwPolyline, Polyline3D};
    use ocs_plugin_api::host::document::types::Vector2;

    #[test]
    fn a_2d_polyline_gives_its_vertices_at_its_elevation() {
        let mut p = LwPolyline::from_points(vec![Vector2::new(1.0, 2.0), Vector2::new(3.0, 4.0), Vector2::new(5.0, 6.0)]);
        p.elevation = 12.5;
        assert_eq!(vertices(&EntityType::LwPolyline(p)), [[1.0, 2.0, 12.5], [3.0, 4.0, 12.5], [5.0, 6.0, 12.5]]);
    }

    #[test]
    fn a_3d_polyline_gives_its_vertices_and_a_line_its_ends() {
        let p = Polyline3D::from_points(vec![Vector3::new(0.0, 0.0, 1.0), Vector3::new(1.0, 0.0, 2.0)]);
        assert_eq!(vertices(&EntityType::Polyline3D(p)), [[0.0, 0.0, 1.0], [1.0, 0.0, 2.0]]);
        let l = Line::from_points(Vector3::new(5.0, 5.0, 5.0), Vector3::new(6.0, 7.0, 8.0));
        assert_eq!(vertices(&EntityType::Line(l)), [[5.0, 5.0, 5.0], [6.0, 7.0, 8.0]]);
    }

    #[test]
    fn other_objects_give_nothing() {
        assert!(vertices(&EntityType::Point(Point::new())).is_empty());
    }

    #[test]
    fn a_shared_position_gets_one_point() {
        // Two lines meeting at (1,1,0), and a position that differs only by float noise.
        let pts = distinct([[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0 + 1e-9, 1.0, 0.0], [2.0, 2.0, 0.0]]);
        assert_eq!(pts, [[0.0, 0.0, 0.0], [1.0, 1.0, 0.0], [2.0, 2.0, 0.0]]);
        // A different elevation is a different point.
        assert_eq!(distinct([[1.0, 1.0, 0.0], [1.0, 1.0, 5.0]]).len(), 2);
    }

    #[test]
    fn only_3v_is_the_command() {
        assert!(command("3v") && command("3V") && !command("3pv"));
    }
}
