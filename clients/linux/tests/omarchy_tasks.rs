//! Two private, background Freefall clients on disposable GTK and Qt windows.
//! The model sees live accessibility labels. Only this test checks the answer key.
#![cfg(all(target_os = "linux", feature = "pipewire"))]

#[path = "omarchy/background.rs"]
pub mod background;
mod omarchy;

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use background::{Fixture, Foreground, status};
use freefall_client_core::backend::Backends;
use freefall_client_core::privacy::CaptureScope;
use freefall_client_core::protocol::{BrainEvent, Mode};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::input::ElementsOnly;
use freefall_linux::monitor::stop_events;
use freefall_linux::portal_dbus::{Portal, PortalCapture};
use freefall_linux::proc::ProcProbe;

struct App {
    client: Client<WsTransport>,
    foreground: Foreground,
}

impl App {
    fn open(name: &str, port: u16) -> Self {
        let pid = status(&format!("/tmp/{name}.json"))["pid"].as_u64().unwrap();
        let fixture = Fixture::connect_pid(pid.try_into().unwrap());
        let windows = background::hyprctl("clients");
        let matches: Vec<_> = windows.as_array().unwrap().iter().filter(|w| w["pid"] == pid).collect();
        let [window] = matches.as_slice() else {
            panic!("expected one {name} window")
        };
        std::fs::write("/tmp/share-window", window["stableId"].as_str().unwrap()).unwrap();
        let mut session = Portal::connect().unwrap().start(true, false).unwrap();
        std::fs::remove_file("/tmp/share-window").unwrap();
        let source = session.open_frames().unwrap();
        let capture = PortalCapture::new(Rc::new(session), source, Some(fixture.target));
        let backends = Backends {
            capture: Box::new(capture),
            ax: Box::new(fixture.ax),
            input: Box::new(ElementsOnly),
            probe: Box::new(ProcProbe),
        };
        let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
        cfg.mode = Mode::Background;
        cfg.scope = CaptureScope::Private {
            display: 1,
            binding: fixture.target,
            name: name.into(),
        };
        let url = format!("ws://127.0.0.1:{port}/v1/session");
        let timeout = Duration::from_secs(5);
        let mut client = Client::new(cfg, WsTransport::connect(&url, timeout).unwrap(), backends);
        // The lab's F12 and monitor loss stop both sessions. No desktop binding.
        client.set_user_monitor(Box::new(|| {
            if Path::new("/tmp/stop-shortcut").exists() || !Path::new("/tmp/activity-ready").exists() {
                stop_events(1.0).to_vec()
            } else {
                vec![]
            }
        }));
        client.start(timeout).unwrap();
        assert!(client.capture_once().unwrap());
        Self {
            client,
            foreground: fixture.foreground,
        }
    }

    fn pump(&mut self, refresh: bool) {
        let client = &mut self.client;
        client.poll_user().unwrap();
        assert!(!client.stopped());
        let event = client.pump(Duration::from_millis(15)).unwrap();
        match event {
            Some(BrainEvent::Error(_) | BrainEvent::ConfirmRequest(_)) => {
                panic!("unexpected request: {:?}", client.log)
            }
            Some(BrainEvent::Commands(_)) => {
                let result = client.results.last().unwrap();
                assert!(result.ok, "{result:?}");
                self.foreground.assert_unchanged();
            }
            _ => {}
        }
        if refresh {
            assert!(client.capture_once().unwrap());
        }
    }

    fn verify(&self, expected: &[&str]) {
        self.foreground.assert_unchanged();
        let actions: Vec<_> = self
            .client
            .results
            .iter()
            .map(|r| {
                assert!(r.ok);
                r.observed.as_ref().unwrap()["via"].as_str().unwrap()
            })
            .collect();
        assert_eq!(actions, expected);
    }
}

#[test]
#[ignore = "requires the isolated Omarchy lab with the local task model"]
fn triage() {
    omarchy::require_lab();
    assert_eq!(std::env::var("OFALL_TASKS").as_deref(), Ok("1"));
    let port = std::env::var("OFALL_TASK_PORT").unwrap().parse().unwrap();
    let mut inbox = App::open("inbox", port);
    let mut drafts = App::open("drafts", port);
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut next = Instant::now();
    while !Path::new("/tmp/tasks-complete").exists() {
        assert!(Instant::now() < deadline, "triage timed out");
        let refresh = Instant::now() >= next;
        if refresh {
            next = Instant::now() + Duration::from_millis(350);
        }
        inbox.pump(refresh);
        drafts.pump(refresh);
    }
    inbox.verify(&["ax-press"; 3]);
    drafts.verify(&["ax-insert", "ax-press"].repeat(4));
    let source = status("/tmp/inbox.json");
    let rows = status("/tmp/drafts.json");
    assert_eq!(source["index"], 3);
    assert_eq!(rows["rows"].as_array().unwrap().len(), 4);
    assert_eq!(rows["rows"], source["expected"], "wrong department or ticket number");
    eprintln!("Four verified drafts, 11 background actions, foreground and pointer unchanged");
}
