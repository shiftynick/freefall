//! Parent input must stop Freefall. Only the lab GTK fixture receives real
//! Wayland test events. The actual command batch uses a recording backend.
#![cfg(target_os = "linux")]

mod omarchy;

use freefall_client_core::fakes;
use freefall_client_core::protocol::{Mode, encode, ev};
use freefall_client_core::transport::{Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::monitor::stop_events;
use serde_json::json;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

const ACTIVITY: &str = "/tmp/physical-activity";
const STOP: &str = "/tmp/stop-shortcut";
const READY: &str = "/tmp/activity-ready";
const WAIT: Duration = Duration::from_secs(2);

fn observed_stop() -> bool {
    [STOP, ACTIVITY].iter().any(|p| Path::new(p).try_exists().unwrap()) || !Path::new(READY).try_exists().unwrap()
}

fn run(display: &str, bin: &str, args: &[&str]) {
    let mut task = Command::new(bin);
    task.env("WAYLAND_DISPLAY", display).args(args);
    assert!(task.status().unwrap().success(), "failed {task:?}");
}

// Synchronous stimuli arrive between commands 2 and 3.
fn check_batch(stimulus: &'static str, display: &'static str, bin: &'static str, args: &'static [&'static str]) {
    check_takeover(stimulus, "press a", move || {
        run(display, bin, args);
        let deadline = Instant::now() + WAIT;
        while !observed_stop() {
            assert!(Instant::now() < deadline, "no stop on {stimulus}");
            sleep(Duration::from_millis(5));
        }
    });
}

fn check_during_wait() {
    let (arm, start) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        start.recv_timeout(WAIT).unwrap();
        sleep(Duration::from_millis(80));
        assert!(!observed_stop(), "activity before the delayed keyboard stimulus");
        let sent = Instant::now();
        run("wayland-1", "wtype", &["-k", "t"]);
        sent
    });
    check_takeover("mid-wait keyboard", "wait 5000", move || arm.send(()).unwrap());
    let finished = Instant::now();
    let elapsed = finished
        .checked_duration_since(worker.join().unwrap())
        .expect("batch finished before the delayed keyboard stimulus");
    assert!(elapsed < WAIT, "pending input stayed held for {elapsed:?}");
    eprintln!("Sandbox parent keyboard through recorded release and batch completion in {elapsed:?}");
}

// Convert a content-free activity signal into a full stop using the Linux
// client's shortcut path. In the delayed case the monitor never blocks.
fn check_takeover(stimulus: &str, third: &str, trigger: impl FnOnce() + 'static) {
    for flag in [STOP, ACTIVITY] {
        if Path::new(flag).exists() {
            std::fs::remove_file(flag).unwrap();
        }
    }
    assert!(!observed_stop());
    let (wire, mut brain) = mem_pair();
    let (backends, recording) = fakes::backends(None);
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true; // the in-memory recorder is the only recipient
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
    let mut poll = 0;
    let mut trigger = Some(trigger);
    client.set_user_monitor(Box::new(move || {
        poll += 1;
        if poll == 3 {
            trigger.take().unwrap()();
        }
        if observed_stop() {
            stop_events(1.0).to_vec()
        } else {
            Vec::new()
        }
    }));
    let cmds: Vec<_> = ["hold shift", "hold mouse left", third, "press b"]
        .iter()
        .enumerate()
        .map(|(id, line)| {
            json!({
                "cmd_id":format!("c{id}"), "line":line,"frame_seq":1,"mode":"drive"
            })
        })
        .collect();
    brain
        .send_text(encode(ev::COMMANDS, Some("s"), 1.0, 2, &json!({"cmds":cmds})))
        .unwrap();
    client.pump(WAIT).unwrap();
    assert!(client.stopped());
    assert_eq!(
        client.results.iter().map(|r| r.ok).collect::<Vec<_>>(),
        [true, true, false, false]
    );
    assert_eq!(
        recording
            .posted
            .borrow()
            .iter()
            .map(|(_, e)| e.to_string())
            .collect::<Vec<_>>(),
        ["key_down shift", "mouse_down left", "mouse_up left", "key_up shift"]
    );
    assert!(recording.held.borrow().is_empty());
    eprintln!("{stimulus} stopped both pending commands and released the recorded holds");
}

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn takeover() {
    omarchy::require_lab();
    assert!(!observed_stop());
    run("wayland-2", "wtype", &["-d", "20", "hello"]);
    run("wayland-2", "/tmp/pointer", &["click"]);
    let deadline = Instant::now() + WAIT;
    while !Path::new("/tmp/clicked-after-text").exists() {
        assert!(Instant::now() < deadline, "fixture missed typing or the pointer click");
        sleep(Duration::from_millis(10));
    }
    assert!(!observed_stop(), "agent input triggered its own stop");
    check_batch("motion", "wayland-1", "/tmp/pointer", &["move"]);
    check_batch("button", "wayland-1", "/tmp/pointer", &["button"]);
    check_batch("keyboard", "wayland-1", "wtype", &["-k", "t"]);
    check_during_wait();
    check_batch("shortcut", "wayland-2", "wtype", &["-k", "F12"]);
    assert!(Path::new(STOP).exists());
    check_batch(
        "monitor unload",
        "wayland-2",
        "hyprctl",
        &["plugin", "unload", "/tmp/activity.so"],
    );
    assert!(!Path::new(READY).exists());
}
