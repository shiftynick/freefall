//! Wayland backends over xdg-desktop-portal (Linux only): ScreenCast capture
//! (frames from PipeWire), RemoteDesktop input for drive mode, and the
//! GlobalShortcuts stop shortcut.
//!
//! ScreenCast is tested inside the disposable Omarchy lab. Needs a
//! portal backend (GNOME, KDE, wlroots, Hyprland) and, for frames, the
//! `pipewire` feature.

use std::collections::HashMap;
use std::ops::ControlFlow::{self, Break, Continue};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use freefall_client_core::backend::{Capture, Frame, Input};
use freefall_client_core::plan::{Held, PlannedEvent};
use freefall_client_core::privacy::{CapturePlan, ProcessProbe, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{DisplayInfo, Mode};
use freefall_client_core::safety::Decision;
use zbus::blocking::Connection;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedObjectPath, OwnedValue, Value};

use crate::input::{self, Op};
use crate::keysyms;
use crate::monitor;
use crate::pixels::{self, Canvas, PixelFormat};
use crate::portal::{self, DESTINATION, OBJECT, Stream};

fn e<E: std::fmt::Display>(err: E) -> String {
    format!("portal: {err}")
}

type Options<'a> = HashMap<&'a str, Value<'a>>;

/// One portal session on the session bus (closed when dropped).
pub struct Portal {
    conn: Connection,
    tokens: u32,
}

/// A portal method call itself (not the user's answer) must not hang.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a Response may take: the user may be looking at a picker.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

impl Portal {
    pub fn connect() -> Result<Portal, String> {
        let conn = zbus::blocking::connection::Builder::session()
            .map_err(e)?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .map_err(e)?;
        Ok(Portal { conn, tokens: 0 })
    }

    fn token(&mut self) -> String {
        self.tokens += 1;
        format!("freefall_{}_{}", std::process::id(), self.tokens)
    }

    /// Call a portal method that answers through a Request object, and wait
    /// for its Response (the user may be looking at a dialog).
    fn request<B>(
        &self,
        iface: &str,
        method: &str,
        token: &str,
        body: &B,
    ) -> Result<HashMap<String, OwnedValue>, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let unique = self
            .conn
            .unique_name()
            .ok_or("no unique name on the session bus")?
            .to_string();
        let path = portal::request_path(&unique, token);
        let proxy = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&self.conn)
            .destination(DESTINATION)
            .map_err(e)?
            .path(path)
            .map_err(e)?
            .interface("org.freedesktop.portal.Request")
            .map_err(e)?
            .cache_properties(CacheProperties::No)
            .build()
            .map_err(e)?;
        // Subscribe before the call so the Response can not be missed; wait
        // for it on a helper thread so a portal that never answers times out.
        let mut responses = proxy.receive_signal("Response").map_err(e)?;
        let (answer, answered) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("freefall-portal-response".into())
            .spawn(move || {
                let _ = answer.send(responses.next());
            })
            .map_err(|err| format!("portal thread: {err}"))?;
        // The signal iterator owns a connection reference. On error, close
        // this dedicated bus connection to wake the waiter and release the
        // portal request, even when the picker has not answered.
        if let Err(err) = self
            .conn
            .call_method(Some(DESTINATION), OBJECT, Some(iface), method, body)
        {
            let _ = self.conn.clone().close();
            return Err(e(err));
        }
        let msg = match answered.recv_timeout(RESPONSE_TIMEOUT) {
            Ok(Some(msg)) => msg,
            Ok(None) => return Err("the portal went away".into()),
            Err(_) => {
                let _ = self.conn.clone().close();
                return Err(format!(
                    "the portal did not answer {method} within {} s",
                    RESPONSE_TIMEOUT.as_secs()
                ));
            }
        };
        let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(e)?;
        portal::response(code)?;
        Ok(results)
    }

    fn session_handle(results: &HashMap<String, OwnedValue>) -> Result<OwnedObjectPath, String> {
        let v = results.get("session_handle").ok_or("no session handle")?;
        let s: String = match &**v {
            Value::Str(s) => s.to_string(),
            Value::ObjectPath(p) => p.to_string(),
            _ => return Err("bad session handle".into()),
        };
        OwnedObjectPath::try_from(s).map_err(e)
    }

    fn create_session(&mut self, iface: &str) -> Result<OwnedObjectPath, String> {
        let token = self.token();
        let session_token = self.token();
        let mut o = Options::new();
        o.insert("handle_token", Value::from(token.as_str()));
        o.insert("session_handle_token", Value::from(session_token.as_str()));
        let r = self.request(iface, "CreateSession", &token, &(o,))?;
        Self::session_handle(&r)
    }

    /// Start a screencast (and, for drive mode, remote input in the same
    /// session). Shows the compositor's picker.
    pub fn start(mut self, private: bool, remote: bool) -> Result<PortalSession, String> {
        const SC: &str = "org.freedesktop.portal.ScreenCast";
        const RD: &str = "org.freedesktop.portal.RemoteDesktop";
        let session = self.create_session(if remote { RD } else { SC })?;
        let handle = ObjectPath::from(&session);
        if remote {
            let token = self.token();
            let mut o = Options::new();
            o.insert("handle_token", Value::from(token.as_str()));
            o.insert("types", Value::from(portal::DEVICE_KEYBOARD | portal::DEVICE_POINTER));
            self.request(RD, "SelectDevices", &token, &(&handle, o))?;
        }
        let token = self.token();
        let mut o = Options::new();
        o.insert("handle_token", Value::from(token.as_str()));
        o.insert("types", Value::from(portal::source_type(private)));
        o.insert("multiple", Value::from(false));
        // SelectSources is single-use. A cancellation must end this session,
        // never cause a second picker or mask the actual refusal.
        let screencast = zbus::blocking::Proxy::new(&self.conn, DESTINATION, OBJECT, SC).map_err(e)?;
        if let Ok(modes) = screencast.get_property::<u32>("AvailableCursorModes")
            && modes & portal::CURSOR_EMBEDDED != 0
        {
            o.insert("cursor_mode", Value::from(portal::CURSOR_EMBEDDED));
        }
        self.request(SC, "SelectSources", &token, &(&handle, o))?;
        let token = self.token();
        let mut o = Options::new();
        o.insert("handle_token", Value::from(token.as_str()));
        let results = self.request(if remote { RD } else { SC }, "Start", &token, &(&handle, "", o))?;
        let stream = parse_stream(results.get("streams").ok_or("the portal started no stream")?, private)?;
        let fd: OwnedFd = self
            .conn
            .call_method(
                Some(DESTINATION),
                OBJECT,
                Some(SC),
                "OpenPipeWireRemote",
                &(&handle, Options::new()),
            )
            .map_err(e)?
            .body()
            .deserialize()
            .map_err(e)?;
        Ok(PortalSession {
            conn: self.conn,
            handle: session,
            stream,
            fd: Some(fd),
        })
    }
}

/// Multiple sources were explicitly disabled. Never pick the first of
/// several or silently downgrade a malformed serial to a reusable node ID.
fn parse_stream(v: &Value, private: bool) -> Result<Stream, String> {
    let v = if let Value::Value(inner) = v { &**inner } else { v };
    let Value::Array(items) = v else {
        return Err("invalid portal streams".into());
    };
    if items.len() != 1 {
        return Err("the portal must start exactly one stream".into());
    }
    let Value::Structure(s) = &items.inner()[0] else {
        return Err("invalid portal stream".into());
    };
    let [Value::U32(node), Value::Dict(props)] = s.fields() else {
        return Err("invalid portal stream fields".into());
    };
    let mut stream = Stream {
        node: *node,
        ..Default::default()
    };
    for (k, v) in props.iter() {
        let Value::Str(k) = k else {
            return Err("invalid portal property name".into());
        };
        let v = if let Value::Value(inner) = v { &**inner } else { v };
        match (k.as_str(), v) {
            ("position" | "size", Value::Structure(pair)) => {
                let [Value::I32(a), Value::I32(b)] = pair.fields() else {
                    return Err("invalid portal dimensions".into());
                };
                if k.as_str() == "position" {
                    stream.position = Some([*a, *b]);
                } else if *a > 0 && *b > 0 {
                    stream.size = Some([*a, *b]);
                } else {
                    return Err("invalid portal size".into());
                }
            }
            ("source_type", Value::U32(t)) => stream.source_type = Some(*t),
            ("pipewire-serial", Value::U64(serial)) if *serial != 0 && *serial != u64::MAX => {
                stream.serial = Some(*serial)
            }
            ("position" | "size" | "source_type" | "pipewire-serial", _) => {
                return Err(format!("invalid portal property {k}"));
            }
            _ => {}
        }
    }
    if private && stream.source_type != Some(portal::SOURCE_WINDOW) {
        return Err("Private mode requires a confirmed window stream".into());
    }
    Ok(stream)
}

/// BindShortcuts results: `shortcuts` is `a(sa{sv})`; each id with its
/// `trigger_description` (empty when the compositor gives none).
fn parse_shortcuts(v: &Value) -> Vec<(String, String)> {
    let v = if let Value::Value(inner) = v { &**inner } else { v };
    let Value::Array(items) = v else { return Vec::new() };
    let mut out = Vec::new();
    for item in items.iter() {
        let item = if let Value::Value(inner) = item { &**inner } else { item };
        let Value::Structure(s) = item else { continue };
        let (Some(Value::Str(id)), Some(Value::Dict(props))) = (s.fields().first(), s.fields().get(1)) else {
            continue;
        };
        let mut trigger = String::new();
        for (k, val) in props.iter() {
            let val = if let Value::Value(inner) = val { &**inner } else { val };
            if let (Value::Str(k), Value::Str(t)) = (k, val)
                && k.as_str() == "trigger_description"
            {
                trigger = t.to_string();
            }
        }
        out.push((id.to_string(), trigger));
    }
    out
}

/// A started screencast (and remote desktop) session.
pub struct PortalSession {
    conn: Connection,
    handle: OwnedObjectPath,
    pub stream: Stream,
    /// The PipeWire remote; taken by the frame source.
    pub fd: Option<OwnedFd>,
}

impl PortalSession {
    /// Consume the portal's restricted remote once, for this session's stream.
    #[cfg(feature = "pipewire")]
    pub fn open_frames(&mut self) -> Result<Box<dyn FrameSource>, String> {
        let fd = self.fd.take().ok_or("no PipeWire remote")?;
        Ok(Box::new(crate::pw::PipeWireFrames::start_with_serial(
            fd,
            self.stream.node,
            self.stream.serial,
        )?))
    }

    #[cfg(not(feature = "pipewire"))]
    pub fn open_frames(&mut self) -> Result<Box<dyn FrameSource>, String> {
        Err("this build has no PipeWire support (Wayland capture); rebuild with --features pipewire".into())
    }

    fn notify<B>(&self, method: &str, body: &B) -> Result<(), String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.conn
            .call_method(
                Some(DESTINATION),
                OBJECT,
                Some("org.freedesktop.portal.RemoteDesktop"),
                method,
                body,
            )
            .map(|_| ())
            .map_err(e)
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        let _ = self.conn.call_method(
            Some(DESTINATION),
            &self.handle,
            Some("org.freedesktop.portal.Session"),
            "Close",
            &(),
        );
    }
}

// ------------------------------------------------------------------ frames

/// The newest frame PipeWire delivered.
#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

pub trait FrameSource {
    fn latest(&self) -> Option<RawFrame>;

    fn size(&self) -> Option<[u32; 2]> {
        self.latest().map(|f| [f.width, f.height])
    }
}

/// Capture over a portal stream.
pub struct PortalCapture {
    session: Rc<PortalSession>,
    frames: Box<dyn FrameSource>,
    /// Private mode: the app instance the user picked the window for.
    target: Option<TargetBinding>,
}

impl PortalCapture {
    pub fn new(session: Rc<PortalSession>, frames: Box<dyn FrameSource>, target: Option<TargetBinding>) -> Self {
        PortalCapture {
            session,
            frames,
            target,
        }
    }

    fn bounds(&self, size: Option<[u32; 2]>) -> Option<[f64; 4]> {
        let b = self.session.stream.bounds(size)?;
        // A window stream is its own display: origin at 0,0.
        Some(if self.target.is_some() {
            [0.0, 0.0, b[2], b[3]]
        } else {
            b
        })
    }
}

impl Capture for PortalCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        let size = self.frames.size();
        let Some(b) = self.bounds(size) else { return Vec::new() };
        let scale = size.map(|f| f[0] as f64 / b[2]).unwrap_or(1.0);
        vec![DisplayInfo {
            id: 1,
            width_pt: b[2],
            height_pt: b[3],
            scale,
            origin: [b[0], b[1]],
        }]
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        (display == 1).then(|| self.bounds(self.frames.size())).flatten()
    }

    fn windows(&self) -> Vec<WindowInfo> {
        match self.target {
            Some(t) if crate::proc::ProcProbe.start_time(t.pid) == Some(t.start_time) => {
                portal::private_window(&self.session.stream, t, self.frames.size())
            }
            _ => Vec::new(),
        }
    }

    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.frames.latest().ok_or("no live frame from the compositor")?;
        let bounds = self.bounds(Some([f.width, f.height])).ok_or("unknown stream size")?;
        // A portal stream is exactly one complete display or one complete
        // window. A stale or narrower plan must never expose the whole buffer.
        if display != 1 || plan.region != bounds {
            return Err("portal display or geometry changed".into());
        }
        let owner = match (plan.keep.as_deref(), self.target) {
            (None, None) => None,
            (Some([rect]), Some(t))
                if *rect == bounds
                    && self.session.stream.source_type == Some(portal::SOURCE_WINDOW)
                    && crate::proc::ProcProbe.start_time(t.pid) == Some(t.start_time) =>
            {
                Some(t)
            }
            _ => return Err("private capture plan does not match the live portal window".into()),
        };
        let canvas = Canvas {
            width: f.width,
            height: f.height,
            rgb: pixels::to_rgb(&f.data, f.width, f.height, f.stride, f.format)?,
        }
        .fit_width(pixels::MAX_FRAME_WIDTH);
        Ok(Frame {
            jpeg: canvas.jpeg(pixels::JPEG_QUALITY)?,
            width: canvas.width,
            height: canvas.height,
            owner,
        })
    }
}

// ------------------------------------------------------------------ drive-mode input

/// The portal accepts one operation per D-Bus call. A single command can
/// therefore fail halfway through a chord, a drag, or a Unicode character.
pub struct RemoteInput {
    notify: Box<dyn FnMut(Op) -> Result<(), String>>,
    held: Held,
    // A partially emitted character needs its exact keysym for cleanup. Its
    // value must never appear in the held key names, logs, or NACK.
    typing: Option<u32>,
    needs_release: bool,
}

impl RemoteInput {
    /// The user allowed this RemoteDesktop session in the compositor's dialog.
    pub fn new(session: Rc<PortalSession>) -> Self {
        Self::with_sink(move |op| {
            let s = &session;
            let handle = ObjectPath::from(&s.handle);
            let origin = s.stream.position.unwrap_or([0, 0]);
            match op {
                Op::Motion { x, y } => s.notify(
                    "NotifyPointerMotionAbsolute",
                    &(
                        &handle,
                        Options::new(),
                        s.stream.node,
                        x - origin[0] as f64,
                        y - origin[1] as f64,
                    ),
                ),
                Op::Button { button, press } => s.notify(
                    "NotifyPointerButton",
                    &(&handle, Options::new(), keysyms::evdev_button(button), press as u32),
                ),
                Op::Scroll { x_button, count } => {
                    let axis: u32 = if x_button >= 6 { 1 } else { 0 };
                    let steps = if x_button == 4 || x_button == 6 {
                        -(count as i32)
                    } else {
                        count as i32
                    };
                    s.notify("NotifyPointerAxisDiscrete", &(&handle, Options::new(), axis, steps))
                }
                Op::Key { keysym, press } => s.notify(
                    "NotifyKeyboardKeysym",
                    &(&handle, Options::new(), keysym as i32, press as u32),
                ),
                Op::Sleep { ms } => {
                    std::thread::sleep(Duration::from_millis(ms));
                    Ok(())
                }
            }
        })
    }

    /// Substitute only delivery in the isolated input tests. The same mode
    /// gate, accounting and recovery still run for every notification.
    pub fn with_sink(notify: impl FnMut(Op) -> Result<(), String> + 'static) -> Self {
        Self {
            notify: Box::new(notify),
            held: Held::default(),
            typing: None,
            needs_release: false,
        }
    }

    fn deliver(&mut self, op: Op, event: &PlannedEvent) -> Result<(), String> {
        // An error (particularly a timeout) does not prove the compositor
        // missed a press. Arm compensation *before* sending any down, and
        // forget it only after the corresponding up is acknowledged.
        match op {
            Op::Key { keysym, press } => {
                // "ctrl" and "control", for instance, refer to the same key.
                let held = self
                    .held
                    .keys()
                    .iter()
                    .find(|k| keysyms::keysym(k) == Ok(keysym))
                    .cloned();
                if press && held.is_none() {
                    if matches!(event, PlannedEvent::Unicode { .. }) {
                        self.typing = Some(keysym);
                    } else {
                        self.held.apply(event);
                    }
                }
                (self.notify)(op)?;
                if !press {
                    if let Some(key) = held {
                        self.held.apply(&PlannedEvent::KeyUp { key });
                    }
                    if self.typing == Some(keysym) {
                        self.typing = None;
                    }
                }
            }
            Op::Button { press: true, .. } => {
                self.held.apply(event);
                (self.notify)(op)?;
            }
            _ => {
                (self.notify)(op)?;
                self.held.apply(event);
            }
        }
        Ok(())
    }

    fn send(
        &mut self,
        events: &[PlannedEvent],
        poll: &mut dyn FnMut() -> Decision,
    ) -> Result<ControlFlow<Decision>, String> {
        // Validate the entire chord before delivering its first key.
        let batches = events
            .iter()
            .map(|e| input::ops(std::slice::from_ref(e)))
            .collect::<Result<Vec<_>, _>>()?;
        // The session already polled before this command. One Unicode
        // event can contain thousands of separate down/up notifications.
        let mut posted = false;
        for (event, ops) in events.iter().zip(batches) {
            for op in ops {
                if posted {
                    let decision = poll();
                    if decision != Decision::Ignore {
                        self.needs_release = self.typing.is_some() || !self.held.is_empty();
                        return Ok(Break(decision));
                    }
                }
                self.deliver(op, event)?;
                posted = true;
            }
        }
        Ok(Continue(()))
    }

    fn release(&mut self, back: bool) -> Result<Vec<String>, String> {
        let names = self.held();
        let mut failure = None;
        if let Some(keysym) = self.typing {
            match (self.notify)(Op::Key { keysym, press: false }) {
                Ok(()) => self.typing = None,
                Err(e) => failure = Some(e),
            }
        }
        let events = if back {
            self.held.let_go_events()
        } else {
            self.held.release_events()
        };
        for e in events {
            // One failed release must not strand the remaining holds.
            if let Err(err) = self.send(&[e], &mut || Decision::Ignore) {
                failure.get_or_insert(err);
            }
        }
        self.needs_release = self.typing.is_some() || !self.held.is_empty();
        match failure {
            Some(err) => Err(err),
            None => Ok(names),
        }
    }
}

impl Input for RemoteInput {
    fn name(&self) -> &'static str {
        "portal-remote-desktop"
    }

    fn post(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
    ) -> Result<&'static str, String> {
        match self.post_interruptible(events, mode, target, &mut || Decision::Ignore)? {
            Continue(via) => Ok(via),
            Break(_) => unreachable!("no monitor"),
        }
    }

    fn post_interruptible(
        &mut self,
        events: &[PlannedEvent],
        mode: Mode,
        target: Option<TargetBinding>,
        poll: &mut dyn FnMut() -> Decision,
    ) -> Result<ControlFlow<Decision, &'static str>, String> {
        if mode != Mode::Drive {
            return input::ElementsOnly.post(events, mode, target).map(Continue);
        }
        if self.needs_release {
            return Err("portal input still awaiting release".into());
        }
        match self.send(events, poll) {
            Ok(result) => Ok(result.map_continue(|()| "hid-events")),
            Err(err) => {
                if let Err(cleanup) = self.let_go() {
                    return Err(format!("{err} (release failed: {cleanup})"));
                }
                Err(err)
            }
        }
    }

    fn held(&self) -> Vec<String> {
        let mut names = self.held.names();
        if self.typing.is_some() {
            names.push("text".into());
        }
        names
    }

    fn release_all(&mut self) -> Result<Vec<String>, String> {
        self.release(false)
    }

    fn let_go(&mut self) -> Result<Vec<String>, String> {
        self.release(true)
    }
}

impl Drop for RemoteInput {
    fn drop(&mut self) {
        let _ = self.let_go();
    }
}

// ------------------------------------------------------------------ stop shortcut

/// Bind the stop shortcut through the GlobalShortcuts portal and report its
/// activations from a thread. Fails when the portal backend lacks it.
pub fn start_shortcut_monitor(tx: Sender<monitor::Signal>) -> Result<(), String> {
    const GS: &str = "org.freedesktop.portal.GlobalShortcuts";
    let mut p = Portal::connect()?;
    let session = p.create_session(GS)?;
    let token = p.token();
    let mut o = Options::new();
    o.insert("handle_token", Value::from(token.as_str()));
    let mut props: HashMap<&str, Value> = HashMap::new();
    props.insert("description", Value::from("Stop Freefall (everything it is doing)"));
    props.insert("preferred_trigger", Value::from(monitor::STOP_SHORTCUT_TRIGGER));
    let shortcuts = vec![(monitor::STOP_SHORTCUT_ID, props)];
    let results = p.request(
        GS,
        "BindShortcuts",
        &token,
        &(ObjectPath::from(&session), shortcuts, "", o),
    )?;
    // Only a shortcut the compositor bound to real keys can stop the agent.
    let bound = results.get("shortcuts").map(|v| parse_shortcuts(v)).unwrap_or_default();
    monitor::bound_trigger(&bound)?;
    let proxy = zbus::blocking::proxy::Builder::<zbus::blocking::Proxy>::new(&p.conn)
        .destination(DESTINATION)
        .map_err(e)?
        .path(OBJECT)
        .map_err(e)?
        .interface(GS)
        .map_err(e)?
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(e)?;
    let activated = proxy.receive_signal("Activated").map_err(e)?;
    std::thread::Builder::new()
        .name("freefall-stop-shortcut".into())
        .spawn(move || {
            let _keep = (p, session.clone());
            for msg in activated {
                let Ok((handle, id, _ts, _o)) = msg
                    .body()
                    .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                else {
                    continue;
                };
                if handle != session {
                    continue;
                }
                if let Some(ev) = monitor::shortcut_activated(&id)
                    && tx.send(ev).is_err()
                {
                    return;
                }
            }
        })
        .map_err(|err| format!("shortcut thread: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(props: Options<'_>) -> Value<'_> {
        Value::from(vec![(42_u32, props)])
    }

    #[test]
    fn reads_portal_stream_identity_and_logical_geometry() {
        let mut props = Options::new();
        props.insert("source_type", Value::from(portal::SOURCE_WINDOW));
        props.insert("position", Value::from((-320, 20)));
        props.insert("size", Value::from((320, 240)));
        props.insert("pipewire-serial", Value::from(1_u64 << 45));
        let stream = parse_stream(&streams(props), true).unwrap();
        assert_eq!(stream.node, 42);
        assert_eq!(stream.serial, Some(1_u64 << 45));
        assert_eq!(stream.bounds(None), Some([-320.0, 20.0, 320.0, 240.0]));
        let legacy = streams(Options::from([("source_type", Value::from(portal::SOURCE_WINDOW))]));
        assert_eq!(parse_stream(&legacy, true).unwrap().serial, None);
    }

    #[test]
    fn private_capture_requires_exactly_one_confirmed_window() {
        let empty = Value::from(Vec::<(u32, Options<'_>)>::new());
        assert!(parse_stream(&empty, true).is_err());
        let window = || Options::from([("source_type", Value::from(portal::SOURCE_WINDOW))]);
        let two = Value::from(vec![(42_u32, window()), (43_u32, window())]);
        assert!(parse_stream(&two, true).is_err());
        assert!(parse_stream(&streams(Options::new()), true).is_err());
        let monitor = streams(Options::from([("source_type", Value::from(portal::SOURCE_MONITOR))]));
        assert!(parse_stream(&monitor, true).is_err());
        assert!(parse_stream(&monitor, false).is_ok());
        for (name, value) in [
            ("pipewire-serial", Value::from(20_u32)),
            ("pipewire-serial", Value::from(0_u64)),
            ("size", Value::from((0, 800))),
            ("position", Value::from("bad")),
        ] {
            let mut bad = window();
            bad.insert(name, value);
            assert!(parse_stream(&streams(bad), true).is_err());
        }
    }
}

#[cfg(test)]
mod remote_input_tests {
    use super::*;
    use freefall_client_core::lines::Button::Left;
    use freefall_client_core::plan::PlannedEvent::*;
    use std::cell::RefCell;

    fn record(failures: &'static [usize]) -> (RemoteInput, Rc<RefCell<Vec<Op>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let posted = log.clone();
        let input = RemoteInput::with_sink(move |op| {
            let mut v = posted.borrow_mut();
            v.push(op);
            if failures.contains(&v.len()) {
                return Err("delivery uncertain".into());
            }
            Ok(())
        });
        (input, log)
    }

    #[test]
    fn only_drive_posts_and_invalid_chords_are_rejected_before_delivery() {
        let (mut input, log) = record(&[]);
        let down = KeyDown { key: "ctrl".into() };
        for mode in [Mode::DryRun, Mode::Guide, Mode::Background] {
            assert!(input.post(std::slice::from_ref(&down), mode, None).is_err());
        }
        assert!(
            input
                .post(&[down.clone(), KeyDown { key: "unknown".into() }], Mode::Drive, None)
                .is_err()
        );
        assert!(log.borrow().is_empty());
        input.post(&[down], Mode::Drive, None).unwrap();
        assert_eq!(input.held(), ["ctrl"]);
        input
            .post(&[KeyUp { key: "control".into() }], Mode::Drive, None)
            .unwrap();
        assert!(input.held().is_empty());
        assert_eq!(log.borrow().len(), 2);
    }

    #[test]
    fn stop_returns_to_the_press_point_and_explicit_release_stays_put() {
        for stop in [true, false] {
            let (mut input, log) = record(&[]);
            let drag = [
                MouseMove { x: 10.0, y: 11.0 },
                KeyDown { key: "shift".into() },
                MouseDown { button: Left },
                MouseMove { x: 70.0, y: 80.0 },
            ];
            input.post(&drag, Mode::Drive, None).unwrap();
            assert_eq!(input.held(), ["shift", "mouse_left"]);
            let released = if stop { input.let_go() } else { input.release_all() };
            assert_eq!(released.unwrap(), ["shift", "mouse_left"]);
            assert!(input.let_go().unwrap().is_empty());
            let mut expected = vec![];
            if stop {
                expected.push(Op::Motion { x: 10.0, y: 11.0 });
            }
            expected.push(Op::Button {
                button: Left,
                press: false,
            });
            expected.push(Op::Key {
                keysym: 0xffe1,
                press: false,
            });
            assert_eq!(&log.borrow()[drag.len()..], expected);
        }
    }

    #[test]
    fn uncertain_down_is_released_and_failed_ups_are_retried_individually() {
        // Second press times out. The first button-up attempt also fails.
        let (mut input, log) = record(&[2, 3]);
        let chord = [
            KeyDown { key: "shift".into() },
            MouseDown { button: Left },
            KeyDown { key: "b".into() },
        ];
        assert!(
            input
                .post(&chord, Mode::Drive, None)
                .unwrap_err()
                .contains("release failed")
        );
        assert_eq!(input.held(), ["mouse_left"]);
        assert!(input.post(&chord, Mode::Drive, None).is_err());
        assert_eq!(input.let_go().unwrap(), ["mouse_left"]);
        assert!(input.held().is_empty());
        let shift = |press| Op::Key { keysym: 0xffe1, press };
        let left = |press| Op::Button { button: Left, press };
        assert_eq!(
            *log.borrow(),
            [shift(true), left(true), left(false), shift(false), left(false)]
        );
    }

    #[test]
    fn takeover_between_unicode_notifications_leaves_only_a_private_release() {
        let (mut input, log) = record(&[]);
        let text = Unicode {
            text: "λx".repeat(512)
        };
        let outcome = input
            .post_interruptible(&[text], Mode::Drive, None, &mut || Decision::Interrupt)
            .unwrap();
        assert_eq!(outcome, Break(Decision::Interrupt));
        assert_eq!(input.held(), ["text"]);
        assert!(input.post(&[KeyDown { key: "a".into() }], Mode::Drive, None).is_err());
        assert_eq!(log.borrow().len(), 1);
        assert_eq!(input.let_go().unwrap(), ["text"]);
        let keysym = keysyms::char_keysym('λ').unwrap();
        assert_eq!(
            *log.borrow(),
            [Op::Key { keysym, press: true }, Op::Key { keysym, press: false }]
        );
        assert!(input.held().is_empty());
    }

    #[test]
    fn incomplete_text_releases_the_same_keysym_without_publishing_it() {
        let (mut input, log) = record(&[2, 3]);
        let text = Unicode { text: "λx".into() };
        assert!(input.post(&[text], Mode::Drive, None).is_err());
        assert_eq!(input.held(), ["text"]);
        drop(input);
        let lambda = |press| Op::Key {
            keysym: keysyms::char_keysym('λ').unwrap(),
            press,
        };
        assert_eq!(
            *log.borrow(),
            [lambda(true), lambda(false), lambda(false), lambda(false)]
        );
    }
}
