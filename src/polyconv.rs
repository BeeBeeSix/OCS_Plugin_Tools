//! 3P2P / 2P3P / 3P0 / 3DF / 3DL - polyline conversions, ported from POLYEDIT.BAS,
//! POLY2TOPOLY3.BAS and SPLINE.BAS. They work on the objects you have selected.
//!
//! Where the VBA rebuilt an object on the current layer, this keeps its layer (and for 3P0 and
//! 3P2P its closed flag too): 2P3P and 3P0 changed the layer of everything they touched.

use crate::jobs::{self, Edits};
use ocs_plugin_api::host::document::entities::{LwPolyline, Polyline3D};
use ocs_plugin_api::host::document::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::{EntityType, HostApi};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Conv {
    /// 3D polylines to 2D (lightweight) polylines at the first vertex's elevation.
    ToPoly2d,
    /// 2D polylines to 3D polylines at their elevation.
    ToPoly3d,
    /// 3D polylines flattened to the elevation of their first vertex.
    Flatten,
    /// 3D faces to closed 3D polylines.
    FaceToPoly,
    /// Lines to 3D polylines, in red.
    LineToPoly,
}

pub fn command(name: &str) -> Option<(Conv, &'static str)> {
    Some(match name.to_ascii_uppercase().as_str() {
        "3P2P" => (Conv::ToPoly2d, "3P2P"),
        "2P3P" => (Conv::ToPoly3d, "2P3P"),
        "3P0" => (Conv::Flatten, "3P0"),
        "3DF" => (Conv::FaceToPoly, "3DF"),
        "3DL" => (Conv::LineToPoly, "3DL"),
        _ => return None,
    })
}

fn what(c: Conv) -> &'static str {
    match c {
        Conv::ToPoly2d | Conv::Flatten => "3D polylines",
        Conv::ToPoly3d => "2D polylines",
        Conv::FaceToPoly => "3D faces",
        Conv::LineToPoly => "lines",
    }
}

pub enum Change {
    /// A new object takes the old one's place.
    Replace(EntityType),
    /// The object itself changes.
    Update(EntityType),
}

fn poly3d(points: Vec<Vector3>, layer: &str) -> Polyline3D {
    let mut p = Polyline3D::from_points(points);
    p.common.layer = layer.to_string();
    p
}

/// What `c` makes of `e`, or `None` if `e` is not what `c` works on.
pub fn convert(c: Conv, e: &EntityType) -> Option<Change> {
    match (c, e) {
        (Conv::ToPoly2d, EntityType::Polyline3D(p)) if !p.vertices.is_empty() => {
            let pts = p.vertices.iter().map(|v| Vector2::new(v.position.x, v.position.y)).collect();
            let mut lw = LwPolyline::from_points(pts);
            lw.elevation = p.vertices[0].position.z;
            lw.is_closed = p.flags.closed;
            lw.plinegen = true;
            lw.common.layer = p.common.layer.clone();
            Some(Change::Replace(EntityType::LwPolyline(lw)))
        }
        (Conv::ToPoly3d, EntityType::LwPolyline(lw)) if !lw.vertices.is_empty() => {
            let pts = lw.vertices.iter().map(|v| Vector3::new(v.location.x, v.location.y, lw.elevation)).collect();
            let mut p = poly3d(pts, &lw.common.layer);
            p.flags.closed = lw.is_closed;
            p.flags.linetype_continuous = true;
            Some(Change::Replace(EntityType::Polyline3D(p)))
        }
        (Conv::ToPoly3d, EntityType::Polyline2D(pl)) if !pl.vertices.is_empty() => {
            let pts = pl.vertices.iter().map(|v| Vector3::new(v.location.x, v.location.y, pl.elevation)).collect();
            let mut p = poly3d(pts, &pl.common.layer);
            p.flags.closed = pl.is_closed();
            p.flags.linetype_continuous = true;
            Some(Change::Replace(EntityType::Polyline3D(p)))
        }
        (Conv::Flatten, EntityType::Polyline3D(p)) if !p.vertices.is_empty() => {
            let mut flat = p.clone();
            let z = flat.vertices[0].position.z;
            for v in &mut flat.vertices {
                v.position.z = z;
            }
            Some(Change::Update(EntityType::Polyline3D(flat)))
        }
        (Conv::FaceToPoly, EntityType::Face3D(f)) => {
            let pts = vec![f.first_corner, f.second_corner, f.third_corner, f.fourth_corner, f.first_corner];
            Some(Change::Replace(EntityType::Polyline3D(poly3d(pts, &f.common.layer))))
        }
        (Conv::LineToPoly, EntityType::Line(l)) => {
            let mut p = poly3d(vec![l.start, l.end], &l.common.layer);
            p.common.color = Color::from_index(1);
            Some(Change::Replace(EntityType::Polyline3D(p)))
        }
        _ => None,
    }
}

pub fn run(host: &mut dyn HostApi, c: Conv, tag: &str) {
    let selected = host.selection();
    if selected.is_empty() {
        host.push_error(&format!("{tag}: select the {} first, then run {tag}.", what(c)));
        return;
    }
    let mut edits = Edits::default();
    let (mut done, mut skipped) = (0usize, 0usize);
    {
        let doc = host.document();
        for h in selected {
            let Some(e) = doc.get_entity(h) else { continue };
            match convert(c, e) {
                Some(Change::Replace(new)) => {
                    edits.adds.push(new);
                    edits.removes.push(h);
                    done += 1;
                }
                Some(Change::Update(new)) => {
                    edits.updates.push(new);
                    done += 1;
                }
                None => skipped += 1,
            }
        }
    }
    let mut lines = vec![format!("{tag}: converted {done} object(s).")];
    if skipped > 0 && c == Conv::Flatten {
        lines.push(format!("You selected {skipped} object(s) that could not be converted to FLAT 3D polylines."));
    } else if skipped > 0 {
        lines.push(format!("{skipped} selected object(s) were not {} and were left alone.", what(c)));
    }
    edits.message = Some(lines.join("\n"));
    jobs::run(host, tag, edits);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::document::entities::{Face3D, Line};

    fn p3(pts: &[[f64; 3]], layer: &str) -> EntityType {
        EntityType::Polyline3D(poly3d(pts.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect(), layer))
    }

    fn replaced(c: Option<Change>) -> EntityType {
        match c {
            Some(Change::Replace(e)) => e,
            _ => panic!("expected a replacement"),
        }
    }

    #[test]
    fn a_3d_polyline_becomes_a_2d_one_at_the_first_elevation() {
        let e = p3(&[[0.0, 0.0, 5.0], [10.0, 0.0, 6.0], [10.0, 10.0, 9.0]], "BREAK");
        let EntityType::LwPolyline(lw) = replaced(convert(Conv::ToPoly2d, &e)) else { panic!() };
        assert_eq!(lw.vertices.len(), 3);
        assert_eq!((lw.vertices[1].location.x, lw.vertices[2].location.y), (10.0, 10.0));
        assert_eq!(lw.elevation, 5.0);
        assert_eq!(lw.common.layer, "BREAK");
        assert!(lw.plinegen && !lw.is_closed);
    }

    #[test]
    fn a_2d_polyline_becomes_a_3d_one_at_its_elevation() {
        let mut lw = LwPolyline::from_points(vec![Vector2::new(1.0, 2.0), Vector2::new(3.0, 4.0)]);
        lw.elevation = 12.5;
        lw.is_closed = true;
        lw.common.layer = "CONT".to_string();
        let EntityType::Polyline3D(p) = replaced(convert(Conv::ToPoly3d, &EntityType::LwPolyline(lw))) else { panic!() };
        let zs: Vec<f64> = p.vertices.iter().map(|v| v.position.z).collect();
        assert_eq!(zs, [12.5, 12.5]);
        assert_eq!(p.vertices[1].position.x, 3.0);
        assert!(p.flags.closed && p.flags.linetype_continuous);
        assert_eq!(p.common.layer, "CONT");
    }

    #[test]
    fn flattening_sets_every_z_to_the_first_and_keeps_the_rest() {
        let e = p3(&[[0.0, 0.0, 5.0], [10.0, 0.0, 8.0], [20.0, 5.0, 1.0]], "BREAK");
        let Some(Change::Update(EntityType::Polyline3D(p))) = convert(Conv::Flatten, &e) else { panic!() };
        assert!(p.vertices.iter().all(|v| v.position.z == 5.0));
        assert_eq!(p.vertices[2].position.x, 20.0);
        assert_eq!(p.common.layer, "BREAK");
    }

    #[test]
    fn a_face_becomes_a_closed_five_point_polyline() {
        let f = Face3D::new(
            Vector3::new(0.0, 0.0, 1.0),
            Vector3::new(4.0, 0.0, 2.0),
            Vector3::new(4.0, 4.0, 3.0),
            Vector3::new(0.0, 4.0, 4.0),
        );
        let EntityType::Polyline3D(p) = replaced(convert(Conv::FaceToPoly, &EntityType::Face3D(f))) else { panic!() };
        assert_eq!(p.vertices.len(), 5);
        assert_eq!(p.vertices[4].position, p.vertices[0].position);
        assert_eq!(p.vertices[2].position.z, 3.0);
    }

    #[test]
    fn a_line_becomes_a_red_two_point_polyline() {
        let l = Line::from_points(Vector3::new(0.0, 0.0, 1.0), Vector3::new(5.0, 5.0, 2.0));
        let EntityType::Polyline3D(p) = replaced(convert(Conv::LineToPoly, &EntityType::Line(l))) else { panic!() };
        assert_eq!(p.vertices.len(), 2);
        assert_eq!(p.vertices[1].position.z, 2.0);
        assert_eq!(p.common.color, Color::from_index(1));
    }

    #[test]
    fn other_objects_are_not_converted() {
        let line = EntityType::Line(Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 1.0, 1.0)));
        for c in [Conv::ToPoly2d, Conv::ToPoly3d, Conv::Flatten, Conv::FaceToPoly] {
            assert!(convert(c, &line).is_none(), "{c:?}");
        }
        assert!(convert(Conv::LineToPoly, &p3(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]], "0")).is_none());
    }

    #[test]
    fn names() {
        assert_eq!(command("3p2p").map(|c| c.0), Some(Conv::ToPoly2d));
        assert!(command("S2P").is_none());
        assert!(command("3pb").is_none());
    }
}
