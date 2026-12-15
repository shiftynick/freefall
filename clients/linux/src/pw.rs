//! A single persistent portal ScreenCast over PipeWire. Ask for CPU-readable
//! 32-bit RGB layouts without DMA-BUF modifiers. A static window may produce
//! no damage for minutes. Its last frame remains valid only while streaming.

use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::spa::param::video::VideoFormat;
use pw::spa::pod::Pod;
use pw::stream::{StreamFlags, StreamState};

use crate::pixels::PixelFormat;
use crate::portal_dbus::{FrameSource, RawFrame};

const FIRST_FRAME: Duration = Duration::from_secs(10);

#[derive(Default)]
enum State {
    #[default]
    Waiting,
    Live(Arc<RawFrame>),
    Closed(String),
}

#[derive(Default)]
struct Latest {
    state: Mutex<State>,
    changed: Condvar,
}

impl Latest {
    fn set(&self, next: State) {
        let Ok(mut state) = self.state.lock() else { return };
        // A late buffer must never revive a revoked session.
        if !matches!(*state, State::Closed(_)) {
            *state = next;
            self.changed.notify_one();
        }
    }

    fn get(&self) -> Option<Arc<RawFrame>> {
        match &*self.state.lock().ok()? {
            State::Live(frame) => Some(frame.clone()),
            _ => None,
        }
    }

    fn wait(&self, timeout: Duration) -> Result<(), String> {
        let state = self.state.lock().map_err(|_| "pipewire: lost frame state")?;
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| matches!(s, State::Waiting))
            .map_err(|_| "pipewire: lost frame state")?;
        match &*state {
            State::Live(_) => Ok(()),
            State::Waiting => Err("pipewire: timed out waiting for the first readable frame".into()),
            State::Closed(reason) => Err(format!("pipewire: {reason}")),
        }
    }
}

pub struct PipeWireFrames {
    latest: Arc<Latest>,
    stop: pw::channel::Sender<()>,
    stopped: mpsc::Receiver<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl FrameSource for PipeWireFrames {
    fn latest(&self) -> Option<RawFrame> {
        // Clone the pixels outside the lock so the PipeWire loop can advance.
        Some((*self.latest.get()?).clone())
    }

    fn size(&self) -> Option<[u32; 2]> {
        self.latest.get().map(|f| [f.width, f.height])
    }
}

impl Drop for PipeWireFrames {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        // Normally the worker exits immediately. Bound cleanup even if a
        // library call stalled during startup or teardown.
        if self.stopped.recv_timeout(Duration::from_secs(1)).is_err() {
            return;
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl PipeWireFrames {
    pub fn start(fd: zbus::zvariant::OwnedFd, node: u32) -> Result<Self, String> {
        Self::start_with_serial(fd, node, None)
    }

    pub fn start_with_serial(fd: zbus::zvariant::OwnedFd, node: u32, serial: Option<u64>) -> Result<Self, String> {
        let target = Target::new(node, serial)?;
        let latest = Arc::new(Latest::default());
        let shared = latest.clone();
        let (stop, stop_rx) = pw::channel::channel();
        let (done, stopped) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("freefall-pipewire".into())
            .spawn(move || {
                let result = run(fd.into(), target, shared.clone(), stop_rx);
                shared.set(State::Closed(result.err().unwrap_or_else(|| "stream ended".into())));
                let _ = done.send(());
            })
            .map_err(|e| format!("pipewire thread: {e}"))?;
        let frames = Self {
            latest,
            stop,
            stopped,
            worker: Some(worker),
        };
        // An accepted connection is not a negotiated, readable stream.
        frames.latest.wait(FIRST_FRAME)?;
        Ok(frames)
    }
}

#[derive(Debug, PartialEq)]
enum Target {
    Node(u32),
    Serial(u64),
}

impl Target {
    fn new(node: u32, serial: Option<u64>) -> Result<Self, String> {
        match serial {
            Some(0 | u64::MAX) => Err("pipewire: invalid stream serial".into()),
            Some(s) => Ok(Self::Serial(s)),
            None if node == 0 || node == pw::constants::ID_ANY => Err("pipewire: missing target node".into()),
            None => Ok(Self::Node(node)),
        }
    }
}

#[derive(Clone, Copy)]
struct Video {
    format: PixelFormat,
    width: u32,
    height: u32,
}

impl Video {
    fn parse(param: &Pod) -> Option<Self> {
        let mut info = spa::param::video::VideoInfoRaw::default();
        info.parse(param).ok()?;
        let format = match info.format() {
            VideoFormat::BGRx | VideoFormat::BGRA => PixelFormat::BGRX,
            VideoFormat::RGBx | VideoFormat::RGBA => PixelFormat::RGBX,
            _ => return None,
        };
        let spa::utils::Rectangle { width, height } = info.size();
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return None;
        }
        Some(Self { format, width, height })
    }

    fn read(self, data: &mut spa::buffer::Data) -> Option<RawFrame> {
        use spa::buffer::DataType;
        if !matches!(data.type_(), DataType::MemPtr | DataType::MemFd) || data.as_raw().chunk.is_null() {
            return None;
        }
        let chunk = data.chunk();
        // CORRUPTED and EMPTY chunks can still reference old pixels.
        if !chunk.flags().is_empty() {
            return None;
        }
        let (offset, size, stride) = (chunk.offset(), chunk.size(), chunk.stride());
        self.copy_rows(data.data()?, offset, size, stride)
    }

    fn copy_rows(self, bytes: &[u8], offset: u32, size: u32, stride: i32) -> Option<RawFrame> {
        let row = (self.width as usize).checked_mul(4)?;
        let stride = if stride == 0 {
            row
        } else {
            usize::try_from(stride).ok()?
        };
        let height = self.height as usize;
        if stride < row || row == 0 || height == 0 || bytes.is_empty() {
            return None;
        }
        let needed = stride.checked_mul(height - 1)?.checked_add(row)?;
        if needed > size as usize {
            return None;
        }
        // SPA offsets are modulo maxsize. Require contiguous rows and copy
        // only their pixels, never padding or unused bytes in the allocation.
        let start = offset as usize % bytes.len();
        let src = bytes.get(start..start.checked_add(needed)?)?;
        let mut data = Vec::with_capacity(row * height);
        for line in src.chunks(stride) {
            data.extend_from_slice(&line[..row]);
        }
        Some(RawFrame {
            width: self.width,
            height: self.height,
            stride: row,
            format: self.format,
            data,
        })
    }
}

fn run(fd: OwnedFd, target: Target, latest: Arc<Latest>, stop: pw::channel::Receiver<()>) -> Result<(), String> {
    let err = |e: pw::Error| e.to_string();
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(err)?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(err)?;
    let core = context.connect_fd_rc(fd, None).map_err(err)?;
    let quit = mainloop.clone();
    let state = latest.clone();
    let _errors = core
        .add_listener_local()
        .error(move |_, _, _, message| {
            state.set(State::Closed(message.to_owned()));
            quit.quit();
        })
        .register();

    let mut props = properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
        "node.dont-fallback" => "true",
        "node.dont-move" => "true",
    };
    let node = match target {
        Target::Node(id) => Some(id),
        Target::Serial(serial) => {
            // PW_KEY_TARGET_OBJECT. Passing a numeric node ID here as well
            // could select a reused node after the portal's source vanished.
            props.insert("target.object", serial.to_string());
            None
        }
    };
    let stream = pw::stream::StreamBox::new(&core, "freefall-capture", props).map_err(err)?;
    let quit = mainloop.clone();
    let state = latest.clone();
    let pending = latest.clone();
    let _listener = stream
        .add_local_listener::<Option<Video>>()
        .state_changed(move |_, _, _, new| {
            match new {
                StreamState::Streaming => return,
                StreamState::Connecting | StreamState::Paused => return state.set(State::Waiting),
                StreamState::Unconnected => state.set(State::Closed("stream disconnected".into())),
                StreamState::Error(e) => state.set(State::Closed(e)),
            }
            quit.quit();
        })
        .param_changed(move |_, video, id, param| {
            if id == spa::param::ParamType::Format.as_raw() {
                pending.set(State::Waiting);
                *video = param.and_then(Video::parse);
            }
        })
        .process(move |stream, video| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            if !matches!(stream.state(), StreamState::Streaming) {
                return;
            }
            let frame = video.and_then(|v| v.read(buffer.datas_mut().first_mut()?));
            latest.set(match frame {
                Some(f) => State::Live(Arc::new(f)),
                None => State::Waiting,
            });
        })
        .register()
        .map_err(err)?;
    let values = formats()?;
    let pod = Pod::from_bytes(&values).ok_or("invalid format pod")?;
    stream
        .connect(
            spa::utils::Direction::Input,
            node,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::DONT_RECONNECT,
            &mut [pod],
        )
        .map_err(err)?;
    let quit = mainloop.clone();
    let _stop = stop.attach(mainloop.loop_(), move |_| quit.quit());
    mainloop.run();
    Ok(())
}

fn formats() -> Result<Vec<u8>, String> {
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaType,
            Id,
            spa::param::format::MediaType::Video
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::MediaSubtype,
            Id,
            spa::param::format::MediaSubtype::Raw
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            spa::utils::Rectangle { width: 1, height: 1 },
            spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        spa::pod::property!(
            spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: 5, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction { num: 30, denom: 1 }
        ),
    );
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(obj))
        .map(|v| v.0.into_inner())
        .map_err(|_| "could not encode stream formats".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: Video = Video {
        width: 1,
        height: 2,
        format: PixelFormat::BGRX,
    };

    #[test]
    fn binds_to_portal_serial_or_explicit_legacy_node() {
        assert_eq!(Target::new(12, Some(1 << 40)).unwrap(), Target::Serial(1 << 40));
        assert_eq!(Target::new(12, None).unwrap(), Target::Node(12));
        assert!(Target::new(12, Some(0)).is_err());
        assert!(Target::new(pw::constants::ID_ANY, None).is_err());
        assert!(Target::new(0, None).is_err());
    }

    #[test]
    fn copies_visible_rows_only() {
        let bytes = [9, 1, 2, 3, 4, 9, 9, 5, 6, 7, 8, 9];
        for offset in [1, 13] {
            let frame = VIDEO.copy_rows(&bytes, offset, 10, 6).unwrap();
            assert_eq!(frame.data, [1, 2, 3, 4, 5, 6, 7, 8]);
            assert_eq!(frame.stride, 4);
            assert_eq!(frame.format, PixelFormat::BGRX);
        }
        assert_eq!(VIDEO.copy_rows(&bytes, 0, 8, 0).unwrap().data, &bytes[..8]);
    }

    #[test]
    fn refuses_short_or_invalid_rows() {
        let bytes = [0; 8];
        assert!(VIDEO.copy_rows(&bytes, 0, 7, 4).is_none());
        assert!(VIDEO.copy_rows(&bytes, 1, 8, 4).is_none());
        assert!(VIDEO.copy_rows(&bytes, 0, 8, 3).is_none());
        assert!(VIDEO.copy_rows(&bytes, 0, 8, -4).is_none());
        assert!(VIDEO.copy_rows(&[], 0, 8, 4).is_none());
        assert!(VIDEO.copy_rows(&bytes, u32::MAX, u32::MAX, i32::MAX).is_none());
    }

    #[test]
    fn waits_for_pixels_and_never_replays_a_paused_or_closed_stream() {
        let latest = Latest::default();
        assert!(latest.wait(Duration::ZERO).unwrap_err().contains("timed out"));
        let publish = || latest.set(State::Live(Arc::new(VIDEO.copy_rows(&[0; 8], 0, 8, 4).unwrap())));
        publish();
        latest.wait(Duration::ZERO).unwrap();
        assert!(latest.get().is_some());
        latest.set(State::Waiting);
        assert!(latest.get().is_none());
        publish();
        assert!(latest.get().is_some());
        latest.set(State::Closed("revoked".into()));
        publish();
        assert!(latest.get().is_none());
        assert!(latest.wait(Duration::ZERO).unwrap_err().contains("revoked"));
    }
}
