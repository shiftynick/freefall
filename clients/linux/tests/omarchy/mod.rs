//! Guard every ignored test, including when run directly with Cargo.
use std::env;
use std::path::Path;

pub fn require_lab() {
    for (var, expected) in [
        ("OFALL_LAB", "1"),
        ("XDG_RUNTIME_DIR", "/run/ofall"),
        ("WAYLAND_DISPLAY", "wayland-2"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/ofall/bus"),
        ("HOME", "/fixture"),
    ] {
        assert_eq!(env::var(var).as_deref(), Ok(expected), "unsafe {var}");
    }
    assert!(env::var_os("WAYLAND_SOCKET").is_none());
    assert!(env::var_os("DISPLAY").is_none());
    for path in ["/dev/input", "/dev/snd", "/run/user"] {
        assert!(!Path::new(path).try_exists().unwrap(), "unexpected host path {path}");
    }
    assert!(Path::new("/lab/session.sh").is_file());
}
