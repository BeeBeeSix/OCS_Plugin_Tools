//! DSM / DSMM - drawing scale, ported from DSM.LSP.
//!
//! DSM (drawing in metres) and DSMM (drawing in millimetres) ask for the scale factor (`2p5` for
//! 2.5, since a scale name cannot hold a point), add the
//! annotation scale `1:N` (`1:Nm` for metres) to the scale list (redefining it if it exists), make it
//! current (`CANNOSCALE`) and set `DIMSCALE` to match.
//!
//! Not ported: the lisp's own user variables (`USERI1`, `USERR2`, `USERS1` ...), the status-bar
//! `MODEMACRO` text, the `ARIAL NARROW` text styles and the annotative dimension style alert -
//! they depend on variables and functions that are not part of Open CAD Studio.

use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::objects::ObjectType;
use ocs_plugin_api::host::{
    CommandStep, HostApi, HostSettingValue, InteractiveCommand, TableOperation,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Units {
    Metres,
    Millimetres,
}

pub fn command(name: &str) -> Option<Units> {
    match name.to_ascii_uppercase().as_str() {
        "DSM" => Some(Units::Metres),
        "DSMM" => Some(Units::Millimetres),
        _ => None,
    }
}

/// The scale factor typed in the dialog. `p` stands for the decimal point (`2p5` = 2.5), which
/// a scale name cannot hold; a plain `2.5` works too.
pub fn parse_factor(text: &str) -> Option<f64> {
    let v: f64 = text.trim().replace(['p', 'P'], ".").parse().ok()?;
    (v.is_finite() && v > 0.0).then_some(v)
}

/// The factor as it goes into a scale name: whole numbers as they are, decimals with `p` for
/// the point (2.5 -> `2p5`).
fn name_text(sf: f64) -> String {
    let s = format!("{:.5}", sf);
    s.trim_end_matches('0').trim_end_matches('.').replace('.', "p")
}

/// The scale name has the factor as text (`1:2p5m`), the ratio has it with 5 decimals.
#[derive(Debug, PartialEq)]
pub struct Scale {
    pub name: String,
    pub ratio: String,
    pub dimscale: f64,
}

pub fn scale(units: Units, sf: f64) -> Scale {
    let n = name_text(sf);
    match units {
        Units::Metres => Scale {
            name: format!("1:{n}m"),
            ratio: format!("1:{:.5}", sf / 1000.0),
            dimscale: sf / 1000.0,
        },
        Units::Millimetres => Scale {
            name: format!("1:{n}"),
            ratio: format!("1:{:.5}", sf),
            dimscale: sf,
        },
    }
}

/// The host script: one command per line with its answers on the same line (a line of its own
/// would be run as a new command, so `A` would be ARC). `-SCALELISTEDIT` Add answers Yes when
/// the scale exists, then the current annotation scale, then `DIMSCALE` of the current
/// dimension style (`-DIMSTYLE VARIABLES <style> DIMSCALE <value>`; skipped when the style name
/// has a space, which that command line cannot carry).
pub fn script(s: &Scale, exists: bool, style: Option<&str>) -> String {
    let yes = if exists { " Y" } else { "" };
    let mut out = format!(
        "-SCALELISTEDIT A {}{} {} E\nCANNOSCALE {}\n",
        s.name, yes, s.ratio, s.name
    );
    if let Some(style) = style {
        out.push_str(&format!("-DIMSTYLE VARIABLES {style} DIMSCALE {}\n", s.dimscale));
    }
    out
}

pub fn start(host: &mut dyn HostApi, units: Units) {
    // The lisp goes back to the Model tab first (tilemode 1).
    if let Some(HostSettingValue::Text(tab)) = host.system_variable("CTAB") {
        if !tab.is_empty() && !tab.eq_ignore_ascii_case("Model") {
            let _ = host.table_operation(TableOperation::LayoutSetCurrent { name: "Model".to_string() });
        }
    }
    let existing: Vec<String> = host
        .document()
        .objects
        .values()
        .filter_map(|o| match o {
            ObjectType::Scale(s) => Some(s.name.clone()),
            _ => None,
        })
        .collect();
    let style = host.document().header.current_dimstyle_name.clone();
    let style = if style.is_empty() || style.contains(char::is_whitespace) {
        host.push_output(&format!(
            "{}: DIMSCALE not set - the current dimension style name \"{style}\" has a space.",
            if units == Units::Metres { "DSM" } else { "DSMM" }
        ));
        None
    } else {
        Some(style)
    };
    host.start_interactive(Box::new(Dsm { units, existing, style }));
}

struct Dsm {
    units: Units,
    existing: Vec<String>,
    style: Option<String>,
}

impl InteractiveCommand for Dsm {
    fn prompt(&self) -> String {
        match self.units {
            Units::Metres => "DSM  enter the drawing scale factor (metres) in the dialog",
            Units::Millimetres => "DSMM  enter the drawing scale factor (millimetres) in the dialog",
        }
        .to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        let (title, label, default) = match self.units {
            Units::Metres => ("DSM - drawing scale (metres)", "Drawing scale factor (metres)  1:  (2p5 = 2.5)", "500"),
            Units::Millimetres => {
                ("DSMM - drawing scale (millimetres)", "Drawing scale factor (millimetres)  1:  (2p5 = 2.5)", "1")
            }
        };
        Some(DialogDef::new(title).with_control(DialogControl::Text {
            id: "sf".to_string(),
            label: label.to_string(),
            default: default.to_string(),
        }))
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            return CommandStep::Cancel;
        };
        let Some(DialogValue::Text(text)) = values.get("sf") else {
            return CommandStep::Cancel;
        };
        let Some(sf) = parse_factor(text) else {
            return CommandStep::Cancel;
        };
        let s = scale(self.units, sf);
        let exists = self.existing.iter().any(|n| n.eq_ignore_ascii_case(&s.name));
        CommandStep::Dispatch(script(&s, exists, self.style.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metre_scales_follow_the_lisp() {
        let s = scale(Units::Metres, 500.0);
        assert_eq!((s.name.as_str(), s.ratio.as_str(), s.dimscale), ("1:500m", "1:0.50000", 0.5));
        let s = scale(Units::Metres, 1250.0);
        assert_eq!((s.name.as_str(), s.ratio.as_str(), s.dimscale), ("1:1250m", "1:1.25000", 1.25));
    }

    #[test]
    fn decimal_scales_use_p_in_the_name() {
        let s = scale(Units::Metres, 2.5);
        assert_eq!((s.name.as_str(), s.ratio.as_str(), s.dimscale), ("1:2p5m", "1:0.00250", 0.0025));
        assert_eq!(scale(Units::Millimetres, 12.25).name, "1:12p25");
        assert_eq!(scale(Units::Metres, 500.0).name, "1:500m");
    }

    #[test]
    fn the_factor_accepts_p_for_the_point() {
        assert_eq!(parse_factor("2p5"), Some(2.5));
        assert_eq!(parse_factor(" 2P5 "), Some(2.5));
        assert_eq!(parse_factor("2.5"), Some(2.5));
        assert_eq!(parse_factor("500"), Some(500.0));
        assert_eq!(parse_factor("0p25"), Some(0.25));
        assert_eq!(parse_factor("abc"), None);
        assert_eq!(parse_factor("0"), None);
        assert_eq!(parse_factor("-3"), None);
        assert_eq!(parse_factor(""), None);
    }

    #[test]
    fn millimetre_scales_follow_the_lisp() {
        let s = scale(Units::Millimetres, 100.0);
        assert_eq!((s.name.as_str(), s.ratio.as_str(), s.dimscale), ("1:100", "1:100.00000", 100.0));
        let s = scale(Units::Millimetres, 2.5);
        assert_eq!((s.name.as_str(), s.ratio.as_str(), s.dimscale), ("1:2p5", "1:2.50000", 2.5));
    }

    #[test]
    fn script_is_one_command_per_line_and_answers_yes_for_an_existing_scale() {
        let s = scale(Units::Metres, 500.0);
        assert_eq!(
            script(&s, false, Some("Standard")),
            "-SCALELISTEDIT A 1:500m 1:0.50000 E\nCANNOSCALE 1:500m\n-DIMSTYLE VARIABLES Standard DIMSCALE 0.5\n"
        );
        assert_eq!(
            script(&s, true, Some("ISO-25")),
            "-SCALELISTEDIT A 1:500m Y 1:0.50000 E\nCANNOSCALE 1:500m\n-DIMSTYLE VARIABLES ISO-25 DIMSCALE 0.5\n"
        );
        assert_eq!(script(&s, false, None), "-SCALELISTEDIT A 1:500m 1:0.50000 E\nCANNOSCALE 1:500m\n");
    }

    #[test]
    fn dialog_answers_become_a_script_and_cancel_cancels() {
        let mut d = Dsm {
            units: Units::Millimetres,
            existing: vec!["1:50".into()],
            style: Some("Standard".into()),
        };
        let mut m = std::collections::HashMap::new();
        m.insert("sf".to_string(), DialogValue::Text("50".to_string()));
        match d.on_dialog_response(DialogResponse::Submitted(m)) {
            CommandStep::Dispatch(s) => assert_eq!(
                s,
                "-SCALELISTEDIT A 1:50 Y 1:50.00000 E\nCANNOSCALE 1:50\n-DIMSTYLE VARIABLES Standard DIMSCALE 50\n"
            ),
            _ => panic!("expected a script"),
        }
        let mut dec = std::collections::HashMap::new();
        dec.insert("sf".to_string(), DialogValue::Text("2p5".to_string()));
        match d.on_dialog_response(DialogResponse::Submitted(dec)) {
            CommandStep::Dispatch(s) => assert_eq!(
                s,
                "-SCALELISTEDIT A 1:2p5 1:2.50000 E\nCANNOSCALE 1:2p5\n-DIMSTYLE VARIABLES Standard DIMSCALE 2.5\n"
            ),
            _ => panic!("expected a script"),
        }
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Cancel));
        let mut bad = std::collections::HashMap::new();
        bad.insert("sf".to_string(), DialogValue::Text("0".to_string()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(bad)), CommandStep::Cancel));
    }
}
