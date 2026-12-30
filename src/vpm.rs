//! VPM - viewport outline to model space, ported from VP-OUTLINE.LSP (Jimmy Bergmark).
//!
//! Select a viewport on a layout and run VPM - or, from the model space of a layout viewport
//! (MSPACE), run VPM and click inside it: a closed polyline on layer `VP` (colour 41) is
//! drawn in model space along the area the viewport shows. A clipped viewport follows its clip
//! boundary. The conversion follows the host's own viewport maths: with the DXF twist angle
//! `t`, paper = centre + R(t) * scale * (model - target) for a plan view.

use ocs_plugin_api::host::document::entities::{LwPolyline, Viewport};
use ocs_plugin_api::host::document::objects::ObjectType;
use ocs_plugin_api::host::document::types::{Color, Vector2};
use ocs_plugin_api::host::{
    CommandStep, Document, EntityType, Handle, HostApi, HostSettingValue, InteractiveCommand,
    LayerConfig, TableOperation,
};

const LAYER: &str = "VP";
const LAYER_COLOUR: i16 = 41;

/// What the outline needs from a viewport entity.
#[derive(Clone, Debug)]
pub struct Vp {
    pub center: [f64; 2],
    pub width: f64,
    pub height: f64,
    pub view_center: [f64; 2],
    pub target: [f64; 3],
    pub dir: [f64; 3],
    pub view_height: f64,
    /// DXF view twist, radians.
    pub twist: f64,
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

/// Screen right and up of the viewport in WCS: the arbitrary-axis DCS of the view direction,
/// turned by minus the view twist.
fn axes(vp: &Vp) -> ([f64; 3], [f64; 3]) {
    let n = unit(vp.dir);
    let x0 = if n[0].abs() < 1.0 / 64.0 && n[1].abs() < 1.0 / 64.0 {
        unit(cross([0.0, 1.0, 0.0], n))
    } else {
        unit(cross([0.0, 0.0, 1.0], n))
    };
    let y0 = cross(n, x0);
    let (s, c) = (-vp.twist).sin_cos();
    let x = [x0[0] * c + y0[0] * s, x0[1] * c + y0[1] * s, x0[2] * c + y0[2] * s];
    let y = [-x0[0] * s + y0[0] * c, -x0[1] * s + y0[1] * c, -x0[2] * s + y0[2] * c];
    (x, y)
}

/// A paper-space point of the viewport as a model-space XY (Z is dropped, as the lisp does).
pub fn paper_to_model(vp: &Vp, p: [f64; 2]) -> [f64; 2] {
    let (x, y) = axes(vp);
    let s = vp.height / vp.view_height;
    let u = vp.view_center[0] + (p[0] - vp.center[0]) / s;
    let v = vp.view_center[1] + (p[1] - vp.center[1]) / s;
    [vp.target[0] + x[0] * u + y[0] * v, vp.target[1] + x[1] * u + y[1] * v]
}

/// The outline in model space: the clip boundary's points (paper space) when given, else the
/// viewport rectangle.
pub fn outline(vp: &Vp, clip: Option<&[[f64; 2]]>) -> Vec<[f64; 2]> {
    let rect;
    let pts: &[[f64; 2]] = match clip {
        Some(c) => c,
        None => {
            let (hw, hh) = (vp.width.abs() / 2.0, vp.height.abs() / 2.0);
            let (cx, cy) = (vp.center[0], vp.center[1]);
            rect = [[cx - hw, cy - hh], [cx + hw, cy - hh], [cx + hw, cy + hh], [cx - hw, cy + hh]];
            &rect
        }
    };
    pts.iter().map(|&p| paper_to_model(vp, p)).collect()
}

pub(crate) fn area(pts: &[[f64; 2]]) -> f64 {
    let mut a = 0.0;
    for i in 0..pts.len() {
        let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
        a += p[0] * q[1] - q[0] * p[1];
    }
    a.abs() / 2.0
}

/// A viewport reduced to what its outline needs.
pub(crate) struct Cand {
    pub(crate) vp: Vp,
    /// Clip boundary points in paper space, when the viewport is clipped to a polyline.
    pub(crate) clip: Option<Vec<[f64; 2]>>,
    pub(crate) note: Option<String>,
}

impl Cand {
    pub(crate) fn outline(&self) -> Vec<[f64; 2]> {
        outline(&self.vp, self.clip.as_deref())
    }
}

/// `Err` carries an error to show (empty: skip quietly).
fn candidate(doc: &Document, v: &Viewport) -> Result<Cand, String> {
    if v.status.perspective {
        return Err("VPM: perspective viewports are not supported.".to_string());
    }
    if v.view_height.abs() < 1e-12 || v.height.abs() < 1e-12 {
        return Err(String::new());
    }
    let vp = Vp {
        center: [v.center.x, v.center.y],
        width: v.width,
        height: v.height,
        view_center: [v.view_center.x, v.view_center.y],
        target: [v.view_target.x, v.view_target.y, v.view_target.z],
        dir: [v.view_direction.x, v.view_direction.y, v.view_direction.z],
        view_height: v.view_height,
        twist: v.twist_angle,
    };
    let (mut clip, mut note) = (None, None);
    if !v.clip_boundary_handle.is_null() {
        match doc.get_entity(v.clip_boundary_handle) {
            Some(EntityType::LwPolyline(p)) => {
                clip = Some(p.vertices.iter().map(|q| [q.location.x, q.location.y]).collect::<Vec<_>>());
                if p.vertices.iter().any(|q| q.bulge != 0.0) {
                    note = Some("VPM: clip boundary arcs are drawn as straight segments.".to_string());
                }
            }
            _ => note = Some("VPM: clip boundary is not a polyline; used the viewport rectangle.".to_string()),
        }
    }
    Ok(Cand { vp, clip, note })
}

/// The viewports (not the sheet viewport) of a layout, found by the layout's block record. When
/// that finds none (the owner handle is not the block record in this drawing), every viewport
/// in the drawing: the click then decides which one it is.
pub(crate) fn layout_viewports(doc: &Document, layout: &str) -> Vec<Cand> {
    let block = doc.objects.values().find_map(|o| match o {
        ObjectType::Layout(l) if l.name.eq_ignore_ascii_case(layout) => Some(l.block_record),
        _ => None,
    });
    let collect = |only_layout: bool| -> Vec<Cand> {
        doc.entities()
            .filter_map(|e| match e {
                EntityType::Viewport(v)
                    if v.id > 1
                        && (!only_layout || block.map_or(true, |b| v.common.owner_handle == b)) =>
                {
                    candidate(doc, v).ok()
                }
                _ => None,
            })
            .collect()
    };
    let mine = collect(true);
    if mine.is_empty() {
        collect(false)
    } else {
        mine
    }
}

/// For the "none found" message: how many viewport entities the drawing has.
pub(crate) fn viewport_counts(doc: &Document) -> (usize, usize) {
    let all = doc.entities().filter(|e| matches!(e, EntityType::Viewport(_))).count();
    let content = doc
        .entities()
        .filter(|e| matches!(e, EntityType::Viewport(v) if v.id > 1))
        .count();
    (all, content)
}

pub fn contains(poly: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn polyline(pts: &[[f64; 2]]) -> EntityType {
    let mut pl = LwPolyline::from_points(pts.iter().map(|p| Vector2::new(p[0], p[1])).collect());
    pl.is_closed = true;
    pl.common.layer = LAYER.to_string();
    EntityType::LwPolyline(pl)
}

fn make_layer(host: &mut dyn HostApi) {
    host.add_layer(LayerConfig {
        name: LAYER.to_string(),
        color: Some(Color::from_index(LAYER_COLOUR)),
        ..Default::default()
    });
}

pub fn run(host: &mut dyn HostApi) {
    let layout = match host.system_variable("CTAB") {
        Some(HostSettingValue::Text(t)) => t,
        _ => String::new(),
    };
    if layout.is_empty() || layout.eq_ignore_ascii_case("Model") {
        host.push_error("VPM: go to a layout, select a viewport (or activate it and click inside), then run VPM.");
        return;
    }
    // A viewport selected in paper space.
    let selected: Vec<Handle> = host.selection();
    let mut picked = Vec::new();
    {
        let doc = host.document();
        for h in selected {
            if let Some(EntityType::Viewport(v)) = doc.get_entity(h) {
                if v.id > 1 {
                    picked.push(candidate(doc, v));
                }
            }
        }
    }
    if picked.is_empty() {
        // Nothing selected: the viewport is the active one (model space of the layout). The host
        // does not tell a plugin which that is, so the user clicks inside it.
        let cands = layout_viewports(host.document(), &layout);
        if cands.is_empty() {
            let (all, content) = viewport_counts(host.document());
            host.push_error(&format!(
                "VPM: no usable viewports found ({all} viewport entities in the drawing, {content} besides the sheet viewports)."
            ));
            return;
        }
        make_layer(host);
        host.start_interactive(Box::new(Pick { cands, hint: None }));
        return;
    }
    let mut outlines: Vec<Vec<[f64; 2]>> = Vec::new();
    for c in picked {
        match c {
            Ok(c) => {
                if let Some(n) = &c.note {
                    host.push_output(n);
                }
                let pts = c.outline();
                if pts.len() < 3 || area(&pts) < 1e-9 {
                    host.push_error("VPM: the viewport looks along the XY plane, so its outline has no area.");
                } else {
                    outlines.push(pts);
                }
            }
            Err(m) if !m.is_empty() => host.push_error(&m),
            Err(_) => {}
        }
    }
    if outlines.is_empty() {
        return;
    }

    host.begin_undo_group("VPM");
    make_layer(host);
    // add_entity goes to the current space, so draw from the Model tab and come back.
    let back = host
        .table_operation(TableOperation::LayoutSetCurrent { name: "Model".to_string() })
        .is_ok();
    let mut drawn = 0;
    for pts in &outlines {
        if !host.add_entity(polyline(pts)).is_null() {
            drawn += 1;
        }
    }
    if back {
        let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: layout });
    }
    host.end_undo_group();
    host.push_output(&format!("VPM: drew {drawn} outline(s) on layer {LAYER} in model space."));
}

/// The viewport whose model-space outline holds the click (the smallest, if several do).
pub(crate) fn viewport_at(cands: &[Cand], p: [f64; 2]) -> Option<&Cand> {
    cands
        .iter()
        .map(|c| (c, c.outline()))
        .filter(|(_, o)| o.len() >= 3 && contains(o, p))
        .min_by(|(_, a), (_, b)| area(a).total_cmp(&area(b)))
        .map(|(c, _)| c)
}

/// The click is inside a viewport's rectangle on the sheet, so it was made in paper space.
pub(crate) fn on_sheet(cands: &[Cand], p: [f64; 2]) -> bool {
    cands.iter().any(|c| {
        let (hw, hh) = (c.vp.width.abs() / 2.0, c.vp.height.abs() / 2.0);
        (p[0] - c.vp.center[0]).abs() <= hw && (p[1] - c.vp.center[1]).abs() <= hh
    })
}

/// MSPACE: a click inside the active viewport tells which viewport it is - the click is in model
/// space, so the viewport is the one whose outline contains it (the smallest, if several do).
/// With a viewport's model space active the host draws into model space, so the outline is
/// committed straight from here.
struct Pick {
    cands: Vec<Cand>,
    hint: Option<&'static str>,
}

impl InteractiveCommand for Pick {
    fn prompt(&self) -> String {
        self.hint
            .unwrap_or("VPM  click inside the active viewport:")
            .to_string()
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let p = [pt[0], pt[1]];
        if let Some(c) = viewport_at(&self.cands, p) {
            return CommandStep::CommitAndEnd(polyline(&c.outline()));
        }
        self.hint = Some(if on_sheet(&self.cands, p) {
            "VPM  that is paper space - select the viewport and run VPM, or click inside the active viewport:"
        } else {
            "VPM  no viewport on this layout shows that point - click inside the active viewport:"
        });
        CommandStep::NeedPoint
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 200 x 100 viewport centred at (100,100) on the sheet showing 50 model units of height,
    /// so 2 paper units per model unit, looking at (1000,2000).
    fn plan(twist_deg: f64) -> Vp {
        Vp {
            center: [100.0, 100.0],
            width: 200.0,
            height: 100.0,
            view_center: [0.0, 0.0],
            target: [1000.0, 2000.0, 0.0],
            dir: [0.0, 0.0, 1.0],
            view_height: 50.0,
            twist: twist_deg.to_radians(),
        }
    }

    fn close(a: &[[f64; 2]], b: &[[f64; 2]]) {
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().zip(b) {
            assert!((p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn untwisted_plan_view_rectangle() {
        close(
            &outline(&plan(0.0), None),
            &[[950.0, 1975.0], [1050.0, 1975.0], [1050.0, 2025.0], [950.0, 2025.0]],
        );
    }

    /// Ground truth from the host's model-to-paper transform: paper = centre + R(90 deg) * 2 *
    /// (model - target), so the sheet's lower-left corner (0,50) shows model (975,2050).
    #[test]
    fn twisted_plan_view_matches_the_host_transform() {
        close(
            &outline(&plan(90.0), None),
            &[[975.0, 2050.0], [975.0, 1950.0], [1025.0, 1950.0], [1025.0, 2050.0]],
        );
    }

    #[test]
    fn view_center_offsets_the_view() {
        let mut vp = plan(0.0);
        vp.view_center = [10.0, -5.0];
        close(&outline(&vp, None)[..1], &[[960.0, 1970.0]]);
    }

    #[test]
    fn clip_boundary_points_are_mapped_instead_of_the_rectangle() {
        let clip = [[100.0, 100.0], [120.0, 100.0], [120.0, 110.0]];
        close(&outline(&plan(0.0), Some(&clip)), &[[1000.0, 2000.0], [1010.0, 2000.0], [1010.0, 2005.0]]);
    }

    fn viewport(id: i16) -> Viewport {
        let mut v = Viewport::new();
        v.id = id;
        v.center.x = 100.0;
        v.center.y = 100.0;
        v.width = 200.0;
        v.height = 100.0;
        v.view_height = 50.0;
        v
    }

    /// A viewport whose owner is not the layout's block record is still found (the click then
    /// decides); the sheet viewport (id 1) never is.
    #[test]
    fn layout_viewports_falls_back_to_every_viewport() {
        let mut doc = Document::new();
        doc.add_entity(EntityType::Viewport(Box::new(viewport(1)))).unwrap();
        doc.add_entity(EntityType::Viewport(Box::new(viewport(2)))).unwrap();
        let found = layout_viewports(&doc, "Layout1");
        assert_eq!(found.len(), 1, "the sheet viewport is skipped, the other found");
        assert_eq!(viewport_counts(&doc), (2, 1));
    }

    #[test]
    fn contains_is_a_point_in_polygon_test() {
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(contains(&sq, [5.0, 5.0]));
        assert!(!contains(&sq, [15.0, 5.0]));
        assert!(!contains(&sq, [5.0, -1.0]));
        // An L shape: the notch is outside.
        let l = [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [5.0, 5.0], [5.0, 10.0], [0.0, 10.0]];
        assert!(contains(&l, [2.0, 8.0]) && !contains(&l, [8.0, 8.0]));
    }

    /// The click picks the viewport whose model-space outline holds it.
    #[test]
    fn a_click_picks_the_viewport_that_shows_the_point() {
        let near = plan(0.0); // shows (950..1050, 1975..2025)
        let mut far = plan(0.0);
        far.target = [5000.0, 5000.0, 0.0]; // shows (4950..5050, 4975..5025)
        let mut p = Pick {
            cands: vec![
                Cand { vp: near, clip: None, note: None },
                Cand { vp: far, clip: None, note: None },
            ],
            hint: None,
        };
        match p.on_point([5000.0, 5000.0, 0.0]) {
            CommandStep::CommitAndEnd(EntityType::LwPolyline(pl)) => {
                let xs: Vec<f64> = pl.vertices.iter().map(|v| v.location.x).collect();
                assert!(xs.iter().all(|x| (4950.0..=5050.0).contains(x)), "{xs:?}");
                assert_eq!(pl.common.layer, "VP");
                assert!(pl.is_closed);
            }
            _ => panic!("expected the outline of the far viewport"),
        }
        // Nothing shows this point: asks again.
        assert!(matches!(p.on_point([0.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert!(p.prompt().contains("no viewport"));
    }

    #[test]
    fn front_view_outline_has_no_area_in_plan() {
        let mut vp = plan(0.0);
        vp.dir = [0.0, -1.0, 0.0];
        assert!(area(&outline(&vp, None)) < 1e-9);
    }
}
