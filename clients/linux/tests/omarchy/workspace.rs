//! Restrictions for the interactive lab worker. All decisions about control
//! names, app lifetimes and budgets are independent of the Python planner.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::env;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use freefall_client_core::backend::{Accessibility, AxAction};
use freefall_client_core::lines;
use freefall_client_core::privacy::{AxNode, ProcessProbe, TargetBinding};
use freefall_client_core::protocol::{AxElement, BrainEvent, CommandResult};
use freefall_client_core::transport::{Incoming, Transport, WsTransport};
use freefall_linux::proc::ProcProbe;
use serde::Deserialize;

use super::background::{hyprctl, status};

pub fn stop_requested() -> bool {
    Path::new("/tmp/stop-shortcut").try_exists().unwrap()
        || Path::new("/tmp/workspace-stop").try_exists().unwrap()
        || !Path::new("/tmp/activity-ready").is_file()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    pid: u32,
    ticks: u64,
    id: String,
}

pub struct Workspace {
    pub names: &'static [&'static str],
    bindings: BTreeMap<String, Binding>,
    saves: Cell<usize>,
}

impl Workspace {
    pub fn from_env() -> Self {
        let names: &'static [&str] = match env::var("OFALL_APPS").unwrap().as_str() {
            "inbox" => &["inbox"],
            "drafts" => &["drafts"],
            "inbox,drafts" => &["inbox", "drafts"],
            _ => panic!("invalid app selection"),
        };
        let bindings: BTreeMap<String, Binding> = serde_json::from_str(&env::var("OFALL_BINDINGS").unwrap()).unwrap();
        assert_eq!(bindings.len(), names.len());
        for &name in names {
            let binding = &bindings[name];
            assert!(binding.pid > 0 && binding.ticks > 0 && !binding.id.is_empty());
        }
        Self {
            names,
            bindings,
            saves: Cell::new(0),
        }
    }

    pub fn pid(&self, name: &str) -> u32 {
        self.check();
        self.bindings[name].pid
    }

    pub fn assert_binding(&self, name: &str, target: TargetBinding, id: &str) {
        let bound = &self.bindings[name];
        assert_eq!(target.pid, bound.pid);
        assert_eq!(target.start_time, bound.ticks);
        assert_eq!(id, bound.id);
    }

    // Check both targets together before opening a share, sending a frame
    // or dispatching an action. A surviving sibling must not keep working
    // after the other selected app has gone away or replaced its window.
    pub fn check(&self) {
        assert!(!stop_requested(), "workspace stop or monitor loss");
        let windows = hyprctl("clients");
        for &name in self.names {
            let bound = &self.bindings[name];
            assert_eq!(status(&format!("/tmp/{name}.json"))["pid"], bound.pid);
            assert_eq!(ProcProbe.start_time(bound.pid), Some(bound.ticks), "lost {name}");
            let mut matches = windows.as_array().unwrap().iter().filter(|w| w["pid"] == bound.pid);
            let window = matches.next().expect("missing selected window");
            assert!(matches.next().is_none(), "ambiguous app window");
            assert_eq!(window["stableId"], bound.id, "stale {name} window");
            assert_eq!(window["class"], format!("ofall-{name}"));
            assert_eq!(
                window["title"],
                if name == "inbox" {
                    "Support inbox"
                } else {
                    "Local drafts"
                }
            );
            assert_eq!(window["xwayland"], false);
            assert_eq!(window["visible"], true);
            assert_eq!(window["mapped"], true);
        }
    }

    pub fn guard(self: &Rc<Self>, name: &'static str, ax: Box<dyn Accessibility>) -> Box<dyn Accessibility> {
        Box::new(GuardedAx {
            workspace: self.clone(),
            name,
            ax,
            inserts: 0,
            presses: 0,
        })
    }

    pub fn verify(&self, name: &str, results: &[CommandResult]) {
        let mut presses = 0;
        let mut inserts = 0;
        for result in results {
            assert!(result.ok);
            match (name, result.observed.as_ref().unwrap()["via"].as_str()) {
                ("inbox" | "drafts", Some("ax-press")) => presses += 1,
                ("drafts", Some("ax-insert")) => inserts += 1,
                _ => panic!("unexpected background action"),
            }
        }
        if name == "inbox" {
            assert!(presses <= 3 && presses <= self.saves.get());
            assert_eq!(status("/tmp/inbox.json")["index"], presses);
        } else {
            assert!(presses <= inserts && inserts <= 4);
            assert_eq!(saved_rows(), presses);
        }
    }
}

fn saved_rows() -> usize {
    status("/tmp/drafts.json")["rows"].as_array().unwrap().len()
}

struct GuardedAx {
    workspace: Rc<Workspace>,
    name: &'static str,
    ax: Box<dyn Accessibility>,
    inserts: usize,
    presses: usize,
}

impl Accessibility for GuardedAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.ax.tree(target, region, frame)
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.workspace.check();
        // Check the freshly re-read element before the underlying AT-SPI
        // call. Never use an acknowledgement alone as proof that Qt saved.
        let via = match (self.name, element.role.as_str(), element.title.as_deref(), action) {
            ("drafts", "field", Some("Ticket number"), AxAction::Insert(number))
                if self.inserts < 4
                    && self.inserts == self.presses
                    && number.len() == 4
                    && number.bytes().all(|c| c.is_ascii_digit())
                    && element.value.as_deref().unwrap_or_default().is_empty() =>
            {
                "ax-insert"
            }
            ("drafts", "button", Some("Billing" | "Shipping"), AxAction::Press) if self.presses < self.inserts => {
                "ax-press"
            }
            ("inbox", "button", Some("Next ticket"), AxAction::Press)
                if self.presses < 3 && self.presses < self.workspace.saves.get() && self.presses < saved_rows() =>
            {
                "ax-press"
            }
            _ => return Err("action outside selected controls or budget".into()),
        };
        if stop_requested() || Path::new("/tmp/tasks-complete").try_exists().unwrap() {
            return Err("workspace ended before action".into());
        }
        let observed = self.ax.act(target, element, action)?;
        assert_eq!(observed, via);
        if via == "ax-insert" {
            self.inserts += 1;
        } else {
            self.presses += 1;
            if self.name == "drafts" {
                self.workspace.saves.set(self.presses);
            }
        }
        Ok(observed)
    }
}

pub struct TaskWire {
    transport: WsTransport,
    workspace: Option<Rc<Workspace>>,
}

impl TaskWire {
    pub fn new(transport: WsTransport, workspace: Option<Rc<Workspace>>) -> Self {
        Self { transport, workspace }
    }
}

impl Transport for TaskWire {
    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.transport.send_text(text)
    }

    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        if let Some(workspace) = &self.workspace {
            workspace.check();
        }
        self.transport.send_binary(bytes)
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String> {
        let message = self.transport.recv(timeout)?;
        // Reject a batch before its first effect. The worker must check
        // each result and get a fresh snapshot before issuing another act.
        if let (Some(workspace), Some(Incoming::Text(text))) = (&self.workspace, &message) {
            match BrainEvent::parse(text)? {
                BrainEvent::Commands(batch)
                    if batch.cmds.len() != 1 || !lines::parse(&batch.cmds[0].line)?.is_element() =>
                {
                    return Err("expected a single workspace element action".into());
                }
                BrainEvent::AxQuery(_) => workspace.check(),
                _ => {}
            }
        }
        Ok(message)
    }
}
