//! Background session against Qt Widgets. Only the image and brain are
//! fixtures. Element tables, guarded actions and AT-SPI calls are real.
#![cfg(target_os = "linux")]

#[path = "omarchy/background.rs"]
mod background;
mod omarchy;

use background::{Fixture, status, wait_for};
use freefall_client_core::backend::Backends;
use freefall_client_core::fakes::FakeCapture;
use freefall_client_core::privacy::{CaptureScope, WindowInfo};
use freefall_client_core::protocol::{Mode, encode, ev};
use freefall_client_core::transport::{Incoming, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::input::{BACKGROUND_REFUSAL, ElementsOnly};
use freefall_linux::proc::ProcProbe;
use serde_json::{Value, json};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);
const STATUS: &str = "/tmp/qt.json";

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn qt_background_session() {
    omarchy::require_lab();
    let fixture = Fixture::connect(STATUS);
    let target = fixture.target;
    let mut capture = FakeCapture::new();
    capture.owner = Some(target);
    capture.windows.push(WindowInfo {
        owner: target,
        rect: fixture.region(),
        on_screen: true,
    });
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
        binding: target,
        name: "freefall-qt".into(),
    };
    let (wire, mut brain) = mem_pair();
    let mut client = Client::new(cfg, wire, backends);
    brain
        .send_text(encode(
            ev::SESSION_CREATED,
            Some("s"),
            0.0,
            1,
            &json!({"session":"s","brain":"fixture"}),
        ))
        .unwrap();
    client.start(WAIT).unwrap();
    assert!(client.capture_once().unwrap());
    let table = loop {
        if let Incoming::Text(t) = brain.recv(WAIT).unwrap().unwrap() {
            assert!(
                !t.contains("Qt password") && !t.contains("qt-hidden-sentinel"),
                "protected field published"
            );
            let message: Value = serde_json::from_str(&t).unwrap();
            if message["type"] == ev::AX_ELEMENTS {
                break message["data"].clone();
            }
        }
    };
    let elements = table["elements"].as_array().unwrap();
    assert_eq!(elements.iter().filter(|e| e["role"] == "field").count(), 1);
    let number = |title: &str| {
        elements
            .iter()
            .find(|e| e["title"] == title)
            .unwrap_or_else(|| panic!("missing {title} in {table}"))["n"]
            .as_u64()
            .unwrap()
    };
    let name = number("Qt name");
    let button = number("Qt save");
    let element = |n| json!({"table":table["table"], "n":n});
    let press = json!({
        "cmd_id":"activate", "line":format!("press #{button}"), "mode":"background",
        "frame_seq":1, "element":element(button)
    });
    let cmds = json!([
        {"cmd_id":"text","line":format!("type #{name} \"Zoë λ\""), "mode":"background",
         "frame_seq":1, "element":element(name)},
        press,
        {"cmd_id":"refuse","line":"click 1 1","mode":"background","frame_seq":1}
    ]);
    brain
        .send_text(encode(ev::COMMANDS, Some("s"), 1.0, 2, &json!({"cmds":cmds})))
        .unwrap();
    client.pump(WAIT).unwrap();
    assert_eq!(client.results.len(), 3);
    for (r, via) in client.results.iter().zip(["ax-insert", "ax-press"]) {
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(r.observed.as_ref().unwrap()["via"], via);
    }
    assert_eq!(client.results[2].error.as_deref(), Some(BACKGROUND_REFUSAL));
    wait_for("Qt actions", || {
        let now = status(STATUS);
        now["name"] == "Zoë λ" && now["pressed"] == 1
    });
    // Saving renames the button. A stale command must not press it again.
    let mut stale = press;
    stale["cmd_id"] = json!("stale");
    brain
        .send_text(encode(ev::COMMANDS, Some("s"), 2.0, 3, &json!({"cmds":[stale]})))
        .unwrap();
    client.pump(WAIT).unwrap();
    assert_eq!(client.results[3].error.as_deref(), Some("stale_target"));
    assert_eq!(status(STATUS)["pressed"], 1);
    fixture.foreground.assert_unchanged();
}
