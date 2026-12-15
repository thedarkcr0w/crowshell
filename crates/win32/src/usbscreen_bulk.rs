//! 87AD:70DB: not spoken yet. Nothing passes its check.

use super::{Hello, Panel, Picture, Refused, Wire};

/// The answer to a picture that is read.
#[allow(dead_code)]
pub const ACK: usize = 16;

pub fn check(b: &[u8]) -> Result<bool, Refused> {
    Err(Refused::Length(b.len()))
}

pub fn handshake() -> Vec<u8> {
    Vec::new()
}

pub fn hello(_reply: &[u8]) -> Hello {
    Hello {
        wire: Wire::Bulk,
        answered: true,
        ..Hello::default()
    }
}

pub fn panel(_h: &Hello) -> Option<Panel> {
    None
}

pub fn frame(_p: &Panel, _pic: &Picture) -> Result<Vec<u8>, Refused> {
    Err(Refused::Misfit)
}
