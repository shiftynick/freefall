//! End-to-end dry run inside the disposable Hyprland lab. Use a window-only
//! capture adapter, the real Rust session and Python brain, and fake input.
//! This is deliberately outside the shipping client.

#![cfg(target_os = "linux")]

mod omarchy;

use std::cell::Cell;
use std::env;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::fakes;
use freefall_client_core::privacy::{CapturePlan, CaptureScope, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{BrainEvent, DisplayInfo};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::geometry::Geometry;
use freefall_linux::pixels::{Canvas, JPEG_QUALITY};
use freefall_linux::proc::ProcProbe;
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
struct Window {
    pid: u32,
    monitor: u32,
    #[serde(rename = "stableId")]
    id: String,
    title: String,
    at: [i32; 2],
    size: [u32; 2],
    mapped: bool,
    visible: bool,
}

#[derive(Deserialize)]
struct Output {
    id: u32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
    transform: u32,
}

fn geometry(window: &Window) -> Geometry {
    let output = Command::new("hyprctl").args(["-j", "monitors"]).output().unwrap();
    assert!(output.status.success());
    let monitors: Vec<Output> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(monitors.len(), 2);
    let m = monitors.iter().find(|m| m.id == window.monitor).unwrap();
    assert_eq!(m.transform, 0);
    Geometry {
        display: DisplayInfo {
            id: m.id,
            origin: [m.x, m.y],
            width_pt: (m.width / m.scale).round(),
            height_pt: (m.height / m.scale).round(),
            scale: m.scale,
        },
        transform: m.transform,
        window: Some((
            window.id.clone(),
            WindowInfo {
                owner: TargetBinding {
                    pid: window.pid,
                    start_time: ProcProbe.start_time(window.pid).unwrap(),
                },
                rect: window.bounds(),
                on_screen: window.mapped && window.visible,
            },
        )),
    }
}

impl Window {
    fn bounds(&self) -> [f64; 4] {
        let [x, y] = self.at;
        let [w, h] = self.size;
        [x as f64, y as f64, w as f64, h as f64]
    }
}

fn check_center(var: &str, window: &Window, x: f64) {
    let before = geometry(window);
    let image = pixels(&window.id);
    let now = geometry(&fixture(var));
    let size = [image.width, image.height];
    let (mx, my) = before
        .to_global(Some(&now), size, size.map(|i| i64::from(i / 2)))
        .unwrap();
    assert!(
        (mx - x).abs() < 1.0 && (my - 225.0).abs() < 1.0,
        "wrong screen: {mx} {my}"
    );
}

fn clients() -> Vec<Window> {
    let out = Command::new("hyprctl").args(["-j", "clients"]).output().unwrap();
    assert!(out.status.success(), "hyprctl failed");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn fixture(var: &str) -> Window {
    let pid = env::var(var).unwrap().parse::<u32>().unwrap();
    let windows = clients();
    let mut found = windows.into_iter().filter(|w| w.pid == pid && w.mapped && w.visible);
    let window = found.next().unwrap_or_else(|| panic!("missing {var}"));
    assert!(found.next().is_none(), "ambiguous fixture {var}");
    assert!(!window.id.is_empty());
    window
}

// grim writes P6, dimensions, max value and tightly packed RGB bytes. Read
// the bytes in memory so we can check what is sent before JPEG compression.
fn pixels(id: &str) -> Canvas {
    let output = Command::new("grim")
        .args(["-T", id, "-t", "ppm", "-"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "grim: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut parts = output.stdout.splitn(4, |b| *b == b'\n');
    assert_eq!(parts.next().unwrap(), b"P6");
    let dims = std::str::from_utf8(parts.next().unwrap()).unwrap();
    let (w, h) = dims.split_once(' ').unwrap();
    let (width, height) = (w.parse::<u32>().unwrap(), h.parse::<u32>().unwrap());
    assert_eq!(parts.next().unwrap(), b"255");
    let rgb = parts.next().unwrap().to_vec();
    assert_eq!(rgb.len(), width as usize * height as usize * 3);
    Canvas { width, height, rgb }
}

const TARGET: [u8; 3] = [0xdd, 0x32, 0x55];
const OTHER: [u8; 3] = [0x11, 0x74, 0xe9];

fn check_color(image: &Canvas, expected: [u8; 3], forbidden: [u8; 3]) {
    let mut matched = 0;
    for pixel in image.rgb.chunks_exact(3) {
        assert_ne!(pixel, forbidden, "lookalike pixels in window capture");
        matched += usize::from(pixel == expected);
    }
    assert!(matched > image.rgb.len() / 6, "fixture color missing");
}

// Treat this one surface as a display so the core's Private crop padding
// clamps at the surface edges. Refuse any change in geometry or identity.
struct PrivateCapture {
    window: Window,
    target: TargetBinding,
    scale: f64,
    last_jpeg: Vec<u8>,
    changed: Rc<Cell<u32>>,
}

impl PrivateCapture {
    fn bound(&self) -> bool {
        ProcProbe.start_time(self.target.pid) == Some(self.target.start_time)
            && self.window.pid == self.target.pid
            && clients().contains(&self.window)
    }

    fn bounds(&self) -> [f64; 4] {
        self.window.bounds()
    }
}

impl Capture for PrivateCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        let [x, y, width_pt, height_pt] = self.bounds();
        vec![DisplayInfo {
            id: 1,
            width_pt,
            height_pt,
            scale: self.scale,
            origin: [x, y],
        }]
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == 1).then(|| self.bounds())
    }

    fn windows(&self) -> Vec<WindowInfo> {
        if !self.bound() {
            return Vec::new();
        }
        vec![WindowInfo {
            owner: self.target,
            rect: self.bounds(),
            on_screen: true,
        }]
    }

    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let bounds = self.bounds();
        if display != 1 || plan.region != bounds || plan.keep.as_deref() != Some(&[bounds]) || !self.bound() {
            return Err("missing or stale fixture selection".into());
        }
        let image = pixels(&self.window.id);
        if !self.bound() {
            return Err("fixture changed during capture".into());
        }
        check_color(&image, TARGET, OTHER);
        assert!((image.width as f64 - bounds[2] * self.scale).abs() <= 1.0);
        assert!((image.height as f64 - bounds[3] * self.scale).abs() <= 1.0);
        let jpeg = image.jpeg(JPEG_QUALITY)?;
        if !self.last_jpeg.is_empty() && self.last_jpeg != jpeg {
            self.changed.set(self.changed.get() + 1);
        }
        self.last_jpeg.clone_from(&jpeg);
        Ok(Frame {
            jpeg,
            width: image.width,
            height: image.height,
            owner: Some(self.target),
        })
    }
}

struct Brain(Child);

impl Drop for Brain {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn start_brain() -> (Brain, WsTransport) {
    std::fs::create_dir_all("/tmp/brain").unwrap();
    let mut brain = Brain(
        Command::new(env::var("FREEFALL_PYTHON").unwrap())
            .args([
                "/opt/fake_brain.py",
                "--provider",
                "fake:demo",
                "--data-dir",
                "/tmp/brain",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(brain.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .expect("brain startup failed")
        .parse::<u16>()
        .unwrap();
    let url = format!("ws://127.0.0.1:{port}/v1/session");
    (brain, WsTransport::connect(&url, Duration::from_secs(5)).unwrap())
}

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn private_window_dry_run() {
    omarchy::require_lab();
    let window = fixture("OFALL_TARGET_PID");
    let other = fixture("OFALL_OTHER_PID");
    assert_ne!(window.pid, other.pid);
    assert_ne!(window.id, other.id);
    assert_ne!(window.monitor, other.monitor);
    check_center("OFALL_OTHER_PID", &other, 150.0);
    check_center("OFALL_TARGET_PID", &window, 450.0);
    assert_eq!(window.title, other.title);
    assert_eq!(window.size, other.size);
    check_color(&pixels(&other.id), OTHER, TARGET);

    let target = TargetBinding {
        pid: window.pid,
        start_time: ProcProbe.start_time(window.pid).unwrap(),
    };
    let changed = Rc::new(Cell::new(0));
    let capture = PrivateCapture {
        window,
        target,
        scale: 4.0 / 3.0,
        last_jpeg: Vec::new(),
        changed: changed.clone(),
    };
    let [x, y, w, h] = capture.bounds();
    let (mut backends, recorder) = fakes::backends(Some(target));
    backends.capture = Box::new(capture);
    backends.probe = Box::new(ProcProbe);
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "Fixture".into(),
    };
    let (_brain, transport) = start_brain();
    let mut client = Client::new(cfg, transport, backends);
    client.start(Duration::from_secs(5)).unwrap();
    for _ in 0..12 {
        assert!(client.capture_once().unwrap(), "missing private frame");
        sleep(Duration::from_millis(100));
    }
    assert!(changed.get() >= 3, "capture stopped updating");
    client.send_text("show me a dry run").unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "task timed out: {:?}", client.log);
        if let Some(BrainEvent::TaskUpdated(t)) = client.pump(Duration::from_millis(100)).unwrap() {
            assert_ne!(t.state, "stopped", "{:?}", client.log);
            if t.state == "done" {
                break;
            }
        }
    }
    assert!(client.results.iter().all(|r| r.ok), "{:?}", client.results);
    assert!(recorder.posted.borrow().is_empty() && recorder.acted.borrow().is_empty());

    // The scripted demo centers its click for these small frames. The planned
    // click must land within one logical point of the fixture's global center.
    let click = client
        .results
        .iter()
        .filter_map(|r| r.observed.as_ref())
        .find(|o| o["planned"].to_string().contains("mouse_down"))
        .unwrap_or_else(|| panic!("no planned click: {:?}", client.results));
    assert_eq!(click["via"], "dry-run");
    let movement = click["planned"][0]
        .as_str()
        .unwrap()
        .strip_prefix("mouse_move ")
        .unwrap()
        .to_owned();
    let (px, py) = movement.split_once(' ').unwrap();
    assert!((px.parse::<f64>().unwrap() - x - w / 2.0).abs() < 1.0);
    assert!((py.parse::<f64>().unwrap() - y - h / 2.0).abs() < 1.0);

    std::fs::write("/tmp/close-target", b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ProcProbe.start_time(target.pid).is_some() {
        assert!(Instant::now() < deadline, "target still running");
        sleep(Duration::from_millis(25));
    }
    assert!(clients().iter().any(|w| w.id == other.id && w.visible));
    assert!(!client.capture_once().unwrap(), "captured after target exit");
    eprintln!(
        "12 frames, {} changes, dry-run click at {movement}, zero input, capture refused after target exit",
        changed.get()
    );
}
