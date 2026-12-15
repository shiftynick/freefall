//! Exercise Freefall's background actions on a nonfocused GTK Wayland window.
//! Only the disposable Omarchy lab may run this test, even with --ignored.

#![cfg(target_os = "linux")]

mod omarchy;

use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction};
use freefall_client_core::privacy::{ProcessProbe, TargetBinding, element_table};
use freefall_linux::atspi::target_apps;
use freefall_linux::atspi_dbus::DbusSource;
use freefall_linux::ax::AtspiAx;
use freefall_linux::proc::ProcProbe;
use serde_json::Value;

const TARGET: &str = "FREEFALL_FIXTURE_STATUS";
const OTHER: &str = "FREEFALL_OTHER_STATUS";

fn hyprctl(query: &str) -> Value {
    let reply = Command::new("hyprctl").args(["-j", query]).output().unwrap();
    assert!(reply.status.success(), "hyprctl {query} failed");
    serde_json::from_slice(&reply.stdout).unwrap()
}

fn status(var: &str) -> Value {
    serde_json::from_slice(&std::fs::read(std::env::var(var).unwrap()).unwrap()).unwrap()
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn background_actions_leave_foreground_alone() {
    omarchy::require_lab();
    let initial = status(TARGET);
    let pid = u32::try_from(initial["pid"].as_u64().unwrap()).unwrap();
    let target = TargetBinding {
        pid,
        start_time: ProcProbe.start_time(pid).expect("live GTK fixture"),
    };
    assert_eq!(initial["pressed"], 0);
    assert_eq!(initial["name"], "");
    let other_pid = u32::try_from(status(OTHER)["pid"].as_u64().unwrap()).unwrap();
    assert_ne!(other_pid, pid);
    wait_for("the second window to have focus", || {
        hyprctl("activewindow")["pid"] == other_pid
    });
    let other = status(OTHER);
    let pointer = hyprctl("cursorpos");
    assert!(pointer["x"].is_number() && pointer["y"].is_number());

    // Watch for transient focus changes too. Only the two lab windows exist.
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap();
    let events = UnixStream::connect(format!("/run/ofall/hypr/{signature}/.socket2.sock")).unwrap();
    let clients = hyprctl("clients");
    let window = clients.as_array().unwrap().iter().find(|c| c["pid"] == pid).unwrap();
    assert_eq!(window["xwayland"], false);
    let width = u32::try_from(window["size"][0].as_u64().unwrap()).unwrap();
    let height = u32::try_from(window["size"][1].as_u64().unwrap()).unwrap();
    let frame = [width, height];
    let region = [0.0, 0.0, f64::from(width), f64::from(height)];

    let mut ax = AtspiAx::new(DbusSource::connect().unwrap(), Box::new(ProcProbe));
    wait_for("AT-SPI registration", || {
        !target_apps(&mut ax.src, target, &ProcProbe).unwrap().is_empty()
    });
    let stale = TargetBinding {
        pid,
        start_time: target.start_time + 1,
    };
    assert!(target_apps(&mut ax.src, stale, &ProcProbe).unwrap().is_empty());
    for (title, action, expected) in [
        ("Press me", AxAction::Press, "ax-press"),
        ("Name", AxAction::Insert("Ada".into()), "ax-insert"),
    ] {
        // Resolve again after each change. Do not request focus for insertion.
        let roots = ax.tree(target, region, frame).unwrap();
        let (table, _) = element_table(&roots, target, frame);
        assert!(!table.iter().any(|e| e.title.as_deref() == Some("Password")));
        assert!(!serde_json::to_string(&table).unwrap().contains("hunter2"));
        let element = table
            .iter()
            .find(|e| e.title.as_deref() == Some(title))
            .unwrap_or_else(|| panic!("missing {title} in the target's AT-SPI table"));
        assert_eq!(ax.act(stale, element, &action), Err("stale_target".into()));
        assert_eq!(ax.act(target, element, &action), Ok(expected));
        wait_for(expected, || {
            let now = status(TARGET);
            now["pressed"] == 1 && (action == AxAction::Press || now["name"] == "Ada")
        });
        assert_eq!(hyprctl("activewindow")["pid"], other_pid);
        assert_eq!(hyprctl("cursorpos"), pointer);
        assert_eq!(status(OTHER), other);
    }

    events.set_nonblocking(true).unwrap();
    let mut log = Vec::new();
    let err = events
        .take(65536)
        .read_to_end(&mut log)
        .expect_err("lost the focus event stream");
    assert_eq!(err.kind(), ErrorKind::WouldBlock);
    assert!(
        !String::from_utf8_lossy(&log)
            .lines()
            .any(|l| l.starts_with("activewindowv2>>")),
        "focus changed during background actions"
    );
}
