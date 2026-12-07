//! Safe, reviewed wrappers over the Win32 APIs CrowShell uses.
//!
//! Rules for this crate (see `AGENTS.md`):
//! - Every `unsafe` block carries a `SAFETY:` comment naming the invariant it relies on.
//! - Handles are owned by RAII types; nothing here leaks a handle on an error path.
//! - The public API is safe. Callers outside this crate and `crow-render` should not need `unsafe`.
//! - Objects that belong to a UI thread are `!Send`; that is deliberate.

pub mod dpi;
pub mod dwm;
pub mod hwnd;
pub mod msg;
pub mod process;
pub mod toplevel;
pub mod window;
pub mod winevent;

pub use hwnd::Hwnd;
pub use msg::Msg;
pub use window::{Win, Window, WindowClass, WindowHandler, WindowOptions};

/// Errors from Win32 calls carry the HRESULT (or `GetLastError` mapped to one).
pub type Error = windows::core::Error;
pub type Result<T> = core::result::Result<T, Error>;

/// Converts a Rust string to a NUL-terminated UTF-16 buffer.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}
