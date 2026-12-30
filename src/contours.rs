//! CTM / CTI / CTS / CCBL - contour tools, ported from BKD_MATCHRL, BKD_INCRL, BKD_SPLITRL
//! (CONTOURS.BAS) and LAYERRL (CONTLAYER.BAS). Contours are 2D polylines whose elevation is
//! their RL.
//!
//! CTM and CTI are pick, pick, pick commands (Esc finishes). CTS and CCBL work on the objects
//! you have selected and ask their options in a dialog; the old forms' defaults were not in the
//! export, so the ones here are new.

use crate::jobs::{self, Edits};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::document::types::{Color, LineWeight};
use ocs_plugin_api::host::{
    CommandStep, EntityType, Handle, HostApi, InteractiveCommand, LayerConfig,
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    Match,
    Increment,
    Split,
    ByLayer,
}

pub fn command(name: &str) -> Option<Cmd> {
    match name.to_ascii_uppercase().as_str() {
        "CTM" => Some(Cmd::Match),
        "CTI" => Some(Cmd::Increment),
        "CTS" => Some(Cmd::Split),
        "CCBL" => Some(Cmd::ByLayer),
        _ => None,
    }
}

// ---- contour objects: 2D polylines with an elevation ------------------------------------

pub fn elevation(e: &EntityType) -> Option<f64> {
    match e {
        EntityType::LwPolyline(p) => Some(p.elevation),
        EntityType::Polyline2D(p) => Some(p.elevation),
        _ => None,
    }
}

pub fn set_elevation(e: &mut EntityType, z: f64) {
    match e {
        EntityType::LwPolyline(p) => p.elevation = z,
        EntityType::Polyline2D(p) => {
            p.elevation = z;
            for v in &mut p.vertices {
                v.location.z = z;
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
pub struct Look {
    pub color: Color,
    pub layer: String,
    pub linetype: String,
    pub linetype_scale: f64,
    pub line_weight: LineWeight,
}

pub fn look(e: &EntityType) -> Option<Look> {
    let c = match e {
        EntityType::LwPolyline(p) => &p.common,
        EntityType::Polyline2D(p) => &p.common,
        _ => return None,
    };
    Some(Look {
        color: c.color,
        layer: c.layer.clone(),
        linetype: c.linetype.clone(),
        linetype_scale: c.linetype_scale,
        line_weight: c.line_weight,
    })
}

fn common_mut(e: &mut EntityType) -> Option<&mut ocs_plugin_api::host::document::entities::EntityCommon> {
    match e {
        EntityType::LwPolyline(p) => Some(&mut p.common),
        EntityType::Polyline2D(p) => Some(&mut p.common),
        _ => None,
    }
}

/// `e` with the source's look (and `color`, if given) and the elevation `z`.
pub fn restyle(e: &EntityType, from: &Look, color: Option<Color>, z: f64) -> EntityType {
    let mut out = e.clone();
    if let Some(c) = common_mut(&mut out) {
        c.color = color.unwrap_or(from.color);
        c.layer = from.layer.clone();
        c.linetype = from.linetype.clone();
        c.linetype_scale = from.linetype_scale;
        c.line_weight = from.line_weight;
    }
    set_elevation(&mut out, z);
    out
}

fn contours_in(doc: &ocs_plugin_api::host::Document) -> HashMap<Handle, EntityType> {
    doc.entities()
        .filter(|e| elevation(e).is_some())
        .map(|e| (e.common().handle, e.clone()))
        .collect()
}

/// A number the way a prompt shows it: up to 3 decimals, no trailing zeros.
pub fn show(x: f64) -> String {
    let s = format!("{:.3}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// VBA's `Round`: halves go to the even neighbour.
pub fn round_even(x: f64, decimals: i32) -> f64 {
    let f = 10f64.powi(decimals);
    (x * f).round_ties_even() / f
}

// ---- CTM / CTI: pick contour after contour ---------------------------------------------

pub fn start(host: &mut dyn HostApi, cmd: Cmd) {
    match cmd {
        Cmd::Match | Cmd::Increment => {
            let snapshot = contours_in(host.document());
            if snapshot.is_empty() {
                host.push_error("There are no contours (2D polylines) in this drawing.");
                return;
            }
            host.start_interactive(if cmd == Cmd::Match {
                Box::new(Match { snapshot, source: None, hint: None }) as Box<dyn InteractiveCommand>
            } else {
                Box::new(Increment::first(snapshot))
            });
        }
        Cmd::Split | Cmd::ByLayer => {
            let selected = host.selection();
            let doc = host.document();
            let picked: Vec<(Handle, EntityType)> = selected
                .into_iter()
                .filter_map(|h| doc.get_entity(h).map(|e| (h, e.clone())))
                .collect();
            if picked.is_empty() {
                let tag = if cmd == Cmd::Split { "CTS" } else { "CCBL" };
                host.push_error(&format!("{tag}: select the contours first, then run {tag}."));
                return;
            }
            host.start_interactive(Box::new(Batch { cmd, picked }));
        }
    }
}

/// CTM: match the look and RL of a source contour onto the contours you pick.
struct Match {
    snapshot: HashMap<Handle, EntityType>,
    /// The source contour's look and RL, once it is picked.
    source: Option<(Look, f64)>,
    hint: Option<String>,
}

impl InteractiveCommand for Match {
    fn prompt(&self) -> String {
        if let Some(h) = &self.hint {
            return h.clone();
        }
        match &self.source {
            None => "CTM  select the source contour:".to_string(),
            Some((_, rl)) => format!("CTM  select the contour to change ({}m):", show(*rl)),
        }
    }

    fn needs_object_pick(&self) -> bool {
        true
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        let Some(e) = self.snapshot.get(&handle) else {
            self.hint = Some("CTM  that is not a 2D polyline - select a contour:".to_string());
            return CommandStep::NeedPoint;
        };
        self.hint = None;
        let Some((src, rl)) = self.source.clone() else {
            self.source = look(e).zip(elevation(e));
            return CommandStep::NeedPoint;
        };
        let mut edits = Edits::default();
        edits.updates.push(restyle(e, &src, None, rl));
        edits.restart = Some(Box::new(move |host| {
            let snapshot = contours_in(host.document());
            host.start_interactive(Box::new(Match { snapshot, source: Some((src, rl)), hint: None }));
        }));
        jobs::submit(edits)
    }
}

/// The start RL and increment asked for last time.
static LAST_CTI: std::sync::Mutex<(f64, f64)> = std::sync::Mutex::new((0.0, 1.0));

/// CTI: set a start RL and an increment, pick the start contour, then each contour you pick
/// gets the next RL up. (The dialog comes first: the host asks for a dialog when the command
/// starts, not after a pick.)
struct Increment {
    snapshot: HashMap<Handle, EntityType>,
    /// The dialog's answers: the start RL and the increment.
    setup: Option<(f64, f64)>,
    /// Once the start contour is done: the look to copy, the RL of the last contour, the increment.
    run: Option<(Look, f64, f64)>,
    hint: Option<String>,
}

impl Increment {
    fn first(snapshot: HashMap<Handle, EntityType>) -> Self {
        Self { snapshot, setup: None, run: None, hint: None }
    }
}

impl InteractiveCommand for Increment {
    fn prompt(&self) -> String {
        if let Some(h) = &self.hint {
            return h.clone();
        }
        match (&self.run, &self.setup) {
            (Some((_, rl, inc)), _) => format!("CTI  select the contour to change ({} m):", show(rl + inc)),
            (None, Some((rl, _))) => format!("CTI  select the START contour ({} m):", show(*rl)),
            _ => "CTI  enter the start RL and the increment in the dialog".to_string(),
        }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        if self.setup.is_some() || self.run.is_some() {
            return None;
        }
        let (rl, inc) = *LAST_CTI.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            DialogDef::new("CTI - contour RLs")
                .with_control(number("rl", "RL of the start contour", rl))
                .with_control(number("inc", "Contour increment", inc)),
        )
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(v) = response else {
            return CommandStep::Cancel;
        };
        let (Some(DialogValue::Number(rl)), Some(DialogValue::Number(inc))) = (v.get("rl"), v.get("inc")) else {
            return CommandStep::Cancel;
        };
        let (rl, inc) = (round_even(*rl, 3), round_even(*inc, 2));
        *LAST_CTI.lock().unwrap_or_else(|e| e.into_inner()) = (rl, inc);
        self.setup = Some((rl, inc));
        CommandStep::NeedPoint
    }

    fn needs_object_pick(&self) -> bool {
        self.setup.is_some() || self.run.is_some()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        let Some(e) = self.snapshot.get(&handle) else {
            self.hint = Some("CTI  that is not a 2D polyline - select a contour:".to_string());
            return CommandStep::NeedPoint;
        };
        self.hint = None;
        let mut edits = Edits::default();
        match (self.run.clone(), self.setup) {
            (Some((src, rl, inc)), _) => {
                let next = round_even(rl + inc, 3);
                edits.updates.push(restyle(e, &src, Some(Color::from_index(2)), next));
                *LAST_CTI.lock().unwrap_or_else(|e| e.into_inner()) = (next, inc);
                edits.restart = Some(Box::new(move |host| {
                    let snapshot = contours_in(host.document());
                    host.start_interactive(Box::new(Increment { snapshot, setup: None, run: Some((src, next, inc)), hint: None }));
                }));
            }
            (None, Some((rl, inc))) => {
                // The start contour turns red and takes the RL; its look is what the others copy.
                let Some(src) = look(e) else { return CommandStep::NeedPoint };
                edits.updates.push(restyle(e, &src, Some(Color::from_index(1)), rl));
                edits.message = Some(format!("CTI: start contour is {} m, increment {}.", show(rl), show(inc)));
                edits.restart = Some(Box::new(move |host| {
                    let snapshot = contours_in(host.document());
                    host.start_interactive(Box::new(Increment { snapshot, setup: None, run: Some((src, rl, inc)), hint: None }));
                }));
            }
            _ => return CommandStep::NeedPoint,
        }
        jobs::submit(edits)
    }
}

// ---- CTS / CCBL: work on the selected contours ------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rounding {
    Two,
    One,
    Zero,
    None,
}

impl Rounding {
    fn decimals(self) -> Option<i32> {
        match self {
            Rounding::Two => Some(2),
            Rounding::One => Some(1),
            Rounding::Zero => Some(0),
            Rounding::None => None,
        }
    }
}

pub struct Split {
    pub minor: String,
    pub major: String,
    pub minor_color: i16,
    pub major_color: i16,
    pub interval: f64,
    pub rounding: Rounding,
}

pub struct SplitResult {
    pub updates: Vec<EntityType>,
    pub major_count: usize,
    pub rl_max: f64,
    pub skipped: usize,
}

/// CTS: every selected contour goes onto the minor layer (colour ByLayer, elevation rounded),
/// and those whose RL is a multiple of the major interval move to the major layer.
pub fn split(opts: &Split, picked: &[(Handle, EntityType)]) -> SplitResult {
    let interval = round_even(opts.interval, 2);
    let mut updates = Vec::new();
    let (mut rl_max, mut skipped) = (0.0f64, 0usize);
    let mut rounded: Vec<EntityType> = Vec::new();
    for (_, e) in picked {
        let Some(rlc) = elevation(e) else {
            skipped += 1;
            continue;
        };
        let mut out = e.clone();
        if let Some(c) = common_mut(&mut out) {
            c.layer = opts.minor.clone();
            c.color = Color::ByLayer;
        }
        if let Some(dp) = opts.rounding.decimals() {
            set_elevation(&mut out, round_even(rlc, dp));
        }
        if let EntityType::LwPolyline(p) = &mut out {
            p.plinegen = true;
        }
        rl_max = rl_max.max(rlc);
        rounded.push(out);
    }
    let mut major_count = 0;
    if interval > 0.0 {
        let rep = (rl_max / interval).round();
        for out in &mut rounded {
            let z = elevation(out).unwrap_or(0.0);
            let k = (z / interval).round();
            let on_level = (z - k * interval).abs() < 1e-9 * interval.max(1.0);
            if on_level && k >= -20.0 && k <= rep {
                if let Some(c) = common_mut(out) {
                    c.layer = opts.major.clone();
                }
                major_count += 1;
            }
        }
    }
    updates.extend(rounded);
    SplitResult { updates, major_count, rl_max, skipped }
}

pub struct ByLayer {
    pub layer_by_rl: bool,
    pub prefix: String,
    pub colour_by_rl: bool,
    pub interval: f64,
}

/// VBA's text for a number: the shortest form, no trailing zeros.
fn vb_str(x: f64) -> String {
    let s = format!("{:.10}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// CCBL's colour for a contour: the last three characters of (RL - lowest RL + 9), divided by
/// the interval - the lisp's trick for cycling the colours with the RL.
pub fn rl_colour(rl: f64, rl_min: f64, interval: f64) -> Option<i16> {
    let s = vb_str(rl - rl_min + 9.0);
    let tail: String = s.chars().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect();
    let c = (tail.parse::<f64>().ok()? / interval).round_ties_even();
    (0.0..=256.0).contains(&c).then_some(c as i16)
}

pub struct ByLayerResult {
    pub updates: Vec<EntityType>,
    pub layers: Vec<String>,
    pub skipped: usize,
    pub bad_colours: usize,
}

pub fn by_layer(opts: &ByLayer, picked: &[(Handle, EntityType)]) -> ByLayerResult {
    let rl_min = picked
        .iter()
        .filter_map(|(_, e)| elevation(e))
        .fold(1_000_000.0f64, f64::min);
    let (mut updates, mut layers) = (Vec::new(), Vec::new());
    let (mut skipped, mut bad_colours) = (0, 0);
    for (_, e) in picked {
        let Some(rl) = elevation(e) else {
            skipped += 1;
            continue;
        };
        let mut out = e.clone();
        if opts.layer_by_rl {
            let name = format!("{}{:.2}", opts.prefix, rl);
            if let Some(c) = common_mut(&mut out) {
                c.layer = name.clone();
            }
            if !layers.contains(&name) {
                layers.push(name);
            }
        }
        if opts.colour_by_rl {
            match rl_colour(rl, rl_min, opts.interval) {
                Some(c) => {
                    if let Some(cm) = common_mut(&mut out) {
                        cm.color = Color::from_index(c);
                    }
                }
                None => bad_colours += 1,
            }
        }
        updates.push(out);
    }
    ByLayerResult { updates, layers, skipped, bad_colours }
}

struct Batch {
    cmd: Cmd,
    picked: Vec<(Handle, EntityType)>,
}

fn text(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text { id: id.to_string(), label: label.to_string(), default: default.to_string() }
}

fn number(id: &str, label: &str, default: f64) -> DialogControl {
    DialogControl::Number { id: id.to_string(), label: label.to_string(), default, min: None, max: None, step: Some(1.0) }
}

impl InteractiveCommand for Batch {
    fn prompt(&self) -> String {
        match self.cmd {
            Cmd::Split => "CTS  set the contour layers in the dialog",
            _ => "CCBL  set the options in the dialog",
        }
        .to_string()
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        Some(match self.cmd {
            Cmd::Split => DialogDef::new("CTS - minor and major contours")
                .with_control(text("minor", "Minor contour layer", "CONTOUR-MINOR"))
                .with_control(text("major", "Major contour layer", "CONTOUR-MAJOR"))
                .with_control(number("minor_col", "Minor colour (ACI)", 8.0))
                .with_control(number("major_col", "Major colour (ACI)", 7.0))
                .with_control(number("interval", "Major contour interval", 5.0))
                .with_control(DialogControl::Choice {
                    id: "round".to_string(),
                    label: "Round the elevations to".to_string(),
                    options: vec!["2 decimals".into(), "1 decimal".into(), "0 decimals".into(), "do not round".into()],
                    default_index: 0,
                }),
            _ => DialogDef::new("CCBL - contour layers and colours")
                .with_control(DialogControl::Checkbox {
                    id: "layers".to_string(),
                    label: "Put each contour on a layer named by its RL".to_string(),
                    default: true,
                })
                .with_control(text("prefix", "Layer name prefix", ""))
                .with_control(DialogControl::Checkbox {
                    id: "colours".to_string(),
                    label: "Colour the contours by RL".to_string(),
                    default: true,
                })
                .with_control(number("interval", "Colour interval (RL per colour step)", 4.0)),
        })
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(v) = response else {
            return CommandStep::Cancel;
        };
        let txt = |k: &str| match v.get(k) {
            Some(DialogValue::Text(t)) => t.trim().to_string(),
            _ => String::new(),
        };
        let num = |k: &str| match v.get(k) {
            Some(DialogValue::Number(n)) => *n,
            _ => 0.0,
        };
        let flag = |k: &str| matches!(v.get(k), Some(DialogValue::Bool(true)));
        let mut edits = Edits::default();
        match self.cmd {
            Cmd::Split => {
                let opts = Split {
                    minor: txt("minor"),
                    major: txt("major"),
                    minor_color: num("minor_col") as i16,
                    major_color: num("major_col") as i16,
                    interval: num("interval"),
                    rounding: match v.get("round") {
                        Some(DialogValue::Choice { index: 1, .. }) => Rounding::One,
                        Some(DialogValue::Choice { index: 2, .. }) => Rounding::Zero,
                        Some(DialogValue::Choice { index: 3, .. }) => Rounding::None,
                        _ => Rounding::Two,
                    },
                };
                if opts.minor.is_empty() || opts.major.is_empty() || opts.interval <= 0.0 {
                    edits.error = Some("CTS: the layer names and a major interval above 0 are needed.".to_string());
                    return jobs::submit(edits);
                }
                let r = split(&opts, &self.picked);
                for (name, col) in [(&opts.minor, opts.minor_color), (&opts.major, opts.major_color)] {
                    edits.layers.push(LayerConfig { name: name.clone(), color: Some(Color::from_index(col)), ..Default::default() });
                }
                let mut msg = format!(
                    "{} {}m contours changed. Max RL = {}",
                    r.major_count,
                    show(round_even(opts.interval, 2)),
                    show(r.rl_max)
                );
                if r.skipped > 0 {
                    msg.push_str(&format!("\n{} selected object(s) were not 2D polylines and were left alone.", r.skipped));
                }
                edits.message = Some(msg);
                edits.updates = r.updates;
            }
            _ => {
                let opts = ByLayer {
                    layer_by_rl: flag("layers"),
                    prefix: txt("prefix"),
                    colour_by_rl: flag("colours"),
                    interval: if num("interval") == 0.0 { 1.0 } else { num("interval") },
                };
                let r = by_layer(&opts, &self.picked);
                for name in &r.layers {
                    edits.layers.push(LayerConfig { name: name.clone(), ..Default::default() });
                }
                let mut msg = format!("CCBL: {} contour(s) changed.", r.updates.len());
                if r.skipped > 0 {
                    msg.push_str(&format!("\n{} selected object(s) were not 2D polylines and were left alone.", r.skipped));
                }
                if r.bad_colours > 0 {
                    msg.push_str(&format!("\n{} contour(s) kept their colour: it came out above 256 - raise the colour interval.", r.bad_colours));
                }
                edits.message = Some(msg);
                edits.updates = r.updates;
            }
        }
        jobs::submit(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::document::entities::LwPolyline;
    use ocs_plugin_api::host::document::types::Vector2;

    fn contour(rl: f64, layer: &str) -> (Handle, EntityType) {
        let mut p = LwPolyline::from_points(vec![Vector2::new(0.0, 0.0), Vector2::new(10.0, 0.0)]);
        p.elevation = rl;
        p.common.layer = layer.to_string();
        p.common.color = Color::from_index(5);
        (Handle::NULL, EntityType::LwPolyline(p))
    }

    fn layer_of(e: &EntityType) -> String {
        look(e).unwrap().layer
    }

    #[test]
    fn restyle_copies_the_look_and_sets_the_rl() {
        let (_, src) = contour(10.0, "MAJOR");
        let (_, dst) = contour(3.0, "OTHER");
        let out = restyle(&dst, &look(&src).unwrap(), Some(Color::from_index(2)), 11.0);
        assert_eq!(elevation(&out), Some(11.0));
        assert_eq!(layer_of(&out), "MAJOR");
        assert_eq!(look(&out).unwrap().color, Color::from_index(2));
        // Without a colour the source's colour is copied (CTM).
        let same = restyle(&dst, &look(&src).unwrap(), None, 10.0);
        assert_eq!(look(&same).unwrap().color, Color::from_index(5));
    }

    #[test]
    fn rounding_halves_go_to_even_like_vba() {
        assert_eq!(round_even(2.5, 0), 2.0);
        assert_eq!(round_even(3.5, 0), 4.0);
        assert_eq!(round_even(12.345, 1), 12.3);
        assert_eq!(round_even(0.0, 2), 0.0);
        assert_eq!(show(12.5), "12.5");
        assert_eq!(show(12.0), "12");
    }

    #[test]
    fn split_puts_multiples_of_the_interval_on_the_major_layer() {
        let picked: Vec<_> = [0.0, 1.0, 5.0, 7.49, 10.0, 12.5, 15.0].iter().map(|z| contour(*z, "0")).collect();
        let opts = Split {
            minor: "MIN".into(),
            major: "MAJ".into(),
            minor_color: 8,
            major_color: 7,
            interval: 5.0,
            rounding: Rounding::One,
        };
        let r = split(&opts, &picked);
        let layers: Vec<String> = r.updates.iter().map(layer_of).collect();
        assert_eq!(layers, ["MAJ", "MIN", "MAJ", "MIN", "MAJ", "MIN", "MAJ"]);
        assert_eq!(r.major_count, 4);
        assert_eq!(r.rl_max, 15.0);
        // 7.49 was rounded to one decimal; colour is ByLayer; polylines get linetype generation.
        assert_eq!(elevation(&r.updates[3]), Some(7.5));
        assert_eq!(look(&r.updates[0]).unwrap().color, Color::ByLayer);
        assert!(matches!(&r.updates[0], EntityType::LwPolyline(p) if p.plinegen));
    }

    #[test]
    fn split_leaves_the_rounding_off_when_asked_and_skips_other_objects() {
        let mut picked = vec![contour(5.004, "0")];
        picked.push((Handle::NULL, EntityType::Point(ocs_plugin_api::host::document::entities::Point::new())));
        let opts = Split { minor: "MIN".into(), major: "MAJ".into(), minor_color: 8, major_color: 7, interval: 5.0, rounding: Rounding::None };
        let r = split(&opts, &picked);
        assert_eq!(r.skipped, 1);
        assert_eq!(elevation(&r.updates[0]), Some(5.004));
        // 5.004 is not on a 5 m level when it is not rounded.
        assert_eq!(layer_of(&r.updates[0]), "MIN");
    }

    #[test]
    fn colour_follows_the_last_three_characters_of_the_rl_offset() {
        // (14.5 - 0 + 9) = 23.5 -> "3.5"; (100 - 0 + 9) = 109 -> "109".
        assert_eq!(rl_colour(14.5, 0.0, 1.0), Some(4)); // 3.5 rounds to even: 4
        assert_eq!(rl_colour(100.0, 0.0, 1.0), Some(109));
        assert_eq!(rl_colour(100.0, 0.0, 4.0), Some(27)); // 109 / 4 = 27.25
        // 1012 - 0 + 9 = 1021 -> "021" -> 21
        assert_eq!(rl_colour(1012.0, 0.0, 1.0), Some(21));
        // Above 256 is refused.
        assert_eq!(rl_colour(250.0, 0.0, 1.0), None);
    }

    #[test]
    fn by_layer_names_layers_by_rl_and_colours_them() {
        let picked: Vec<_> = [10.0, 10.5, 12.0].iter().map(|z| contour(*z, "0")).collect();
        let opts = ByLayer { layer_by_rl: true, prefix: "CT-".into(), colour_by_rl: true, interval: 1.0 };
        let r = by_layer(&opts, &picked);
        assert_eq!(r.layers, ["CT-10.00", "CT-10.50", "CT-12.00"]);
        assert_eq!(layer_of(&r.updates[1]), "CT-10.50");
        // Lowest RL 10: offsets 9, 9.5, 11 -> colours 9, 10 (9.5 rounds to even), 11.
        let colours: Vec<_> = r.updates.iter().map(|e| look(e).unwrap().color).collect();
        assert_eq!(colours, [Color::from_index(9), Color::from_index(10), Color::from_index(11)]);
    }

    #[test]
    fn names() {
        assert_eq!(command("ctm"), Some(Cmd::Match));
        assert_eq!(command("CCBL"), Some(Cmd::ByLayer));
        assert_eq!(command("CTX"), None);
    }
}
