//! Parent input must stop Freefall. Only the lab GTK fixture receives real
//! Wayland events. The delayed takeover also tests the portal hold logic.
#![cfg(target_os = "linux")]

mod omarchy;

use freefall_client_core::fakes;
use freefall_client_core::lines::Button;
use freefall_client_core::protocol::{Mode, encode, ev};
use freefall_client_core::transport::{Incoming, Transport, mem_pair};
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::monitor::stop_events;
use freefall_linux::portal_dbus::RemoteInput;
use freefall_linux::{input::Op, keysyms};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    BetweenCommands,
    DuringWait,
    DuringDrag,
}

fn trigger_stop(stimulus: &str, display: &str, bin: &str, args: &[&str]) {
    run(display, bin, args);
    let deadline = Instant::now() + WAIT;
    while !observed_stop() {
        assert!(Instant::now() < deadline, "no stop on {stimulus}");
        sleep(Duration::from_millis(5));
    }
}

fn check_batch(stimulus: &'static str, display: &'static str, bin: &'static str, args: &'static [&'static str]) {
    check_takeover(stimulus, Scenario::BetweenCommands, move || {
        trigger_stop(stimulus, display, bin, args);
    });
}

fn wait_for(name: &str) {
    let path = format!("/tmp/held-{name}");
    let deadline = Instant::now() + WAIT;
    while !Path::new(&path).exists() {
        assert!(Instant::now() < deadline, "GTK did not observe {name}");
        sleep(Duration::from_millis(5));
    }
}

// Keep each virtual device alive until its matching up event. Only this
// closure replaces portal delivery: the session and RemoteInput are real.
fn virtual_input() -> RemoteInput {
    fn spawn(bin: &str, args: &[&str]) -> Child {
        Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }
    let mut pointer = spawn("/tmp/pointer", &["drag"]);
    let mut key = None;
    let f8 = keysyms::keysym("f8").unwrap();
    RemoteInput::with_sink(move |op| {
        let request = match op {
            Op::Key { keysym, press: true } if keysym == f8 => {
                // wtype waits for EOF on "-" between F8 down and F8 up.
                key = Some(spawn("wtype", &["-P", "F8", "-", "-p", "F8"]));
                wait_for("down");
                return Ok(());
            }
            Op::Key { keysym, press: false } if keysym == f8 => {
                let mut keyboard = key.take().expect("F8 was never held");
                assert!(keyboard.try_wait().unwrap().is_none());
                assert!(!Path::new("/tmp/held-up").exists(), "F8 released before cancellation");
                drop(keyboard.stdin.take());
                assert!(keyboard.wait().unwrap().success());
                wait_for("up");
                return Ok(());
            }
            Op::Motion { x: 640.5, y: 400.5 } => b'o',
            Op::Motion { x: 840.5, y: 400.5 } => b'm',
            Op::Button {
                button: Button::Left,
                press,
            } => {
                if press {
                    b'd'
                } else {
                    b'u'
                }
            }
            _ => panic!("unexpected operation {op:?}"),
        };
        pointer.stdin.as_mut().unwrap().write_all(&[request]).unwrap();
        let mut reply = [0];
        pointer.stdout.as_mut().unwrap().read_exact(&mut reply).unwrap();
        assert_eq!(reply, [request]);
        match request {
            b'd' => wait_for("pressed"),
            b'm' => wait_for("dragged"),
            b'u' => {
                wait_for("returned");
                drop(pointer.stdin.take());
                assert!(pointer.wait().unwrap().success());
            }
            _ => {}
        }
        Ok(())
    })
}

fn check_during_wait() {
    let (arm, start) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        start.recv_timeout(WAIT).unwrap();
        sleep(Duration::from_millis(80));
        assert!(!observed_stop(), "activity before the delayed keyboard stimulus");
        assert!(Path::new("/tmp/held-dragged").exists());
        for marker in ["up", "returned", "misplaced"] {
            assert!(!Path::new(&format!("/tmp/held-{marker}")).exists(), "premature release");
        }
        let sent = Instant::now();
        run("wayland-1", "wtype", &["-k", "t"]);
        sent
    });
    check_takeover("mid-wait keyboard", Scenario::DuringWait, move || arm.send(()).unwrap());
    let finished = Instant::now();
    let elapsed = finished
        .checked_duration_since(worker.join().unwrap())
        .expect("batch finished before the delayed keyboard stimulus");
    assert!(elapsed < WAIT, "virtual input stayed held for {elapsed:?}");
    eprintln!("Sandbox parent keyboard through GTK release and batch completion in {elapsed:?}");
}

// Convert a content-free activity signal into a full stop using the Linux
// client's shortcut path. In the delayed case the monitor never blocks.
fn check_takeover(stimulus: &str, scenario: Scenario, trigger: impl FnOnce() + 'static) {
    for flag in [STOP, ACTIVITY] {
        if Path::new(flag).exists() {
            std::fs::remove_file(flag).unwrap();
        }
    }
    assert!(!observed_stop());
    let (wire, mut brain) = mem_pair();
    let (mut backends, recording) = fakes::backends(None);
    let virtual_holds = scenario != Scenario::BetweenCommands;
    if virtual_holds {
        for marker in ["down", "pressed", "dragged", "returned", "up", "misplaced"] {
            let path = format!("/tmp/held-{marker}");
            if Path::new(&path).exists() {
                std::fs::remove_file(path).unwrap();
            }
        }
        backends.input = Box::new(virtual_input());
    }
    let commands: &[&str] = match scenario {
        Scenario::DuringDrag => &["hold f8", "drag 640 400 840 400", "press b"],
        Scenario::DuringWait => &[
            "move 640 400",
            "hold f8",
            "hold mouse left",
            "move 840 400",
            "wait 5000",
            "press b",
        ],
        Scenario::BetweenCommands => &["hold shift", "hold mouse left", "press a", "press b"],
    };
    let done = commands.len() - 2;
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true; // lab fixture and recorder only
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
        // For the single drag command, wait until GTK has seen motion
        // while pressed. Take over before the normal drop at the destination.
        let ready = match scenario {
            Scenario::DuringDrag => Path::new("/tmp/held-dragged").exists(),
            _ => poll == done + 1,
        };
        if ready && let Some(trigger) = trigger.take() {
            trigger();
        }
        if observed_stop() {
            stop_events(1.0).to_vec()
        } else {
            Vec::new()
        }
    }));
    let cmds: Vec<_> = commands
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
    assert_eq!(client.results.len(), commands.len());
    assert!(client.results[..done].iter().all(|r| r.ok), "{:?}", client.results);
    assert!(client.results[done..].iter().all(|r| !r.ok));
    let mut nacks = Vec::new();
    while let Some(message) = brain.recv(Duration::ZERO).unwrap() {
        if let Incoming::Text(text) = message {
            let event: Value = serde_json::from_str(&text).unwrap();
            if event["type"] == ev::INPUT_NACK {
                nacks.push(event["data"].clone());
            }
        }
    }
    let key = if virtual_holds { "f8" } else { "shift" };
    assert_eq!(
        nacks,
        [json!({
            "scope": "escape", "cmd_ids": [format!("c{done}"), format!("c{}", done+1)],
            "released": [key, "mouse_left"]
        })]
    );
    if virtual_holds {
        assert!(Path::new("/tmp/held-returned").exists());
        assert!(Path::new("/tmp/held-up").exists());
        assert!(!Path::new("/tmp/held-misplaced").exists());
        eprintln!("{stimulus}: GTK saw F8 released and the dragged button return to its origin before release");
        return;
    }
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
    check_takeover("mid-drag keyboard", Scenario::DuringDrag, || {
        trigger_stop("mid-drag keyboard", "wayland-1", "wtype", &["-k", "t"]);
    });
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
