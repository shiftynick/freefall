//! Chromium and Electron in the disposable compositor. A local page reports
//! what actually happened via its window title, independently of AT-SPI.
#![cfg(target_os = "linux")]

#[path = "omarchy/background.rs"]
pub mod background;
mod omarchy;

use std::process::Command;

use background::{Fixture, wait_for};
use freefall_client_core::backend::{Accessibility, AxAction};
use freefall_client_core::privacy::{AxNode, element_table};
use serde_json::Value;

fn has_protected_field(nodes: &[AxNode]) -> bool {
    nodes.iter().any(|node| {
        (node.secure && node.title.as_deref() == Some("Web password") && node.value.is_none())
            || has_protected_field(&node.children)
    })
}

fn saved_once(pid: u32) -> bool {
    let out = Command::new("hyprctl").args(["-j", "clients"]).output().unwrap();
    assert!(out.status.success());
    let windows: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    windows
        .iter()
        .any(|w| w["pid"] == pid && w["title"] == "Web saved 1 Original")
}

#[test]
#[ignore = "requires the isolated Omarchy lab"]
fn web_background() {
    omarchy::require_lab();
    let pid = std::env::var("OFALL_WEB_PID").unwrap().parse().unwrap();
    let fixture = Fixture::connect_pid(pid);
    let region = fixture.region();
    let Fixture {
        target,
        frame,
        foreground,
        mut ax,
    } = fixture;
    let mut read = || ax.tree(target, region, frame).unwrap();
    wait_for("browser content accessibility", || has_protected_field(&read()));
    let roots = read();
    let (table, _) = element_table(&roots, target, frame);
    let wire = serde_json::to_string(&table).unwrap();
    assert!(!wire.contains("Web password") && !wire.contains("web-hidden-sentinel"));
    let field = table
        .iter()
        .find(|e| e.role == "field" && e.title.as_deref() == Some("Web name"))
        .unwrap();
    let button = table
        .iter()
        .find(|e| e.role == "button" && e.title.as_deref() == Some("Web save"))
        .unwrap();
    assert_eq!(field.value.as_deref(), Some("Original"));
    assert_eq!(
        ax.act(target, field, &AxAction::Insert("Ada".into())),
        Err("bad_command: this field does not support background text insertion".into())
    );
    foreground.assert_unchanged();
    assert_eq!(ax.act(target, button, &AxAction::Press), Ok("ax-press"));
    wait_for("browser click and unmodified text", || saved_once(pid));
    wait_for("renamed web button", || {
        let tree = ax.tree(target, region, frame).unwrap();
        let (next, _) = element_table(&tree, target, frame);
        next.iter()
            .any(|e| e.role == "button" && e.title.as_deref() == Some("Web saved"))
    });
    assert_eq!(ax.act(target, button, &AxAction::Press), Err("stale_target".into()));
    assert!(saved_once(pid));
    foreground.assert_unchanged();
}
