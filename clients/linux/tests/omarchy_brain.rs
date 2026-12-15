//! End-to-end dry run through the actual Wayland client inside the lab.
//! Only the picker decision and model are scripted.

#![cfg(all(target_os = "linux", feature = "pipewire"))]

mod omarchy;

use std::cell::Cell;
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Capture, Frame};
use freefall_client_core::privacy::{CapturePlan, CaptureScope, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{BrainEvent, DisplayInfo, Mode};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};
use freefall_linux::geometry::Geometry;
use freefall_linux::pixels;
use freefall_linux::portal_dbus::Portal;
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

const TARGET: [u8; 3] = [0xdd, 0x32, 0x55];
const OTHER: [u8; 3] = [0x11, 0x74, 0xe9];

fn check_color(rgb: &[u8], expected: [u8; 3], forbidden: [u8; 3]) {
    // Allow for JPEG quantization around the flat background colors.
    let mut matched = 0;
    for pixel in rgb.chunks_exact(3) {
        let near = |color: [u8; 3]| pixel.iter().zip(color).all(|(a, b)| a.abs_diff(b) < 12);
        assert!(!near(forbidden), "lookalike pixels in window capture");
        matched += usize::from(near(expected));
    }
    assert!(matched > rgb.len() / 6, "fixture color missing");
}

// Inspect the exact JPEG before the client sends it. This wrapper neither
// selects nor captures a window. Those are the shipping portal backend's jobs.
struct CheckedCapture {
    inner: Box<dyn Capture>,
    window: Window,
    target: TargetBinding,
    last_jpeg: Vec<u8>,
    changed: Rc<Cell<u32>>,
}

impl Capture for CheckedCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }

    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }

    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let frame = self.inner.grab(display, plan)?;
        assert_eq!(frame.owner, Some(self.target));
        assert_eq!(fixture("OFALL_TARGET_PID"), self.window);
        for (actual, logical) in [frame.width, frame.height].into_iter().zip(self.window.size) {
            assert!((actual as f64 - logical as f64 * 4.0 / 3.0).abs() <= 1.0);
        }
        // Use the brain's pinned Pillow decoder for this test only.
        let mut check = Command::new(env::var("FREEFALL_PYTHON").unwrap())
            .args(["-c", "import sys; from PIL import Image; sys.stdout.buffer.write(Image.open(sys.stdin.buffer).convert('RGB').tobytes())"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        check.stdin.take().unwrap().write_all(&frame.jpeg).unwrap();
        let decoded = check.wait_with_output().unwrap();
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), frame.width as usize * frame.height as usize * 3);
        check_color(&decoded.stdout, TARGET, OTHER);
        if self.last_jpeg.is_empty() && env::var("OFALL_VISION").as_deref() == Ok("1") {
            std::fs::write("/tmp/model-b.jpg", &frame.jpeg).unwrap();
        }
        if !self.last_jpeg.is_empty() && self.last_jpeg != frame.jpeg {
            self.changed.set(self.changed.get() + 1);
        }
        self.last_jpeg.clone_from(&frame.jpeg);
        Ok(frame)
    }
}

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn portal_lifecycle() {
    omarchy::require_lab();
    let cancelled = Portal::connect().unwrap().start(true, false).err().unwrap();
    assert!(cancelled.contains("cancelled"), "{cancelled}");
    assert_eq!(std::fs::read_to_string("/tmp/picker-calls").unwrap(), "called\n");
    // Stream the blue lookalike first. The next test must switch to the
    // pink target without ever receiving pixels from this closed stream.
    let window = fixture("OFALL_OTHER_PID");
    let snapshot = geometry(&window);
    std::fs::write("/tmp/share-window", &window.id).unwrap();
    let mut session = Portal::connect().unwrap().start(true, false).unwrap();
    let source = session.open_frames().unwrap();
    assert!(session.open_frames().is_err());
    let frame = source.latest().unwrap();
    let rgb = pixels::to_rgb(&frame.data, frame.width, frame.height, frame.stride, frame.format).unwrap();
    check_color(&rgb, OTHER, TARGET);
    if env::var("OFALL_VISION").as_deref() == Ok("1") {
        let image = pixels::Canvas {
            width: frame.width,
            height: frame.height,
            rgb,
        };
        std::fs::write("/tmp/model-a.jpg", image.jpeg(pixels::JPEG_QUALITY).unwrap()).unwrap();
    }
    let now = geometry(&fixture("OFALL_OTHER_PID"));
    let size = [frame.width, frame.height];
    let (x, y) = snapshot
        .to_global(Some(&now), size, size.map(|i| i64::from(i / 2)))
        .unwrap();
    assert!((x - 150.0).abs() < 1.0 && (y - 225.0).abs() < 1.0);
    eprintln!("Private portal stream {:?}", session.stream);
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(3);
    while source.size().is_some() {
        assert!(Instant::now() < deadline, "stale frame after portal close");
        sleep(Duration::from_millis(10));
    }
    sleep(Duration::from_millis(100));
    assert!(source.latest().is_none());
    assert_eq!(fixture("OFALL_OTHER_PID"), window, "fixture closed instead of stream");
    std::fs::remove_file("/tmp/share-window").unwrap();
    eprintln!("One picker on cancellation, no cached frame after portal close");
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
    assert_eq!(window.title, other.title);
    assert_eq!(window.size, other.size);

    let target = TargetBinding {
        pid: window.pid,
        start_time: ProcProbe.start_time(window.pid).unwrap(),
    };
    std::fs::write("/tmp/share-window", &window.id).unwrap();
    let selected = format!("pid:{}", target.pid);
    let real = freefall_linux::real_backends(Mode::DryRun, Some(&selected)).unwrap();
    assert_eq!(real.target, Some(target));
    // No GlobalShortcuts implementation is enabled in this session.
    assert!(freefall_linux::require_monitor(Mode::Background, real.monitor).is_err());
    let changed = Rc::new(Cell::new(0));
    let mut backends = real.backends;
    let [x, y, w, h] = backends.capture.display_bounds(1).unwrap();
    // Even with a live stream, a mismatched display, stale geometry or a
    // partial keep mask cannot authorize the full frame.
    let mut stale = CapturePlan {
        region: [x, y, w, h],
        keep: Some(vec![[x, y, w, h]]),
        windows: Some(1),
    };
    assert!(backends.capture.grab(2, &stale).is_err());
    stale.region[2] -= 1.0;
    assert!(backends.capture.grab(1, &stale).is_err());
    stale.region[2] = w;
    stale.keep = Some(vec![[x, y, w / 2.0, h]]);
    assert!(backends.capture.grab(1, &stale).is_err());
    let snapshot = geometry(&window);
    backends.capture = Box::new(CheckedCapture {
        inner: backends.capture,
        window,
        target,
        last_jpeg: Vec::new(),
        changed: changed.clone(),
    });
    let mut cfg = ClientConfig::new(freefall_linux::CLIENT_NAME);
    cfg.mode = Mode::DryRun;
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
    assert!(client.results.iter().all(|r| matches!(
        r.observed.as_ref().and_then(|o| o["via"].as_str()),
        Some("dry-run" | "noop")
    )));

    // Portal windows have their own origin. Project the planned stream point
    // into the original compositor snapshot, checking it has not changed.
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
    let point = [
        (px.parse::<f64>().unwrap() - x).floor() as i64,
        (py.parse::<f64>().unwrap() - y).floor() as i64,
    ];
    let now = geometry(&fixture("OFALL_TARGET_PID"));
    let (mx, my) = snapshot.to_global(Some(&now), [w as u32, h as u32], point).unwrap();
    assert!((mx - 450.0).abs() < 1.0 && (my - 225.0).abs() < 1.0);
    std::fs::remove_file("/tmp/share-window").unwrap();

    std::fs::write("/tmp/close-target", b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ProcProbe.start_time(target.pid).is_some() {
        assert!(Instant::now() < deadline, "target still running");
        sleep(Duration::from_millis(25));
    }
    assert!(clients().iter().any(|w| w.id == other.id && w.visible));
    assert!(!client.capture_once().unwrap(), "captured after target exit");
    eprintln!(
        "12 portal frames, {} changes, dry-run click at {mx:.1} {my:.1}, capture refused after target exit",
        changed.get()
    );
}
