//! Tools - a collection of tools for Open CAD Studio.
//!
//! Steal imports layers, linetypes, text styles, dimension styles and blocks from another
//! drawing into the drawing open in Open CAD Studio.
//!
//! Command `STEAL` (ribbon: Tools > Import > Steal) opens the Steal window. The window runs in the
//! plugin process, next to the CAD window, and writes into the drawing through the host's
//! validated table operations, as one undo step.

mod aliases;
mod batch;
mod blocks;
mod contours;
mod dsm;
mod jobs;
mod levels;
mod makebreak;
mod polyconv;
mod rl;
mod s2p;
mod splines;
mod vpoints;
mod dvt;
mod help;
mod model;
mod ui;
mod views;
mod vpm;
mod vpsi;
mod xref;

use std::sync::{Arc, Mutex, OnceLock};

use ocs_plugin_api::export_plugin;
use ocs_plugin_api::host::{BuiltinPlugin, Handle, HostApi, PluginRequestSender};
use ocs_plugin_api::host::{EntityType, TableOperation};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
use ocs_plugin_api::manifest::{ApiVersion, PluginManifest};
use ocs_plugin_api::ribbon::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

static MANIFEST: PluginManifest = PluginManifest {
    id: "com.beebeesix.ocs-plugin-tools",
    name: "Tools",
    version: env!("CARGO_PKG_VERSION"),
    description: "A collection of tools for Open CAD Studio.",
    api_version: ApiVersion::CURRENT,
    ribbon_order: 120,
    xdata_apps: &[],
    command_prefixes: &["STEAL", "DVT", "01", "02", "03", "04", "05", "06", "07", "08", "09", "ZE", "UV", "UW", "XFZ", "XTW", "XFIX", "VPM", "VPSI", "Y", "UC3", "3F", "AE", "C2", "DDE", "DLE", "F*", "O*", "LOF", "LON", "T*", "A*", "OL", "OE", "OI", "ON", "IB", "CB", "PG", "PGA", "CW", "PW", "T2M", "CLOUD", "UE", "UG", "UP", "UPS", "UGS", "VR", "VS", "ZD", "ZX", "ZP", "ZW", "ZO", "ZI", "Z8", "LOGO", "LOGF", "AH", "AV", "PUA", "PULI", "PUB", "TOOLSHELP", "DSM", "DSMM", "TTAPPLY", "3PB", "3PP", "3PV", "RLD", "RLG", "3P2P", "2P3P", "3P0", "3DF", "3DL", "S2P", "3V", "CTM", "CTI", "CTS", "CCBL", "3B", "C*D", "ZXL"],
};

/// Step-by-step log in the temp folder (%TEMP%\ocs-tools.log) so a silent failure can be diagnosed.
pub fn log(msg: &str) {
    use std::io::Write;
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    let t = T0.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    let path = std::env::temp_dir().join("ocs-tools.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{t:>8.1}s] {msg}");
    }
}

pub fn log_path() -> String {
    std::env::temp_dir().join("ocs-tools.log").display().to_string()
}

// ----------------------------------------------------------------------
// The host connection used by the window and its worker threads
// ----------------------------------------------------------------------
/// The drawing tab Steal writes into: remembered from the last STEAL command.
#[derive(Clone)]
pub struct Target {
    pub sender: Arc<dyn PluginRequestSender>,
    pub tab_id: u64,
}

fn target_slot() -> &'static Mutex<Option<Target>> {
    static T: OnceLock<Mutex<Option<Target>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(None))
}

pub fn target() -> Option<Target> {
    target_slot().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Called from `dispatch`: remember the active tab and a thread-safe request sender.
fn attach(host: &mut dyn HostApi) -> bool {
    let Some(sender) = host.plugin_request_sender() else { return false };
    let tab_id = host.tab_id();
    *target_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(Target { sender: Arc::from(sender), tab_id });
    true
}

/// [`model::Ops`] over the request sender: how the window thread edits the drawing.
pub struct SenderOps {
    pub sender: Arc<dyn PluginRequestSender>,
}

impl SenderOps {
    fn send(&self, req: PluginRequest) -> Result<PluginResponse, String> {
        match self.sender.request(req) {
            Ok(PluginResponse::Error(e)) => Err(e),
            Ok(other) => Ok(other),
            Err(e) => Err(e.0),
        }
    }
}

impl model::Ops for SenderOps {
    fn table_operation(&mut self, operation: TableOperation) -> Result<Handle, String> {
        match self.send(PluginRequest::TableOperation { operation })? {
            PluginResponse::TableResult(r) => r,
            other => Err(format!("unexpected reply: {other:?}")),
        }
    }
    fn add_entity(&mut self, entity: EntityType) -> Handle {
        match self.send(PluginRequest::AddEntity(entity)) {
            Ok(PluginResponse::Handle(h)) => h,
            _ => Handle::NULL,
        }
    }
    fn begin_undo(&mut self, label: &str) {
        let _ = self.send(PluginRequest::BeginUndoGroup { label: label.to_string() });
    }
    fn end_undo(&mut self) {
        let _ = self.send(PluginRequest::EndUndoGroup);
        let _ = self.send(PluginRequest::SetDirty);
        let _ = self.send(PluginRequest::BumpGeometry);
    }
}

/// Names already in the open drawing (a snapshot request to the host).
pub fn existing_names(sender: &Arc<dyn PluginRequestSender>) -> Result<model::Existing, String> {
    match sender.request(PluginRequest::DocumentSnapshot) {
        Ok(PluginResponse::Document(doc)) => Ok(model::Existing::of(&doc)),
        Ok(PluginResponse::Error(e)) => Err(e),
        Ok(other) => Err(format!("unexpected reply: {other:?}")),
        Err(e) => Err(e.0),
    }
}

// ----------------------------------------------------------------------
// The plugin
// ----------------------------------------------------------------------
struct ToolsPlugin;

impl BuiltinPlugin for ToolsPlugin {
    fn manifest(&self) -> &'static PluginManifest {
        &MANIFEST
    }

    fn ribbon(&self) -> Box<dyn CadModule> {
        Box::new(ToolsModule)
    }

    fn dispatch(&self, host: &mut dyn HostApi, cmd: &str) -> bool {
        if cmd.eq_ignore_ascii_case("TOOLSHELP") {
            help::run(host);
            return true;
        }
        if let Some(act) = aliases::lookup(cmd) {
            aliases::run(host, cmd, act);
            return true;
        }
        if cmd.eq_ignore_ascii_case(jobs::APPLY) {
            jobs::apply(host, "Tools");
            return true;
        }
        if let Some(c) = levels::command(cmd) {
            levels::start(host, c);
            return true;
        }
        if s2p::command(cmd) {
            s2p::start(host);
            return true;
        }
        if vpoints::command(cmd) {
            vpoints::run(host);
            return true;
        }
        if let Some((c, tag)) = polyconv::command(cmd) {
            polyconv::run(host, c, tag);
            return true;
        }
        if let Some(is_runner) = batch::command(cmd) {
            if is_runner {
                batch::start(host);
            } else {
                batch::run_zoom(host);
            }
            return true;
        }
        if makebreak::command(cmd) {
            makebreak::start(host);
            return true;
        }
        if let Some(c) = contours::command(cmd) {
            contours::start(host, c);
            return true;
        }
        if let Some(c) = rl::command(cmd) {
            rl::start(host, c);
            return true;
        }
        if let Some(units) = dsm::command(cmd) {
            dsm::start(host, units);
            return true;
        }
        if let Some(c) = xref::command(cmd) {
            xref::run(host, c);
            return true;
        }
        if cmd.eq_ignore_ascii_case("VPSI") {
            vpsi::run(host);
            return true;
        }
        if cmd.eq_ignore_ascii_case("VPM") {
            vpm::run(host);
            return true;
        }
        if let Some(line) = views::host_command(cmd) {
            views::run_lines(host, cmd, line, line.contains('\n'));
            return true;
        }
        if cmd.eq_ignore_ascii_case("DVT") {
            dvt::start(host);
            return true;
        }
        if !cmd.eq_ignore_ascii_case("STEAL") {
            return false;
        }
        log("--- STEAL started");
        if !attach(host) {
            host.push_error("Steal: the host gave the plugin no request channel, so it cannot edit the drawing.");
        }
        match ui::open() {
            Ok(()) => log("window shown"),
            Err(e) => {
                log(&format!("window failed: {e}"));
                host.push_error(&format!("Steal: {e}"));
            }
        }
        log("--- STEAL finished");
        true
    }
}

struct ToolsModule;

impl CadModule for ToolsModule {
    fn id(&self) -> &'static str {
        MANIFEST.id
    }

    fn title(&self) -> &'static str {
        "Tools"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: OnceLock<Vec<RibbonGroup>> = OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![
                RibbonGroup {
                    title: "Import",
                    tools: vec![RibbonItem::LargeTool(ToolDef {
                        id: "STEAL",
                        label: "Steal",
                        icon: IconKind::Glyph("S"),
                        event: ModuleEvent::Command("STEAL".to_string()),
                    })],
                },
                RibbonGroup {
                    title: "View",
                    tools: vec![
                        RibbonItem::LargeTool(ToolDef {
                            id: "DVT",
                            label: "DVT",
                            icon: IconKind::Glyph("D"),
                            event: ModuleEvent::Command("DVT".to_string()),
                        }),
                        RibbonItem::LargeTool(ToolDef {
                            id: "VPM",
                            label: "VPM",
                            icon: IconKind::Glyph("V"),
                            event: ModuleEvent::Command("VPM".to_string()),
                        }),
                        RibbonItem::LargeTool(ToolDef {
                            id: "VPSI",
                            label: "VPSI",
                            icon: IconKind::Glyph("I"),
                            event: ModuleEvent::Command("VPSI".to_string()),
                        }),
                    ],
                },
                RibbonGroup {
                    title: "Scale",
                    tools: vec![
                        RibbonItem::LargeTool(ToolDef {
                            id: "DSM",
                            label: "DSM",
                            icon: IconKind::Glyph("M"),
                            event: ModuleEvent::Command("DSM".to_string()),
                        }),
                        RibbonItem::LargeTool(ToolDef {
                            id: "DSMM",
                            label: "DSMM",
                            icon: IconKind::Glyph("m"),
                            event: ModuleEvent::Command("DSMM".to_string()),
                        }),
                    ],
                },
                RibbonGroup {
                    title: "3D polylines",
                    tools: vec![tool("3PB", "B"), tool("3PP", "P"), tool("3PV", "V"), tool("3V", "v"), tool("3B", "3")],
                },
                RibbonGroup {
                    title: "Convert",
                    tools: vec![
                        tool("3P2P", "2"),
                        tool("2P3P", "3"),
                        tool("3P0", "0"),
                        tool("3DF", "F"),
                        tool("3DL", "L"),
                        tool("S2P", "S"),
                    ],
                },
                RibbonGroup {
                    title: "Contours",
                    tools: vec![
                        tool("RLD", "D"),
                        tool("RLG", "G"),
                        tool("CTM", "M"),
                        tool("CTI", "I"),
                        tool("CTS", "T"),
                        tool("CCBL", "C"),
                    ],
                },
                RibbonGroup { title: "Batch", tools: vec![tool("C*D", "*"), tool("ZXL", "Z")] },
                RibbonGroup {
                    title: "Help",
                    tools: vec![RibbonItem::LargeTool(ToolDef {
                        id: "TOOLSHELP",
                        label: "Help",
                        icon: IconKind::Glyph("?"),
                        event: ModuleEvent::Command("TOOLSHELP".to_string()),
                    })],
                },
                RibbonGroup {
                    title: "Xref",
                    tools: vec![
                        RibbonItem::LargeTool(ToolDef {
                            id: "XFZ",
                            label: "XFZ",
                            icon: IconKind::Glyph("F"),
                            event: ModuleEvent::Command("XFZ".to_string()),
                        }),
                        RibbonItem::LargeTool(ToolDef {
                            id: "XTW",
                            label: "XTW",
                            icon: IconKind::Glyph("T"),
                            event: ModuleEvent::Command("XTW".to_string()),
                        }),
                        RibbonItem::LargeTool(ToolDef {
                            id: "XFIX",
                            label: "XFIX",
                            icon: IconKind::Glyph("X"),
                            event: ModuleEvent::Command("XFIX".to_string()),
                        }),
                    ],
                },
            ]
        })
    }
}

export_plugin!(ToolsPlugin);

#[cfg(test)]
mod tests;

/// A large ribbon button that runs the command of the same name.
fn tool(command: &'static str, glyph: &'static str) -> RibbonItem {
    RibbonItem::LargeTool(ToolDef {
        id: command,
        label: command,
        icon: IconKind::Glyph(glyph),
        event: ModuleEvent::Command(command.to_string()),
    })
}
