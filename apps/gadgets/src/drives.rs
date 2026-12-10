//! How full the drives are. Looked at once a minute while it can be seen, and when a drive
//! comes or goes; on a worker, since a drive may be asleep or far away.

use std::sync::mpsc::Receiver;

use crow_render::{Canvas, Color, Image, Pixels, Rect};
use crow_theme::{ACCENT, AMBER, RED};
use crow_win32::files;

use crate::gadget::{
    Cx, Gadget, Grab, Kit, Look, Seen, TOLD, Type, bytes_text, card, open_folder, white, work,
};

const W: f32 = 236.0;
const ROW: f32 = 54.0;
const PAD: f32 = 10.0;

const T_LOOK: usize = 1;
const LOOK_MS: u32 = 60_000;
const READ: u32 = TOLD;

/// A drive as it is shown.
#[derive(Clone, PartialEq, Debug)]
struct Shown {
    root: String,
    name: String,
    space: String,
    /// Full, 0 to 1 in steps too small to see.
    part: f32,
}

struct Found {
    drives: Vec<Shown>,
    /// Icons of drives that had none yet.
    icons: Vec<(String, Pixels)>,
}

pub struct Drives {
    /// How many there will be, before they are read.
    expected: usize,
    drives: Vec<Shown>,
    icons: Vec<(String, Image)>,
    reading: Option<Receiver<Found>>,
}

fn shown(d: files::Drive) -> Option<Shown> {
    let (free, total) = (d.free?, d.total.filter(|t| *t > 0)?);
    let letter = d.root.trim_end_matches('\\');
    let name = if d.label.is_empty() {
        format!("Local Disk ({letter})")
    } else {
        format!("{} ({letter})", d.label)
    };
    let used = total.saturating_sub(free) as f64 / total as f64;
    Some(Shown {
        name,
        space: format!("{} free of {}", bytes_text(free), bytes_text(total)),
        part: ((used * 400.0).round() / 400.0) as f32,
        root: d.root,
    })
}

impl Drives {
    pub fn new() -> Self {
        Self {
            expected: files::drive_letters(),
            drives: Vec::new(),
            icons: Vec::new(),
            reading: None,
        }
    }

    fn read(&mut self, cx: &mut Cx<'_>) {
        let seen = cx.seen();
        cx.set_paused(seen == Seen::Off);
        if seen == Seen::Off {
            return cx.win.kill_timer(T_LOOK);
        }
        cx.win.set_timer(T_LOOK, LOOK_MS);
        let known = !self.drives.is_empty();
        if (seen == Seen::Covered && known) || self.reading.is_some() {
            return;
        }
        let have: Vec<String> = self.icons.iter().map(|(r, _)| r.clone()).collect();
        let px = (24.0 * cx.scale).round() as u32;
        self.reading = Some(work(cx.win, READ, move || {
            let drives: Vec<Shown> = files::drives().into_iter().filter_map(shown).collect();
            let icons = drives
                .iter()
                .filter(|d| !have.contains(&d.root))
                .filter_map(|d| {
                    let b = files::icon(&d.root, px)?;
                    let p = Pixels {
                        width: b.width,
                        height: b.height,
                        data: b.data,
                    };
                    Some((d.root.clone(), p))
                })
                .collect();
            Found { drives, icons }
        }));
    }
}

impl Gadget for Drives {
    fn size(&self) -> (f32, f32) {
        let n = match self.drives.len() {
            0 => self.expected.max(1),
            n => n,
        } as f32;
        (W, 2.0 * PAD + n * ROW - 6.0)
    }

    fn has_settings(&self) -> bool {
        false
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, look: Look) {
        let (w, h) = self.size();
        card(c, Rect::new(0.0, 0.0, w, h), 14.0);
        if self.drives.is_empty() {
            let t = Type::text(12.0).center();
            kit.text(
                c,
                "Looking for drives",
                t,
                Rect::new(0.0, 0.0, w, h),
                white(0.6),
            );
        }
        for (i, d) in self.drives.iter().enumerate() {
            let r = Rect::new(PAD, PAD + i as f32 * ROW, w - 2.0 * PAD, ROW - 6.0);
            if look.hot == Some(i as u32) {
                c.fill_round_rect(r.inset(-4.0, -2.0), 8.0, white(0.10));
            }
            let icon = Rect::new(r.x + 2.0, r.y + 11.0, 24.0, 24.0);
            match self.icons.iter().find(|(root, _)| *root == d.root) {
                Some((_, i)) => c.photo(i, icon, 1.0, false),
                None => kit.text(c, "\u{EDA2}", Type::glyph(20.0), icon, white(0.85)),
            }
            let (x, w) = (r.x + 36.0, r.w - 38.0);
            let at = Rect::new(x, r.y, w, 17.0);
            kit.text(c, &d.name, Type::text(12.0).semibold(), at, white(0.95));
            let bar = Rect::new(x, r.y + 20.0, w, 8.0);
            c.fill_round_rect(bar, 4.0, white(0.14));
            let color: Color = match d.part {
                p if p >= 0.95 => RED,
                p if p >= 0.88 => AMBER,
                _ => ACCENT,
            };
            let full = Rect::new(bar.x, bar.y, (bar.w * d.part).max(8.0), bar.h);
            c.fill_round_rect(full, 4.0, color);
            c.fill_round_rect(
                Rect::new(full.x + 1.0, full.y + 1.0, full.w - 2.0, 3.0),
                1.5,
                white(0.22),
            );
            let at = Rect::new(x, r.y + 30.0, w, 16.0);
            kit.text(c, &d.space, Type::text(10.5), at, white(0.66));
        }
    }

    fn hit(&self, _x: f32, y: f32) -> Option<u32> {
        let i = ((y - PAD) / ROW).floor();
        (i >= 0.0 && (i as usize) < self.drives.len()).then_some(i as u32)
    }

    fn grab(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>, _x: f32, _y: f32) -> Grab {
        Grab::Move // also by a drive
    }

    fn click(&mut self, _cx: &mut Cx<'_>, hit: Option<u32>) {
        if let Some(d) = hit.and_then(|i| self.drives.get(i as usize)) {
            open_folder(&d.root);
        }
    }

    fn double_click(&mut self, _cx: &mut Cx<'_>, _hit: Option<u32>) {
        // The first click opened it.
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.read(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.read(cx);
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: usize) {
        self.read(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, _msg: u32) {
        let Some(f) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.reading = None;
        cx.redraw = f.drives != self.drives || !f.icons.is_empty();
        self.drives = f.drives;
        for (root, p) in f.icons {
            if let Ok(i) = cx.kit.r.image_from_pixels(&p, 96.0) {
                self.icons.push((root, i));
            }
        }
        let drives = &self.drives;
        self.icons
            .retain(|(root, _)| drives.iter().any(|d| d.root == *root));
    }

    fn show_sample(&mut self, _kit: &Kit) {
        let drive = |root: &str, label: &str, free: u64, total: u64| files::Drive {
            root: root.into(),
            label: label.into(),
            free: Some(free << 30),
            total: Some(total << 30),
        };
        self.drives = [
            drive("C:\\", "", 412, 931),
            drive("D:\\", "Games", 96, 1863),
        ]
        .into_iter()
        .filter_map(shown)
        .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_readers_are_not_shown() {
        let mut d = files::Drive {
            root: "E:\\".into(),
            label: String::new(),
            free: None,
            total: None,
        };
        assert_eq!(shown(d.clone()), None);
        d.free = Some(1 << 30);
        d.total = Some(4 << 30);
        let s = shown(d).unwrap();
        assert_eq!(s.name, "Local Disk (E:)");
        assert_eq!(s.space, "1.00 GB free of 4.00 GB");
        assert!((s.part - 0.75).abs() < 1e-6);
    }
}
