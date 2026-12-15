//! Shared setup and foreground checks for lab accessibility fixtures.

use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::{Duration, Instant};

use freefall_client_core::privacy::{ProcessProbe, TargetBinding};
use freefall_linux::atspi::target_apps;
use freefall_linux::atspi_dbus::DbusSource;
use freefall_linux::ax::AtspiAx;
use freefall_linux::proc::ProcProbe;
use serde_json::Value;

pub fn hyprctl(query: &str) -> Value {
    let reply = Command::new("hyprctl").args(["-j", query]).output().unwrap();
    assert!(reply.status.success(), "hyprctl {query} failed");
    serde_json::from_slice(&reply.stdout).unwrap()
}

pub fn status(path: &str) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

pub fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub struct Foreground {
    path: String,
    state: Value,
    pointer: Value,
    events: UnixStream,
}

impl Foreground {
    fn watch(target: u32) -> Self {
        let path = std::env::var("FREEFALL_OTHER_STATUS").unwrap();
        let pid = u32::try_from(status(&path)["pid"].as_u64().unwrap()).unwrap();
        assert_ne!(pid, target);
        wait_for("foreground GTK window", || hyprctl("activewindow")["pid"] == pid);
        let pointer = hyprctl("cursorpos");
        assert!(pointer["x"].is_number() && pointer["y"].is_number());

        // The event socket catches transient focus changes between snapshots.
        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").unwrap();
        let events = UnixStream::connect(format!("/run/ofall/hypr/{signature}/.socket2.sock")).unwrap();
        events.set_nonblocking(true).unwrap();
        Self {
            state: status(&path),
            path,
            pointer,
            events,
        }
    }

    pub fn assert_unchanged(&self) {
        assert_eq!(hyprctl("activewindow")["pid"], self.state["pid"]);
        assert_eq!(hyprctl("cursorpos"), self.pointer);
        assert_eq!(status(&self.path), self.state);
        let mut log = Vec::new();
        let err = (&self.events)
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
}

pub struct Fixture {
    pub target: TargetBinding,
    pub ax: AtspiAx<DbusSource>,
    pub frame: [u32; 2],
    pub foreground: Foreground,
}

impl Fixture {
    pub fn connect(path: &str) -> Self {
        let initial = status(path);
        assert_eq!(initial["pressed"], 0);
        assert_eq!(initial["name"], "");
        Self::connect_pid(u32::try_from(initial["pid"].as_u64().unwrap()).unwrap())
    }

    pub fn connect_pid(pid: u32) -> Self {
        let target = TargetBinding {
            pid,
            start_time: ProcProbe.start_time(pid).expect("live background fixture"),
        };
        let foreground = Foreground::watch(pid);
        let clients = hyprctl("clients");
        let window = clients.as_array().unwrap().iter().find(|c| c["pid"] == pid).unwrap();
        assert_eq!(window["xwayland"], false);
        let frame = [0, 1].map(|i| u32::try_from(window["size"][i].as_u64().unwrap()).unwrap());
        let mut ax = AtspiAx::new(DbusSource::connect().unwrap(), Box::new(ProcProbe));
        wait_for("AT-SPI registration", || {
            !target_apps(&mut ax.src, target, &ProcProbe).unwrap().is_empty()
        });
        Self {
            target,
            ax,
            frame,
            foreground,
        }
    }

    pub fn region(&self) -> [f64; 4] {
        [0.0, 0.0, f64::from(self.frame[0]), f64::from(self.frame[1])]
    }
}
