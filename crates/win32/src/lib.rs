//! Safe, reviewed wrappers over the Win32 APIs CrowShell uses.
//!
//! Rules for this crate (see `AGENTS.md`):
//! - Every `unsafe` block carries a `SAFETY:` comment naming the invariant it relies on.
//! - Handles are owned by RAII types; nothing here leaks a handle on an error path.
//! - The public API is safe. Callers outside this crate and `crow-render` should not need `unsafe`.
//! - Objects that belong to a UI thread are `!Send`; that is deliberate.

#[macro_use]
#[cfg(test)]
#[path = "../../../build/fuzz.rs"]
mod fuzz;
pub mod say;

pub mod access;
pub mod account;
pub mod adapters;
pub mod appbar;
pub mod appid;
pub mod arranging;
pub mod audio;
pub mod balloon;
pub mod battery;
pub mod bitlocker;
pub mod bluetooth;
pub mod capture;
pub mod cardlights;
pub mod certificates;
pub mod child;
pub mod cipher;
pub mod cleartype;
pub mod clipboard;
pub mod clock;
pub mod codepage;
pub mod colorprofile;
pub mod com;
pub mod compat;
pub mod compress;
pub mod computer;
pub mod consent;
pub mod console;
pub mod containers;
pub mod copying;
pub mod credentials;
pub mod cursor;
pub mod ddc;
pub mod decode;
pub mod defaults;
pub mod defender;
pub mod desktop_host;
pub mod desktop_icons;
pub mod details;
pub mod developer;
pub mod devices;
pub mod diskcleanup;
pub mod diskimage;
pub mod disks;
pub mod dism;
pub mod display;
pub mod dpi;
pub mod dragdrop;
pub mod dwm;
pub mod effects;
pub mod eject;
pub mod elevated;
pub mod elevation;
pub mod endpoints;
pub mod environment;
pub mod errand;
pub mod events;
mod explorerless;
pub mod filehistory;
pub mod fileinfo;
pub mod files;
pub mod filesapp;
pub mod filming;
pub mod firewall;
pub mod folderverb;
pub mod folderwin;
pub mod fonts;
pub mod gamepad;
pub mod gaming;
pub mod gigabyte;
pub mod glass;
pub mod gputemp;
pub mod handlers;
pub mod handoff;
pub mod hid;
pub mod hidio;
pub mod hotkey;
pub mod hotspot;
pub mod http;
pub mod hw;
pub mod hwnd;
pub mod icon;
pub mod ime;
pub mod index;
pub mod input;
pub mod inputprefs;
pub mod installed;
pub mod instead;
pub mod jumplist;
pub mod keyboards;
pub mod keys;
pub mod lamparray;
pub mod lockscreen;
pub mod loopback;
pub mod magnify;
pub mod media;
pub mod memory;
pub mod metafile;
pub mod monitor;
pub mod msg;
pub mod mtp;
pub mod netconfig;
pub mod netdrives;
pub mod netlist;
pub mod network;
pub mod nightlight;
pub mod notify;
pub mod nvidia;
pub mod ocr;
pub mod openwith;
pub mod otherwin;
pub mod ownpage;
pub mod packages;
pub mod pairing;
pub mod partition;
pub mod passkeys;
pub mod pawnio;
pub mod people;
pub mod perf;
pub mod perflib;
pub mod personalize;
pub mod photo;
pub mod pick;
pub mod playback;
pub mod pointers;
pub mod power;
pub mod powerplan;
pub mod previewhost;
pub mod printers;
pub mod printfind;
pub mod printing;
pub mod privacy;
pub mod process;
pub mod procs;
pub mod pty;
pub mod record;
pub mod recycle;
pub mod region;
pub mod registry;
pub mod remote;
pub mod runonce;
pub mod safety;
pub mod saving;
pub mod scan;
pub mod screensaver;
pub mod searchindex;
pub mod security;
pub mod services;
pub mod session;
pub mod settingslist;
pub mod shares;
pub mod shell;
pub mod shellhook;
pub mod shellmenu;
pub mod shortcut;
pub mod signal;
pub mod signin;
pub mod sound;
pub mod soundscheme;
pub mod speech;
pub mod spell;
pub mod startup;
pub mod stills;
pub mod storeapps;
pub mod sysinfo;
mod sysparam;
pub mod tags;
pub mod taskbar;
pub mod taskbarlist;
pub mod taskmanager;
pub mod tasksched;
pub mod timezone;
pub mod toast;
pub mod toplevel;
pub mod trace;
pub mod transport;
pub mod tray;
pub mod trayhost;
pub mod typing;
pub mod unicode;
pub mod updates;
pub mod usbscreen;
mod userreg;
pub mod versions;
pub mod video;
pub mod vpn;
pub mod wallpaper;
pub mod wheel;
pub mod wifi;
pub mod window;
pub mod winevent;
pub mod winkey;
pub mod winusb;
pub mod wmido;
pub mod workarea;

pub use hwnd::Hwnd;
pub use msg::Msg;
pub use window::{
    Layer, Placement, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions,
};

/// Errors from Win32 calls carry the HRESULT (or `GetLastError` mapped to one).
pub type Error = windows::core::Error;
pub type Result<T> = core::result::Result<T, Error>;

/// Converts a Rust string to a NUL-terminated UTF-16 buffer.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// A rectangle in physical pixels (virtual-screen or client coordinates, as documented where
/// used). `right` and `bottom` are exclusive, as in Win32.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PxRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

impl From<windows::Win32::Foundation::RECT> for PxRect {
    fn from(r: windows::Win32::Foundation::RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}
