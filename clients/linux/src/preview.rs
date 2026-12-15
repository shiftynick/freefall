//! Private preview worker for the optional Qt panel. One process owns one
//! portal session. Pausing destroys it. A fresh share needs a new picker.
//! The panel cannot request a monitor, a remote URL or an acting mode.

use std::io::{self, BufRead, Read, Write};
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Backends, Capture};
use freefall_client_core::privacy::{CaptureScope, ProcessProbe, TargetBinding, plan_capture};
use freefall_client_core::protocol::{BrainEvent, Mode};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};

use crate::portal_dbus::{Portal, PortalCapture};
use crate::proc::ProcProbe;

const MAX_AGE: Duration = Duration::from_secs(300);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn selection(args: &[String]) -> Result<(TargetBinding, u16), String> {
    let [pid, ticks, port] = args else {
        return Err("the preview needs a PID, process start time and local port".into());
    };
    let target = TargetBinding {
        pid: pid.parse().map_err(|_| "invalid PID")?,
        start_time: ticks.parse().map_err(|_| "invalid process start time")?,
    };
    let port = port.parse().map_err(|_| "invalid port")?;
    if target.pid == 0 || target.start_time == 0 || port == 0 {
        return Err("invalid preview selection".into());
    }
    Ok((target, port))
}

fn request_picker(reader: &mut impl BufRead) -> Result<(), String> {
    let mut line = String::new();
    reader.take(7).read_line(&mut line).map_err(|e| e.to_string())?;
    if line != "pick\n" {
        return Err("preview cancelled before sharing".into());
    }
    Ok(())
}

/// Stop on parent loss even while a portal dialog or transport call blocks.
/// This worker never posts input. Exiting closes both the portal connection
/// and the brain socket, without relying on the UI event loop for cleanup.
fn panel_commands() -> Result<mpsc::Receiver<String>, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("freefall-panel".into())
        .spawn(move || {
            let mut reader = io::stdin().lock();
            loop {
                let mut line = String::new();
                if reader.by_ref().take(4096).read_line(&mut line).is_err() || !line.ends_with('\n') {
                    break;
                }
                if tx.try_send(line).is_err() {
                    break;
                }
            }
            std::process::exit(0);
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let (target, port) = selection(args)?;
    if !cfg!(feature = "pipewire") || std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
        return Err("window preview needs Wayland and a PipeWire-enabled client".into());
    }
    request_picker(&mut io::stdin().lock())?;
    let inbox = panel_commands()?;
    if ProcProbe.start_time(target.pid) != Some(target.start_time) {
        return Err("the selected app exited or restarted".into());
    }
    // Only request a single window. The standard CLI also requests a
    // shortcut and enables AT-SPI, whose tree can span multiple windows.
    let mut session = Portal::connect()?.start(true, false)?;
    let frames = session.open_frames()?;
    let mut capture = PortalCapture::new(Rc::new(session), frames, Some(target));
    if ProcProbe.start_time(target.pid) != Some(target.start_time) {
        return Err("the selected app changed while choosing a window".into());
    }
    let mut cfg = ClientConfig::new(crate::CLIENT_NAME);
    cfg.mode = Mode::DryRun;
    cfg.scope = CaptureScope::Private {
        display: 1,
        name: "Shared window".into(),
        binding: target,
    };
    // A portal does not attest to the selected window's owner. Show its
    // actual pixels locally before connecting to the brain. The still stays
    // inside the two processes and is never used as a model frame.
    {
        let bounds = capture.display_bounds(1).ok_or("no preview display")?;
        let plan = plan_capture(&cfg.scope, bounds, &capture.windows()).map_err(|_| "no preview window")?;
        let frame = capture.grab(1, &plan)?;
        if frame.owner != Some(target) || frame.jpeg.len() > 8 * 1024 * 1024 {
            return Err("invalid window preview".into());
        }
        let mut pipe = io::stdout().lock();
        writeln!(pipe, "preview {}", frame.jpeg.len())
            .and_then(|_| pipe.write_all(&frame.jpeg))
            .and_then(|_| pipe.flush())
            .map_err(|e| e.to_string())?;
    }
    if inbox.recv_timeout(Duration::from_secs(60)).as_deref() != Ok("share\n")
        || ProcProbe.start_time(target.pid) != Some(target.start_time)
        || capture.windows().is_empty()
    {
        return Err("preview cancelled or expired".into());
    }
    let url = format!("ws://127.0.0.1:{port}/v1/session");
    let transport = WsTransport::connect(&url, IO_TIMEOUT)?;
    let backends = Backends {
        capture: Box::new(capture),
        ax: Box::new(crate::linux::NoAccessibility),
        input: Box::new(crate::input::ElementsOnly),
        probe: Box::new(ProcProbe),
    };
    let mut client = Client::new(cfg, transport, backends);
    client.start(IO_TIMEOUT)?;
    let started = Instant::now();
    let mut next = started;
    let mut frames = 0;
    let mut pending = false;
    while started.elapsed() < MAX_AGE {
        if client.stopped() {
            break;
        }
        if Instant::now() >= next {
            if !client.capture_once()? {
                return Err("window unavailable".into());
            }
            frames += 1;
            println!("frame {frames}");
            next = Instant::now() + Duration::from_secs(1);
        }
        match inbox.try_recv() {
            Ok(line) if !pending => {
                let text = line
                    .strip_prefix("ask ")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("invalid panel request")?;
                client.send_text(text)?;
                pending = true;
            }
            Ok(_) => return Err("a preview task is already running".into()),
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }
        match client.pump(Duration::from_millis(50))? {
            Some(BrainEvent::Say(s)) => println!("reply {}", s.text.replace(['\r', '\n'], " ")),
            Some(BrainEvent::TaskUpdated(t)) if matches!(t.state.as_str(), "done" | "stopped") => {
                pending = false;
                println!("task {}", t.state);
            }
            Some(BrainEvent::Error(_)) => return Err("the brain reported an error".into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_explicit_picker_request() {
        for input in ["", "yes\n", "share\n", "pick all\n", "ask test\n", "stop\n"] {
            assert!(request_picker(&mut input.as_bytes()).is_err());
        }
        let mut bytes = "pick\nshare\n".as_bytes();
        request_picker(&mut bytes).unwrap();
        assert_eq!(bytes, b"share\n");
    }

    #[test]
    fn only_a_bound_process_and_local_port_are_accepted() {
        let parse = |s: &str| selection(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert_eq!(
            parse("123 456 8765").unwrap(),
            (
                TargetBinding {
                    pid: 123,
                    start_time: 456
                },
                8765
            )
        );
        for args in [
            "",
            "0 4 8765",
            "2 0 8765",
            "2 4 0",
            "2 4 65536",
            "2 4 remote:80",
            "2 4 8765 --mode drive",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
    }
}
