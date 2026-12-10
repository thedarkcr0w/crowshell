//! What the dock and CrowShell Snip have to agree on about films of the screen.

/// The window of the film that is being made; there is one at a time.
pub const FILMING_CLASS: &str = "CrowShell.Filming";
/// Posted to it: the film ends here (`WM_APP + 1`).
pub const STOP: u32 = 0x8001;
