//! C*D / ZXL - the batch runner and "zoom extents on every layout", ported from COMMANDS.BAS
//! (CommandsForm and CZEXallp).
//!
//! The VBA runner repeated its commands in every open drawing. A plugin only sees the drawing
//! it is run in, so C*D runs them in this drawing only. SC1000, SLR, PUL, VPL, -EXPORTTOAUTOCAD
//! and the Autodesk Map coordinate commands are not in the list: they are lisp commands or Map
//! functions this plugin does not have. Type any other command(s) in the box instead.

use crate::jobs::{self, Edits};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::objects::ObjectType;
use ocs_plugin_api::host::{
    CommandStep, HostApi, HostSettingValue, InteractiveCommand, TableOperation,
};

pub fn command(name: &str) -> Option<bool> {
    match name.to_ascii_uppercase().as_str() {
        "C*D" => Some(true),
        "ZXL" => Some(false),
        _ => None,
    }
}

/// The paper layouts of the drawing, in tab order.
pub fn paper_layouts(doc: &ocs_plugin_api::host::Document) -> Vec<String> {
    let mut v: Vec<(i16, String)> = doc
        .objects
        .values()
        .filter_map(|o| match o {
            ObjectType::Layout(l) if !l.name.eq_ignore_ascii_case("Model") => Some((l.tab_order, l.name.clone())),
            _ => None,
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, n)| n).collect()
}

fn current_tab(host: &mut dyn HostApi) -> String {
    match host.system_variable("CTAB") {
        Some(HostSettingValue::Text(t)) => t,
        _ => String::new(),
    }
}

/// ZXL: zoom extents on every paper layout, then back to where you were.
pub fn zoom_layouts(host: &mut dyn HostApi, tag: &str) {
    let layouts = paper_layouts(host.document());
    if layouts.is_empty() {
        host.push_error(&format!("{tag}: this drawing has no paper layouts."));
        return;
    }
    let original = current_tab(host);
    let mut done = 0;
    for name in &layouts {
        if host.table_operation(TableOperation::LayoutSetCurrent { name: name.clone() }).is_ok() {
            host.execute_command("ZOOM E");
            done += 1;
        }
    }
    if !original.is_empty() {
        let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: original });
    }
    host.push_output(&format!("{tag}: zoomed to the extents on {done} layout(s)."));
}

pub fn run_zoom(host: &mut dyn HostApi) {
    zoom_layouts(host, "ZXL");
}

// ---- C*D ------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Step {
    /// Typed commands, `;` or new line between them.
    Custom(String),
    LayerZero,
    /// An alias of this plugin: PUA or PUB.
    Alias(&'static str),
    Metric,
    ZoomModel,
    ZoomLayouts,
    Script(String),
    Save,
}

#[derive(Default)]
pub struct Options {
    pub custom: String,
    pub layer_zero: bool,
    pub pua: bool,
    pub pub_: bool,
    pub metric: bool,
    pub zoom_model: bool,
    pub zoom_layouts: bool,
    pub script: String,
    pub save: bool,
}

/// The steps in the order the VBA ran them.
pub fn plan(o: &Options) -> Vec<Step> {
    let mut v = Vec::new();
    if !o.custom.trim().is_empty() {
        v.push(Step::Custom(o.custom.trim().to_string()));
    }
    if o.layer_zero {
        v.push(Step::LayerZero);
    }
    if o.pua {
        v.push(Step::Alias("PUA"));
    }
    if o.pub_ {
        v.push(Step::Alias("PUB"));
    }
    if o.metric {
        v.push(Step::Metric);
    }
    if o.zoom_model {
        v.push(Step::ZoomModel);
    }
    if o.zoom_layouts {
        v.push(Step::ZoomLayouts);
    }
    if !o.script.trim().is_empty() {
        v.push(Step::Script(o.script.trim().to_string()));
    }
    if o.save {
        v.push(Step::Save);
    }
    v
}

fn run_steps(host: &mut dyn HostApi, steps: &[Step]) {
    for step in steps {
        match step {
            Step::Custom(text) => {
                // One command per line; `;` also separates them.
                let lines = text.replace(';', "\n");
                crate::views::run_lines(host, "C*D", &lines, true);
            }
            Step::LayerZero => crate::aliases::layer_zero(host, "C*D"),
            Step::Alias(name) => {
                if let Some(act) = crate::aliases::lookup(name) {
                    crate::aliases::run(host, name, act);
                }
            }
            Step::Metric => {
                host.execute_command("SETVAR MEASUREMENT 1");
            }
            Step::ZoomModel => {
                let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".to_string() });
                host.execute_command("ZOOM E");
            }
            Step::ZoomLayouts => zoom_layouts(host, "C*D"),
            Step::Script(path) => {
                host.execute_command(&format!("SCRIPT {path}"));
            }
            Step::Save => {
                host.execute_command("QSAVE");
            }
        }
    }
    host.push_output("C*D: command run completed (this drawing).");
}

pub fn start(host: &mut dyn HostApi) {
    host.start_interactive(Box::new(Runner));
}

struct Runner;

impl InteractiveCommand for Runner {
    fn prompt(&self) -> String {
        "C*D  choose the commands to run in the dialog".to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        let check = |id: &str, label: &str| DialogControl::Checkbox { id: id.to_string(), label: label.to_string(), default: false };
        Some(
            DialogDef::new("C*D - run commands in this drawing")
                .with_control(DialogControl::Text {
                    id: "custom".to_string(),
                    label: "Your own commands (separate with ;)".to_string(),
                    default: String::new(),
                })
                .with_control(check("zero", "Layer 0: thaw it and make it current"))
                .with_control(check("pua", "PUA - purge everything"))
                .with_control(check("pub", "PUB - purge blocks"))
                .with_control(check("metric", "Metric units (MEASUREMENT 1)"))
                .with_control(check("zxm", "Zoom extents in the Model tab"))
                .with_control(check("zxp", "Zoom extents on every layout"))
                .with_control(DialogControl::Text {
                    id: "script".to_string(),
                    label: "Run this script file (leave empty for none)".to_string(),
                    default: String::new(),
                })
                .with_control(check("save", "Save (QSAVE) at the end")),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(v) = response else {
            return CommandStep::Cancel;
        };
        let txt = |k: &str| match v.get(k) {
            Some(DialogValue::Text(t)) => t.clone(),
            _ => String::new(),
        };
        let flag = |k: &str| matches!(v.get(k), Some(DialogValue::Bool(true)));
        let steps = plan(&Options {
            custom: txt("custom"),
            layer_zero: flag("zero"),
            pua: flag("pua"),
            pub_: flag("pub"),
            metric: flag("metric"),
            zoom_model: flag("zxm"),
            zoom_layouts: flag("zxp"),
            script: txt("script"),
            save: flag("save"),
        });
        let mut edits = Edits::default();
        if steps.is_empty() {
            edits.message = Some("C*D: nothing was chosen.".to_string());
        } else {
            edits.restart = Some(Box::new(move |host| run_steps(host, &steps)));
        }
        jobs::submit(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_run_in_the_order_of_the_vba() {
        let o = Options {
            custom: " LAYER ; REGEN ".into(),
            layer_zero: true,
            pua: true,
            pub_: true,
            metric: true,
            zoom_model: true,
            zoom_layouts: true,
            script: "c:\\a.scr".into(),
            save: true,
        };
        assert_eq!(
            plan(&o),
            [
                Step::Custom("LAYER ; REGEN".into()),
                Step::LayerZero,
                Step::Alias("PUA"),
                Step::Alias("PUB"),
                Step::Metric,
                Step::ZoomModel,
                Step::ZoomLayouts,
                Step::Script("c:\\a.scr".into()),
                Step::Save,
            ]
        );
    }

    #[test]
    fn nothing_chosen_is_an_empty_plan() {
        assert!(plan(&Options::default()).is_empty());
        let o = Options { custom: "   ".into(), script: " ".into(), ..Default::default() };
        assert!(plan(&o).is_empty());
    }

    #[test]
    fn the_runner_only_offers_commands_the_plugin_has() {
        assert!(crate::aliases::lookup("PUA").is_some() && crate::aliases::lookup("PUB").is_some());
        assert_eq!(command("c*d"), Some(true));
        assert_eq!(command("ZXL"), Some(false));
        assert_eq!(command("ZX"), None);
    }
}
