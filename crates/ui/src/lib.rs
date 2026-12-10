//! Shared CrowShell widgets. Each widget is its own window with its own handler and talks to its
//! owner only through posted messages, so no window handler is ever re-entered (ADR-0001).
//! [`app`] is the window the accessories are, [`view`] the one dialogs are.
//! [`table`] is drawn inside its owner's window instead (a sortable, searchable table with a
//! detail pane, used by Tasks and Settings).

#![forbid(unsafe_code)]

#[macro_use]
extern crate crow_win32;

pub mod app;
pub mod caption;
pub mod doing;
pub mod draft;
pub mod field;
pub mod glass;
pub mod kit;
pub mod menu;
pub mod place;
pub mod print;
pub mod screens;
pub mod shot;
pub mod stops;
pub mod table;
pub mod view;

/// "1 file", "2 files".
pub fn counted(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

/// `CROWSHELL_SNAPSHOT_SIZE=700x500`: a snapshot of a window of so many DIPs, not of its
/// usual size.
pub fn snapshot_size(usual: (f32, f32)) -> (f32, f32) {
    let v = std::env::var("CROWSHELL_SNAPSHOT_SIZE").unwrap_or_default();
    let size = v.split_once('x');
    let size = size.and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    size.unwrap_or(usual)
}
