//! Shared CrowShell widgets. Each widget is its own window with its own handler and talks to its
//! owner only through posted messages, so no window handler is ever re-entered (ADR-0001).
//! [`table`] is drawn inside its owner's window instead (a sortable, searchable table with a
//! detail pane, used by Tasks and Settings).

#![forbid(unsafe_code)]

pub mod caption;
pub mod field;
pub mod glass;
pub mod kit;
pub mod menu;
pub mod table;
pub mod view;
