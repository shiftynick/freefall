//! Read the private Chromium meeting page. There is no browser action path.
#![cfg(all(target_os = "linux", feature = "pipewire"))]

#[path = "omarchy/background.rs"]
pub mod background;
mod omarchy;

use std::env;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use background::{Fixture, hyprctl, status};
use freefall_client_core::backend::{Accessibility, AxAction, Backends};
use freefall_client_core::privacy::{AxNode, CaptureScope, ProcessProbe, TargetBinding, element_table};
use freefall_client_core::protocol::{AxElement, BrainEvent, Mode};
use freefall_client_core::transport::{Incoming, Transport, WsTransport};
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::input::ElementsOnly;
use freefall_linux::monitor::stop_events;
use freefall_linux::portal_dbus::{Portal, PortalCapture};
use freefall_linux::proc::ProcProbe;
use serde::Deserialize;

fn stopped() -> bool {
    Path::new("/tmp/stop-shortcut").try_exists().unwrap()
        || Path::new("/tmp/workspace-stop").try_exists().unwrap()
        || !Path::new("/tmp/activity-ready").is_file()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    chromium: Browser,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Browser {
    pid: u32,
    ticks: u64,
    id: String,
}

impl Browser {
    fn check(&self) {
        assert!(!stopped(), "stop or monitor loss");
        assert_eq!(status("/tmp/browser.json")["pid"], self.pid);
        assert_eq!(ProcProbe.start_time(self.pid), Some(self.ticks));
        let windows = hyprctl("clients");
        let mut matches = windows.as_array().unwrap().iter().filter(|w| w["pid"] == self.pid);
        let window = matches.next().expect("missing Chromium window");
        assert!(matches.next().is_none(), "ambiguous Chromium window");
        assert_eq!(window["stableId"], self.id);
        assert_eq!(window["class"], "chrome-__tmp_brief.html-Default");
        assert_eq!(window["title"], "Freefall meeting notes");
        assert_eq!(window["mapped"], true);
        assert_eq!(window["visible"], true);
        assert_eq!(window["xwayland"], false);
    }

    fn verify_launch(&self) {
        assert!(self.pid > 0 && self.ticks > 0 && !self.id.is_empty());
        assert!(
            fs::read_to_string("/tmp/fixture-pids")
                .unwrap()
                .lines()
                .any(|line| line == self.pid.to_string())
        );
        // Chromium can repack its arguments into a single process title.
        // Neither of the lab's two fixed argument values contains spaces.
        let args = fs::read_to_string(format!("/proc/{}/cmdline", self.pid)).unwrap();
        for (flag, value) in [
            ("--app=", "file:///tmp/brief.html"),
            ("--user-data-dir=", "/tmp/notes-profile"),
        ] {
            let mut matches = args.split(['\0', ' ']).filter_map(|arg| arg.strip_prefix(flag));
            assert_eq!(matches.next(), Some(value), "unexpected Chromium launch");
            assert!(matches.next().is_none(), "ambiguous Chromium flag");
        }
        self.check();
    }
}

// Retain only the visible numbered rows. Browser chrome, control descriptions
// and unrelated content are never included in the accessibility table.
fn rows(roots: &[AxNode], target: TargetBinding, frame: [u32; 2], count: usize) -> Result<Vec<AxNode>, String> {
    let (table, truncated) = element_table(roots, target, frame);
    let mut notes = Vec::new();
    for node in table {
        let Some(title) = node.title else { continue };
        if node.role != "button" || !title.starts_with("Note ") {
            continue;
        }
        let prefix = format!("Note {}. ", notes.len() + 1);
        if node.w <= 0 || node.h <= 0 || !title.strip_prefix(&prefix).is_some_and(|line| !line.trim().is_empty()) {
            return Err("invalid meeting note".into());
        }
        notes.push(AxNode {
            role: node.role,
            title: Some(title),
            owner: Some(target),
            enabled: node.enabled.unwrap_or(true),
            rect: [node.x, node.y, node.w, node.h],
            ..Default::default()
        });
    }
    if truncated || notes.len() != count {
        return Err("incomplete meeting notes".into());
    }
    Ok(notes)
}

struct ReadOnly {
    ax: Box<dyn Accessibility>,
    count: usize,
    initial: Option<Vec<AxNode>>,
}

impl Accessibility for ReadOnly {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if stopped() {
                return Err("capture stopped".into());
            }
            let roots = self.ax.tree(target, region, frame)?;
            match rows(&roots, target, frame, self.count) {
                Ok(notes) => {
                    if self.initial.get_or_insert_with(|| notes.clone()) != &notes {
                        return Err("meeting page changed".into());
                    }
                    return Ok(notes);
                }
                // Chromium can register before its renderer populates the first tree.
                Err(_) if self.initial.is_none() && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(80))
                }
                Err(reason) => return Err(reason),
            }
        }
    }

    fn act(&mut self, _: TargetBinding, _: &AxElement, _: &AxAction) -> Result<&'static str, String> {
        Err("Chromium notes are read-only".into())
    }
}

struct NotesWire<'a> {
    ws: WsTransport,
    browser: &'a Browser,
}

fn check_event(text: &str) -> Result<(), String> {
    match BrainEvent::parse(text)? {
        BrainEvent::Commands(_) | BrainEvent::ConfirmRequest(_) | BrainEvent::AxQuery(_) | BrainEvent::Error(_) => {
            Err("unexpected request to read-only browser".into())
        }
        _ => Ok(()),
    }
}

impl Transport for NotesWire<'_> {
    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.browser.check();
        self.ws.send_text(text)
    }

    fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.browser.check();
        self.ws.send_binary(bytes)
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, String> {
        let incoming = self.ws.recv(timeout)?;
        if let Some(Incoming::Text(text)) = &incoming {
            check_event(text)?;
        }
        Ok(incoming)
    }
}

#[test]
#[ignore = "requires the isolated Omarchy notes workspace"]
fn notes() {
    omarchy::require_lab();
    assert_eq!(env::var("OFALL_NOTES").as_deref(), Ok("1"));
    let complete = Path::new("/tmp/tasks-complete");
    assert!(!complete.try_exists().unwrap());
    let count = env::var("OFALL_NOTE_COUNT").unwrap().parse().unwrap();
    assert!((1..=6).contains(&count));
    let port: u16 = env::var("OFALL_TASK_PORT").unwrap().parse().unwrap();
    let Selection { chromium } = serde_json::from_str(&env::var("OFALL_BINDINGS").unwrap()).unwrap();
    chromium.verify_launch();
    let fixture = Fixture::connect_pid(chromium.pid);
    assert_eq!(fixture.target.start_time, chromium.ticks);
    let portal = Portal::connect().unwrap();
    chromium.check();
    fs::write("/tmp/share-window", &chromium.id).unwrap();
    let session = portal.start(true, false);
    fs::remove_file("/tmp/share-window").unwrap();
    let mut session = session.unwrap();
    let frames = session.open_frames().unwrap();
    let backends = Backends {
        capture: Box::new(PortalCapture::new(Rc::new(session), frames, Some(fixture.target))),
        ax: Box::new(ReadOnly {
            ax: Box::new(fixture.ax),
            count,
            initial: None,
        }),
        input: Box::new(ElementsOnly),
        probe: Box::new(ProcProbe),
    };
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: fixture.target,
        name: "chromium".into(),
    };
    let timeout = Duration::from_secs(5);
    let ws = WsTransport::connect(&format!("ws://127.0.0.1:{port}/v1/session"), timeout).unwrap();
    let mut client = Client::new(cfg, NotesWire { ws, browser: &chromium }, backends);
    client.set_user_monitor(Box::new(|| if stopped() { stop_events(1.0).to_vec() } else { vec![] }));
    client.start(timeout).unwrap();
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut next = Instant::now();
    while !complete.try_exists().unwrap() {
        assert!(Instant::now() < deadline, "notes request timed out");
        client.poll_user().unwrap();
        assert!(!client.stopped());
        if Instant::now() >= next {
            fixture.foreground.assert_unchanged();
            assert!(client.capture_once().unwrap());
            next = Instant::now() + Duration::from_millis(500);
        }
        client.pump(Duration::from_millis(30)).unwrap();
    }
    assert!(!client.stopped() && client.results.is_empty());
    fixture.foreground.assert_unchanged();
    chromium.check();
    eprintln!("Verified private Chromium notes, no input, foreground and pointer unchanged");
}

#[test]
fn reject_browser_commands_and_queries_before_dispatch() {
    use freefall_client_core::protocol::{encode, ev};
    use serde_json::json;

    let commands = json!({"cmds": [{"cmd_id": "c", "line": "press #1"}]});
    let query = json!({"query_id": "q"});
    for (kind, payload) in [(ev::COMMANDS, commands), (ev::AX_QUERY, query)] {
        let wire = encode(kind, None, 0., 1, &payload);
        assert!(BrainEvent::parse(&wire).is_ok());
        assert!(check_event(&wire).is_err());
    }
}

#[test]
fn only_complete_visible_notes_survive() {
    let target = TargetBinding { pid: 9, start_time: 42 };
    let note = AxNode {
        role: "button".into(),
        title: Some("Note 1. A decision".into()),
        label: Some("unrelated metadata".into()),
        owner: Some(target),
        rect: [0, 0, 20, 20],
        ..Default::default()
    };
    let read = |roots: &[AxNode]| rows(roots, target, [100, 100], 1);
    let table = read(std::slice::from_ref(&note)).unwrap();
    assert_eq!(table[0].title, note.title);
    assert!(table[0].label.is_none());
    assert!(read(&[note.clone(), note.clone()]).is_err());
    let hidden = AxNode {
        secure: true,
        ..note.clone()
    };
    let foreign = AxNode {
        owner: None,
        ..note.clone()
    };
    let outside = AxNode {
        rect: [0, 100, 10, 10],
        ..note
    };
    for row in [hidden, foreign, outside] {
        assert!(read(&[row]).is_err());
    }
}
