//! How bright the wallpaper is behind a gadget, so that type on it is white or dark. Read on
//! a worker when the gadgets start and when the wallpaper changes, as a very small picture.

use std::cell::RefCell;
use std::sync::mpsc::Receiver;

use crow_render::Pixels;
use crow_win32::{PxRect, Win, monitor, wallpaper};

use crate::gadget::work;
use crate::pictures;

/// Cells across and down a display.
const CELLS: (u32, u32) = (48, 27);
/// What counts as light, of 255.
const LIGHT: f32 = 178.0;

/// A display, and how bright each part of its wallpaper is.
struct Map {
    at: PxRect,
    /// Row by row.
    cells: Vec<u8>,
}

impl Map {
    fn of(at: PxRect, p: &Pixels) -> Self {
        let (w, h) = (p.width.max(1), p.height.max(1));
        let cells = (0..CELLS.0 * CELLS.1)
            .map(|i| {
                let (x, y) = (i % CELLS.0, i / CELLS.0);
                let (px, py) = (x * w / CELLS.0, y * h / CELLS.1);
                let at = ((py * w + px) * 4) as usize;
                let c = p.data.get(at..at + 3).unwrap_or(&[0, 0, 0]);
                brightness(c[2], c[1], c[0])
            })
            .collect();
        Self { at, cells }
    }

    fn flat(at: PxRect, v: u8) -> Self {
        let n = (CELLS.0 * CELLS.1) as usize;
        Self {
            at,
            cells: vec![v; n],
        }
    }

    /// How bright it is behind `r` on the whole.
    fn behind(&self, r: PxRect) -> f32 {
        let cell = |v: i32, from: i32, len: i32, n: u32| {
            ((v - from) * n as i32 / len.max(1)).clamp(0, n as i32 - 1) as u32
        };
        let (w, h) = (self.at.width(), self.at.height());
        let (x0, x1) = (
            cell(r.left, self.at.left, w, CELLS.0),
            cell(r.right, self.at.left, w, CELLS.0),
        );
        let (y0, y1) = (
            cell(r.top, self.at.top, h, CELLS.1),
            cell(r.bottom, self.at.top, h, CELLS.1),
        );
        let mut sum = 0.0;
        let mut n = 0.0;
        for y in y0..=y1 {
            for x in x0..=x1 {
                sum += f32::from(self.cells[(y * CELLS.0 + x) as usize]);
                n += 1.0;
            }
        }
        sum / n
    }
}

fn brightness(r: u8, g: u8, b: u8) -> u8 {
    (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) as u8
}

thread_local! {
    static MAPS: RefCell<Vec<Map>> = const { RefCell::new(Vec::new()) };
    static READING: RefCell<Option<Receiver<Vec<Map>>>> = const { RefCell::new(None) };
}

fn read() -> Vec<Map> {
    monitor::all()
        .into_iter()
        .map(|(m, _)| {
            let at = m.monitor;
            let Ok(w) = wallpaper::for_monitor(at) else {
                return Map::flat(at, 0);
            };
            let (r, g, b) = w.background;
            let path = w.path.map(std::path::PathBuf::from);
            match path.and_then(|p| pictures::cover(&p, (CELLS.0 * 2, CELLS.1 * 2))) {
                Some(p) => Map::of(at, &p),
                None => Map::flat(at, brightness(r, g, b)),
            }
        })
        .collect()
}

/// Reads the wallpapers again; `msg` is posted to `win` when that is done.
pub fn look(win: Win, msg: u32) {
    let rx = work(win, msg, read);
    READING.with(|r| *r.borrow_mut() = Some(rx));
}

/// Takes what was read.
pub fn take() {
    let maps = READING.with(|r| r.borrow().as_ref().and_then(|r| r.try_recv().ok()));
    if let Some(m) = maps {
        READING.with(|r| *r.borrow_mut() = None);
        MAPS.with(|x| *x.borrow_mut() = m);
    }
}

/// Whether it is light behind a place on the screens; not while that is not known.
pub fn is_light(r: PxRect) -> bool {
    let mid = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    MAPS.with(|m| {
        m.borrow()
            .iter()
            .find(|m| {
                let a = m.at;
                mid.0 >= a.left && mid.0 < a.right && mid.1 >= a.top && mid.1 < a.bottom
            })
            .is_some_and(|m| m.behind(r) > LIGHT)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_differ() {
        // Dark on the left, light on the right.
        let data = (0..32 * 18u32)
            .flat_map(|i| match i % 32 < 16 {
                true => [20, 20, 20, 255],
                false => [250, 250, 250, 255],
            })
            .collect();
        let p = Pixels {
            width: 32,
            height: 18,
            data,
        };
        let r = |left, right| PxRect {
            left,
            top: 100,
            right,
            bottom: 300,
        };
        let m = Map::of(
            PxRect {
                left: 0,
                top: 0,
                right: 1600,
                bottom: 900,
            },
            &p,
        );
        assert!(m.behind(r(100, 400)) < 40.0);
        assert!(m.behind(r(1100, 1500)) > 220.0);
        // Over the edge of the display, too.
        assert!(m.behind(r(1500, 2500)) > 220.0);
    }
}
