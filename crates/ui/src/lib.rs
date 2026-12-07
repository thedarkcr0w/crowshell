//! Shared CrowShell widgets. Each widget is its own window with its own handler and talks to its
//! owner only through posted messages, so no window handler is ever re-entered (ADR-0001).

#![forbid(unsafe_code)]

pub mod menu;
