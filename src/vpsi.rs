//! VPSI - viewport scale information, ported from VPSI.LSP.
//!
//! Select a viewport on a layout and run VPSI - or, from the model space of a layout viewport
//! (MSPACE), run VPSI and click inside it: it prints `VPSCALE = 1:N` with
//! N = 1000 / (viewport height / view height), as the lisp does (paper in mm, model in m).

use crate::vpm::{layout_viewports, on_sheet, viewport_at, viewport_counts, Cand};
use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, HostSettingValue, InteractiveCommand,
};

/// The text after `1:` for a viewport `paper_height` high showing `view_height` model units.
pub fn scale_text(paper_height: f64, view_height: f64) -> String {
    let n = 1000.0 / (paper_height / view_height);
    let s = format!("{:.2}", n);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn run(host: &mut dyn HostApi) {
    let layout = match host.system_variable("CTAB") {
        Some(HostSettingValue::Text(t)) => t,
        _ => String::new(),
    };
    if layout.is_empty() || layout.eq_ignore_ascii_case("Model") {
        host.push_error("VPSI: go to a layout, select a viewport, then run VPSI.");
        return;
    }
    let selected: Vec<Handle> = host.selection();
    let mut found: Vec<(i16, String)> = Vec::new();
    for h in selected {
        let Some(EntityType::Viewport(v)) = host.document().get_entity(h) else { continue };
        if v.id <= 1 {
            continue; // the layout's own sheet viewport
        }
        if v.status.perspective {
            host.push_error("VPSI: viewports with perspective view on are not allowed.");
            continue;
        }
        if v.height.abs() < 1e-12 || v.view_height.abs() < 1e-12 {
            continue;
        }
        found.push((v.id, scale_text(v.height.abs(), v.view_height.abs())));
    }
    if found.is_empty() {
        // Nothing selected: the viewport is the active one (model space of the layout). The host
        // does not tell a plugin which that is, so the user clicks inside it.
        let cands = layout_viewports(host.document(), &layout);
        if cands.is_empty() {
            let (all, content) = viewport_counts(host.document());
            host.push_error(&format!(
                "VPSI: no usable viewports found ({all} viewport entities in the drawing, {content} besides the sheet viewports)."
            ));
            return;
        }
        host.start_interactive(Box::new(ScalePick { cands, hint: None }));
        return;
    }
    let several = found.len() > 1;
    for (id, text) in found {
        if several {
            host.push_output(&format!("Viewport {id}: VPSCALE = 1:{text}"));
        } else {
            host.push_output(&format!("VPSCALE = 1:{text}"));
        }
    }
}

/// MSPACE: each click inside a viewport shows its scale in the prompt; Enter finishes.
struct ScalePick {
    cands: Vec<Cand>,
    hint: Option<String>,
}

impl InteractiveCommand for ScalePick {
    fn prompt(&self) -> String {
        self.hint
            .clone()
            .unwrap_or_else(|| "VPSI  click inside the active viewport:".to_string())
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let p = [pt[0], pt[1]];
        self.hint = Some(match viewport_at(&self.cands, p) {
            Some(c) => format!(
                "VPSI  VPSCALE = 1:{}  - click inside another viewport, or press Enter to finish:",
                scale_text(c.vp.height.abs(), c.vp.view_height.abs())
            ),
            None if on_sheet(&self.cands, p) => {
                "VPSI  that is paper space - select the viewport and run VPSI, or click inside the active viewport:".to_string()
            }
            None => "VPSI  no viewport on this layout shows that point - click inside the active viewport:".to_string(),
        });
        CommandStep::NeedPoint
    }

    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpm::Vp;

    fn cand(target_x: f64, paper_h: f64, view_h: f64) -> Cand {
        Cand {
            vp: Vp {
                center: [100.0, 100.0],
                width: 200.0,
                height: paper_h,
                view_center: [0.0, 0.0],
                target: [target_x, 0.0, 0.0],
                dir: [0.0, 0.0, 1.0],
                view_height: view_h,
                twist: 0.0,
            },
            clip: None,
            note: None,
        }
    }

    /// Each click shows the scale of the viewport that shows the point, in the prompt.
    #[test]
    fn a_click_reports_the_scale_of_the_viewport_it_is_in() {
        // Shows x 950..1050 (scale 1:500) and x 4900..5100 (scale 1:1000) respectively.
        let mut p = ScalePick { cands: vec![cand(1000.0, 100.0, 50.0), cand(5000.0, 100.0, 100.0)], hint: None };
        assert!(p.prompt().contains("click inside the active viewport"));
        assert!(matches!(p.on_point([1000.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert!(p.prompt().contains("VPSCALE = 1:500 "), "{}", p.prompt());
        assert!(matches!(p.on_point([5000.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert!(p.prompt().contains("VPSCALE = 1:1000 "), "{}", p.prompt());
        assert!(matches!(p.on_point([-9999.0, 0.0, 0.0]), CommandStep::NeedPoint));
        assert!(p.prompt().contains("no viewport"));
        assert!(matches!(p.on_enter(), CommandStep::Done));
    }


    #[test]
    fn scales_match_the_lisp_formula() {
        assert_eq!(scale_text(100.0, 50.0), "500");
        assert_eq!(scale_text(100.0, 100.0), "1000");
        assert_eq!(scale_text(200.0, 50.0), "250");
        assert_eq!(scale_text(100.0, 33.333), "333.33");
        assert_eq!(scale_text(100.0, 5.0), "50");
    }
}
