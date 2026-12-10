//! Rows of switches for what Windows keeps for its own Settings (`crow_win32::ownpage`).

use crow_win32::ownpage::Own;

use crate::page::{Note, Row};

pub struct Switch {
    own: Own,
    glyph: char,
    title: &'static str,
    sub: &'static str,
}

pub const fn switch(own: Own, glyph: char, title: &'static str, sub: &'static str) -> Switch {
    Switch {
        own,
        glyph,
        title,
        sub,
    }
}

/// A row for each; the click on the first one is `id`.
pub fn rows(all: &[Switch], id: usize) -> Vec<Row> {
    all.iter()
        .enumerate()
        .map(|(i, s)| Row::new(s.glyph, s.title, s.sub).switched(s.own.on(), id + i))
        .collect()
}

/// A click on the switch at `i`: `None` when there is none.
pub fn click(all: &[Switch], i: usize) -> Option<Note> {
    Some(said(all.get(i)?.own.flip()))
}

pub fn said(r: crow_win32::Result<()>) -> Note {
    let e = r.err()?;
    Some((format!("Not changed: {}", e.message()), true))
}
