//! Exercise Freefall's background actions on a nonfocused GTK Wayland window.
//! Only the disposable Omarchy lab may run this test, even with --ignored.

#![cfg(target_os = "linux")]

#[path = "omarchy/background.rs"]
mod background;
mod omarchy;

use background::{Fixture, status, wait_for};
use freefall_client_core::backend::{Accessibility, AxAction};
use freefall_client_core::privacy::{TargetBinding, element_table};
use freefall_linux::atspi::target_apps;
use freefall_linux::proc::ProcProbe;

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn background_actions_leave_foreground_alone() {
    omarchy::require_lab();
    let path = std::env::var("FREEFALL_FIXTURE_STATUS").unwrap();
    let fixture = Fixture::connect(&path);
    let region = fixture.region();
    let Fixture {
        target,
        mut ax,
        frame,
        foreground,
    } = fixture;
    let stale = TargetBinding {
        pid: target.pid,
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
            let now = status(&path);
            now["pressed"] == 1 && (action == AxAction::Press || now["name"] == "Ada")
        });
        foreground.assert_unchanged();
    }
}
