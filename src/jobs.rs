//! Edits that an interactive command works out and the plugin then applies with host access.
//!
//! An `InteractiveCommand` has no host, so when a pick (or a dialog) is done it hands its result
//! over here and ends with a `TTAPPLY` command. That command comes back to the plugin's
//! `dispatch` with the host: the edits are applied as one undo step, a message is printed, and
//! the command can start itself again (for the "pick, pick, pick" tools).

use ocs_plugin_api::host::{CommandStep, EntityType, Handle, HostApi, LayerConfig};
use std::sync::Mutex;

/// The internal command that applies the waiting job.
pub const APPLY: &str = "TTAPPLY";

pub type Restart = Box<dyn FnOnce(&mut dyn HostApi) + Send>;

#[derive(Default)]
pub struct Edits {
    pub layers: Vec<LayerConfig>,
    pub adds: Vec<EntityType>,
    pub updates: Vec<EntityType>,
    pub removes: Vec<Handle>,
    pub message: Option<String>,
    pub error: Option<String>,
    /// Starts the next interactive step once the edits are in.
    pub restart: Option<Restart>,
}

static PENDING: Mutex<Option<Edits>> = Mutex::new(None);

/// Leave `edits` for `TTAPPLY` and end the interactive command.
pub fn submit(edits: Edits) -> CommandStep {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(edits);
    CommandStep::Dispatch(APPLY.to_string())
}

pub fn apply(host: &mut dyn HostApi, name: &str) {
    let Some(job) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    run(host, name, job);
}

/// Apply `job` now (one undo step), print its messages, then start what comes next.
pub fn run(host: &mut dyn HostApi, name: &str, job: Edits) {
    let Edits { layers, adds, updates, removes, message, error, restart } = job;
    let changes = !(layers.is_empty() && adds.is_empty() && updates.is_empty() && removes.is_empty());
    if changes {
        host.begin_undo_group(name);
        for l in layers {
            host.add_layer(l);
        }
        for e in updates {
            if !host.update_entity(e) {
                host.push_error(&format!("{name}: an object could not be changed (locked layer?)"));
            }
        }
        for e in adds {
            if host.add_entity(e).is_null() {
                host.push_error(&format!("{name}: an object could not be added (locked layer?)"));
            }
        }
        for h in removes {
            host.remove_entity(h);
        }
        host.end_undo_group();
    }
    if let Some(m) = message {
        for line in m.lines() {
            host.push_output(line);
        }
    }
    if let Some(m) = error {
        host.push_error(&m);
    }
    if let Some(restart) = restart {
        restart(host);
    }
}
