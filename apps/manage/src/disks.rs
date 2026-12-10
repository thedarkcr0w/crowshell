//! Disks: what Disk Management shows, and how the disks are doing. Each disk with its
//! partitions drawn to scale; a volume's name and letter can be changed. Formatting and
//! partitioning stay with Windows.

use crow_render::{Color, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, GREEN, MUTED, PURPLE, RED, TEXT};
use crow_win32::Win;
use crow_win32::disks::{self, Disk, Kind as PartKind, Part, Style, Volume};
use crow_win32::msg::{VK_ESCAPE, VK_RETURN};

use crate::kit::{
    self, Armed, Cx, Field, GAP, Id, Kind, Note, PANE_W, Pane, Typed, Ui, Worker, button,
};
use crate::{Page, Tool};

const CTL: u16 = 30;
const C_REFRESH: usize = 0;
const C_OLD: usize = 1;
const C_RENAME: usize = 2;
const C_LETTER: usize = 3;
const C_OPEN: usize = 4;
const C_COPY: usize = 5;
const C_FIELD: usize = 6;
const C_SAVE: usize = 7;
const C_CANCEL: usize = 8;
const DISK: u16 = 31;
/// Number: 1000 times the disk's, plus the partition's, by their places in the lists.
const PART: u16 = 32;
const LETTER: u16 = 33;

const CARD_H: f32 = 148.0;

enum Reply {
    List(Vec<Disk>),
    Done(Note),
}

/// What is being changed about the selected volume.
enum Edit {
    Name(Field),
    Letter(Vec<char>),
}

pub struct Disks {
    worker: Worker<Reply>,
    list: Vec<Disk>,
    first: bool,
    /// Place of the selected disk, and partition of it.
    selected: Option<(usize, Option<usize>)>,
    edit: Option<Edit>,
    scroll: f32,
    area: Rect,
    pane: Pane,
    armed: Armed,
    note: Option<Note>,
}

fn color(k: PartKind) -> Color {
    match k {
        PartKind::Data => ACCENT,
        PartKind::Efi => PURPLE,
        PartKind::Recovery => AMBER,
        PartKind::Linux => GREEN,
        PartKind::Free | PartKind::Reserved | PartKind::Other => MUTED,
    }
}

fn part_name(p: &Part) -> String {
    let Some(v) = &p.volume else {
        return match p.kind {
            PartKind::Free => "Free space".into(),
            PartKind::Efi => "EFI system".into(),
            PartKind::Reserved => "Reserved".into(),
            PartKind::Recovery => "Recovery".into(),
            PartKind::Linux => "Linux".into(),
            _ => format!("Partition {}", p.number),
        };
    };
    match (v.letter(), v.label.as_str()) {
        (Some(l), "") if v.fs.is_empty() => format!("{l}: (cannot be read)"),
        (Some(l), "") => format!("{l}: Local disk"),
        (Some(l), n) => format!("{l}: {n}"),
        (None, "") => match p.kind {
            PartKind::Data => format!("Partition {}", p.number),
            PartKind::Efi => "EFI system".into(),
            PartKind::Recovery => "Recovery".into(),
            _ => format!("Partition {}", p.number),
        },
        (None, n) => n.into(),
    }
}

/// How a disk is doing, short: for its card.
fn health_words(d: &Disk) -> (String, Color) {
    let h = &d.health;
    let (words, color) = match h.trouble().len() {
        0 if !h.known() => (String::new(), MUTED),
        0 => ("Healthy".to_string(), GREEN),
        _ => ("Needs attention".to_string(), RED),
    };
    match h.temperature {
        Some(t) if words.is_empty() => (format!("{t} °C"), color),
        Some(t) => (format!("{words}, {t} °C"), color),
        None => (words, color),
    }
}

/// "NVMe, no moving parts, 1.8 TB".
fn disk_words(d: &Disk) -> String {
    let mut s = format!("Disk {}, {}", d.number, d.bus);
    match d.ssd {
        Some(true) => s.push_str(" SSD"),
        Some(false) => s.push_str(" hard disk"),
        None => {}
    }
    s.push_str(&format!(", {}", kit::size(d.size)));
    if d.removable {
        s.push_str(", removable");
    }
    s
}

/// Thousands told apart: "12 345".
fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

/// Widths of a bar's parts: to scale, but none too narrow to see (pure; unit tested).
fn widths(sizes: &[u64], room: f32, least: f32, gap: f32) -> Vec<f32> {
    let n = sizes.len() as f32;
    let room = (room - gap * (n - 1.0)).max(n * 4.0);
    let least = least.min(room / n.max(1.0));
    let mut out = vec![0.0; sizes.len()];
    let mut wide: Vec<usize> = (0..sizes.len()).collect();
    let mut left = room;
    // Take out those that would be too narrow until the rest can be drawn to scale.
    loop {
        let total: f64 = wide.iter().map(|&i| sizes[i] as f64).sum();
        let scale = if total > 0.0 {
            left as f64 / total
        } else {
            0.0
        };
        let narrow = wide
            .iter()
            .position(|&i| (sizes[i] as f64 * scale) < least as f64);
        match narrow {
            Some(k) if wide.len() > 1 => {
                out[wide.remove(k)] = least;
                left -= least;
            }
            _ => {
                for &i in &wide {
                    out[i] = (sizes[i] as f64 * scale) as f32;
                }
                return out;
            }
        }
    }
}

impl Disks {
    pub fn new() -> Self {
        Self {
            worker: Worker::new(),
            list: Vec::new(),
            first: true,
            selected: None,
            edit: None,
            scroll: 0.0,
            area: Rect::default(),
            pane: Pane::default(),
            armed: Armed::default(),
            note: None,
        }
    }

    fn disk(&self) -> Option<&Disk> {
        self.list.get(self.selected?.0)
    }

    fn part(&self) -> Option<&Part> {
        self.disk()?.parts.get(self.selected?.1?)
    }

    fn volume(&self) -> Option<&Volume> {
        self.part()?.volume.as_ref()
    }

    fn select(&mut self, disk: usize, part: Option<usize>) {
        if self.selected != Some((disk, part)) {
            self.edit = None;
            self.armed.clear();
        }
        self.selected = Some((disk, part));
        self.show_selected();
    }

    fn show_selected(&mut self) {
        let Some(d) = self.disk().cloned() else {
            return;
        };
        let on = |glyph, label, id| button(Some(glyph), label, Id::Ctl(CTL, id), Kind::Normal);
        let mut p;
        if let Some(part) = self.part().cloned() {
            p = Pane::new(part_name(&part), format!("On {}", d.name));
            p.fact("Kind", part.kind.label());
            p.fact("Size", kit::size(part.size));
            if let Some(v) = &part.volume {
                if v.fs.is_empty() {
                    p.status = Some((
                        MUTED,
                        "Windows cannot read it: it may be locked or not formatted.".into(),
                    ));
                }
                p.fact("File system", v.fs.clone());
                if v.total > 0 {
                    let used = v.total.saturating_sub(v.free);
                    let pc = used as f64 * 100.0 / v.total as f64;
                    p.fact("Used", format!("{} ({pc:.0} %)", kit::size(used)));
                    p.fact("Free", kit::size(v.free));
                }
                p.fact("Reached as", v.paths.join("\n"));
                if v.system {
                    p.status = Some((GREEN, "Windows runs from it.".into()));
                }
                p.fact("Volume", v.id.clone());
            }
            p.fact("Starts at", kit::size(part.offset));
            if let Some(v) = &part.volume {
                if v.letter().is_some() {
                    p.buttons.push(on('\u{E838}', "Open", C_OPEN));
                }
                if !v.fs.is_empty() && part.kind == PartKind::Data {
                    p.buttons.push(on('\u{E8AC}', "Rename", C_RENAME));
                    if !v.system {
                        p.buttons.push(on('\u{E8B7}', "Change letter", C_LETTER));
                    }
                }
            }
        } else {
            p = Pane::new(d.name.clone(), disk_words(&d));
            let trouble = d.health.trouble();
            p.status = Some(if !trouble.is_empty() {
                (RED, trouble.join(" "))
            } else if d.health.known() {
                (GREEN, "It says it is well.".into())
            } else {
                (MUTED, "It does not say how it is doing.".into())
            });
            if let Some(t) = d.health.temperature {
                let warm = match d.health.warm {
                    Some(w) => format!(" (should stay under {w} °C)"),
                    None => String::new(),
                };
                p.fact("Temperature", format!("{t} °C{warm}"));
            }
            if let Some(n) = &d.health.nvme {
                p.fact(
                    "Life used",
                    format!("{} %, {} % of its spare blocks left", n.used, n.spare),
                );
                p.fact("Written so far", kit::size(n.written));
                p.fact("Read so far", kit::size(n.read));
                p.fact(
                    "Switched on",
                    format!("{} hours, {} times", number(n.hours), number(n.starts)),
                );
                p.fact(
                    "Lost power suddenly",
                    format!("{} times", number(n.unsafe_shutdowns)),
                );
                p.fact("Data errors", number(n.errors));
            }
            p.fact(
                "Partitions",
                match d.style {
                    Style::Gpt => "GPT",
                    Style::Mbr => "MBR (old style)",
                    Style::Raw => "None: the disk is not set up",
                },
            );
            p.fact("Serial number", d.serial.clone());
        }
        p.buttons.push(on('\u{E8C8}', "Copy", C_COPY));
        self.pane.show(p);
    }

    /// Changes the selected volume on a worker, then reads the disks again.
    fn change(
        &mut self,
        win: Option<Win>,
        did: String,
        could_not: &'static str,
        f: impl FnOnce(&Volume) -> crow_win32::Result<()> + Send + 'static,
    ) {
        let Some(v) = self.volume().cloned() else {
            return;
        };
        self.edit = None;
        self.worker.run(win, move |send| {
            send(Reply::Done(match f(&v) {
                Ok(()) => Note::Info(did),
                Err(e) => Note::failed(could_not, &e),
            }));
            send(Reply::List(disks::list()));
        });
    }

    fn save_name(&mut self, win: Option<Win>) {
        let Some(Edit::Name(f)) = &self.edit else {
            return;
        };
        let name = f.text.trim().to_string();
        let did = if name.is_empty() {
            "The volume has no name now.".into()
        } else {
            format!("The volume is called {name} now.")
        };
        self.change(win, did, "Can't rename it", move |v| {
            disks::set_label(v, &name)
        });
    }

    fn pick_letter(&mut self, c: char, win: Option<Win>) {
        if !self.armed.press(&format!("letter {c}"), 2) {
            return;
        }
        let did = format!("Its letter is {c} now.");
        self.change(win, did, "Can't change the letter", move |v| {
            disks::set_letter(v, c)
        });
    }

    /// One disk: name, how it is doing, and its partitions.
    fn draw_disk(&self, ui: &mut Ui<'_, '_>, i: usize, r: Rect) {
        let d = &self.list[i];
        let st = ui.st;
        let id = Id::Ctl(DISK, i);
        let chosen = self.selected == Some((i, None));
        ui.c.fill_round_rect(r, 12.0, if ui.hot(id) { CARD_HOVER } else { CARD });
        let border = if chosen { ACCENT } else { BORDER };
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, border, 1.0);
        ui.hit(r, id);
        let g = Rect::new(r.x + 16.0, r.y + 14.0, 36.0, 36.0);
        ui.c.fill_round_rect(g, 10.0, ACCENT.with_alpha(0.18));
        let glyph = match d.bus {
            "USB" => '\u{E88E}',
            "Memory card" => '\u{E7F1}',
            _ => '\u{EDA2}',
        };
        ui.glyph(glyph, &st.glyph, g, ACCENT);
        let (words, tint) = health_words(d);
        let w = ui.width(&words, &st.body) + 4.0;
        let at = Rect::new(r.right() - 18.0 - w, r.y + 14.0, w, 36.0);
        ui.text(&words, &st.body_r, at, tint);
        if !words.is_empty() {
            ui.c.fill_ellipse(at.x - 10.0, at.y + 18.0, 4.0, 4.0, tint);
        }
        let tx = g.right() + 14.0;
        let tw = at.x - tx - 24.0;
        let at = Rect::new(tx, r.y + 12.0, tw, 22.0);
        ui.text(&d.name, &st.strong, at, TEXT);
        let at = Rect::new(tx, r.y + 33.0, tw, 18.0);
        ui.text(&disk_words(d), &st.small, at, MUTED);

        let bar = Rect::new(r.x + 16.0, r.y + 64.0, r.w - 32.0, 68.0);
        if d.parts.is_empty() {
            ui.c.fill_round_rect(bar, 8.0, Color::rgba(255, 255, 255, 0.04));
            let t = if d.size == 0 {
                "Nothing is inserted."
            } else {
                "Not set up: it has no partitions Windows knows."
            };
            ui.text(t, &st.small_c, bar, MUTED);
            return;
        }
        let sizes: Vec<u64> = d.parts.iter().map(|p| p.size).collect();
        let mut x = bar.x;
        for (k, (p, w)) in d
            .parts
            .iter()
            .zip(widths(&sizes, bar.w, 22.0, 3.0))
            .enumerate()
        {
            let b = Rect::new(x, bar.y, w, bar.h);
            x += w + 3.0;
            let id = Id::Ctl(PART, i * 1000 + k);
            let tint = color(p.kind);
            let free = p.kind == PartKind::Free;
            let a = if ui.hot(id) { 0.30 } else { 0.18 };
            ui.c.fill_round_rect(b, 6.0, tint.with_alpha(if free { a * 0.25 } else { a }));
            // How full it is, from the bottom.
            if let Some(v) = p.volume.as_ref().filter(|v| v.total > 0) {
                let share = 1.0 - v.free as f32 / v.total as f32;
                let full = if share > 0.95 {
                    RED
                } else if share > 0.85 {
                    AMBER
                } else {
                    tint
                };
                let line = Rect::new(b.x + 6.0, b.bottom() - 10.0, (b.w - 12.0).max(0.0), 4.0);
                if b.w > 60.0 {
                    let dark = Color::rgba(0, 0, 0, 0.35);
                    ui.c.fill_round_rect(line, 2.0, dark);
                    let used = Rect::new(line.x, line.y, line.w * share, 4.0);
                    ui.c.fill_round_rect(used, 2.0, full);
                }
            }
            if self.selected == Some((i, Some(k))) {
                ui.c.stroke_round_rect(b.inset(0.75, 0.75), 5.5, ACCENT, 1.5);
            }
            ui.hit(b, id);
            if b.w > 70.0 {
                let at = |dy| Rect::new(b.x + 10.0, b.y + dy, b.w - 16.0, 18.0);
                let name = if free { MUTED } else { TEXT };
                ui.text(&part_name(p), &st.body, at(9.0), name);
                let mut sub = kit::size(p.size);
                if let Some(v) = p.volume.as_ref().filter(|v| v.total > 0 && b.w > 150.0) {
                    sub.push_str(&format!(", {} free", kit::size(v.free)));
                }
                ui.text(&sub, &st.small, at(29.0), MUTED);
            }
        }
    }

    fn draw_edit(&mut self, ui: &mut Ui<'_, '_>, r: Rect) {
        ui.c.fill_round_rect(r, 12.0, CARD);
        ui.c.stroke_round_rect(r.inset(0.5, 0.5), 11.5, ACCENT, 1.0);
        let st = ui.st;
        let (x, w) = (r.x + 16.0, r.w - 32.0);
        let armed = &self.armed;
        match &mut self.edit {
            Some(Edit::Name(f)) => {
                let at = Rect::new(x, r.y + 12.0, w, 22.0);
                ui.text("Name of the volume", &st.strong, at, TEXT);
                let at = Rect::new(x, r.y + 42.0, w, 34.0);
                f.draw(ui, at, Id::Ctl(CTL, C_FIELD), true, None, "No name");
                let y = r.bottom() - 44.0;
                let on = |label, id, kind| button(None, label, Id::Ctl(CTL, id), kind);
                let list = [
                    on("Cancel", C_CANCEL, Kind::Normal),
                    on("Rename", C_SAVE, Kind::Primary),
                ];
                ui.buttons_right(x + w, y, 32.0, &list);
            }
            Some(Edit::Letter(free)) => {
                let at = Rect::new(x, r.y + 12.0, w, 22.0);
                ui.text("New drive letter", &st.strong, at, TEXT);
                let warn = free
                    .iter()
                    .find(|c| armed.level(&format!("letter {c}")) > 0);
                let text = match warn {
                    Some(c) => format!("Click {c} again to change it."),
                    None => "Programs that use the old letter will not find their files.".into(),
                };
                let tint = if warn.is_some() { AMBER } else { MUTED };
                let at = Rect::new(x, r.y + 34.0, w, 18.0);
                ui.text(&text, &st.small, at, tint);
                for (i, c) in free.iter().enumerate() {
                    let (col, row) = (i % 8, i / 8);
                    let at = Rect::new(
                        x + col as f32 * 41.0,
                        r.y + 62.0 + row as f32 * 38.0,
                        36.0,
                        32.0,
                    );
                    let kind = if warn == Some(c) {
                        Kind::Danger
                    } else {
                        Kind::Normal
                    };
                    ui.button(at, &button(None, c.to_string(), Id::Ctl(LETTER, i), kind));
                }
            }
            None => {}
        }
    }
}

impl Tool for Disks {
    fn refresh(&mut self, win: Option<Win>) {
        self.worker
            .run(win, |send| send(Reply::List(disks::list())));
    }

    fn poll(&mut self, _win: Option<Win>) {
        for r in self.worker.poll() {
            match r {
                Reply::List(list) => {
                    self.first = false;
                    self.list = list;
                    // What was selected may be gone.
                    if let Some((d, p)) = self.selected {
                        let parts = self.list.get(d).map(|d| d.parts.len());
                        match parts {
                            None => self.selected = None,
                            Some(n) if p.is_some_and(|p| p >= n) => self.selected = Some((d, None)),
                            _ => {}
                        }
                    } else if !self.list.is_empty() {
                        // The disk Windows is on.
                        let of_windows = |d: &Disk| {
                            let mut all = d.parts.iter().filter_map(|p| p.volume.as_ref());
                            all.any(|v| v.system)
                        };
                        let at = self.list.iter().position(of_windows);
                        self.selected = Some((at.unwrap_or(0), None));
                    }
                    self.show_selected();
                }
                Reply::Done(n) => self.note = Some(n),
            }
        }
    }

    fn busy(&self) -> bool {
        self.worker.busy()
    }

    fn draw(&mut self, ui: &mut Ui<'_, '_>, page: Page) {
        let on = |glyph, label, id| button(Some(glyph), label, Id::Ctl(CTL, id), Kind::Normal);
        let buttons = [
            on('\u{E72C}', "Refresh", C_REFRESH),
            on('\u{E8A7}', "Format or partition", C_OLD),
        ];
        let bar = page.bar;
        ui.buttons_right(bar.right(), bar.y, bar.h, &buttons);

        let b = page.body;
        let list = Rect::new(b.x, b.y, b.w - PANE_W - GAP, b.h);
        let mut pane = Rect::new(list.right() + GAP, b.y, PANE_W, b.h);
        self.area = list;
        if self.first {
            ui.empty(list, "Reading the disks…");
        }
        let content = self.list.len() as f32 * (CARD_H + GAP);
        self.scroll = self.scroll.clamp(0.0, (content - list.h).max(0.0));
        ui.clip(list, |ui| {
            for i in 0..self.list.len() {
                let y = list.y + i as f32 * (CARD_H + GAP) - self.scroll;
                if y < list.bottom() && y + CARD_H > list.y {
                    let wide = list.w - if content > list.h { 12.0 } else { 0.0 };
                    self.draw_disk(ui, i, Rect::new(list.x, y, wide, CARD_H));
                }
            }
        });
        ui.scrollbar(list, self.scroll, content);

        let edit_h = match &self.edit {
            None => 0.0,
            Some(Edit::Name(_)) => 136.0,
            Some(Edit::Letter(free)) => 72.0 + free.len().div_ceil(8) as f32 * 38.0,
        };
        if edit_h > 0.0 {
            let at = Rect::new(pane.x, pane.bottom() - edit_h, pane.w, edit_h);
            self.draw_edit(ui, at);
            pane.h -= edit_h + GAP;
        }
        if self.selected.is_some() {
            self.pane.draw(ui, pane);
        } else {
            Pane::draw_empty(ui, pane, "Select a disk or a part of it.");
        }
    }

    fn click(&mut self, id: Id, cx: &Cx<'_>) {
        match id {
            Id::Ctl(DISK, i) => self.select(i, None),
            Id::Ctl(PART, n) => self.select(n / 1000, Some(n % 1000)),
            Id::Ctl(LETTER, i) => {
                let c = match &self.edit {
                    Some(Edit::Letter(free)) => free.get(i).copied(),
                    _ => None,
                };
                if let Some(c) = c {
                    self.pick_letter(c, cx.win);
                }
            }
            Id::Ctl(CTL, C_REFRESH) => self.refresh(cx.win),
            Id::Ctl(CTL, C_OLD) => {
                if let Err(e) = crow_win32::shell::console("diskmgmt.msc") {
                    self.note = Some(Note::failed("Can't open Disk Management", &e));
                }
            }
            Id::Ctl(CTL, C_RENAME) => {
                if let Some(v) = self.volume() {
                    let mut f = Field::with(&v.label);
                    f.select_all();
                    self.edit = Some(Edit::Name(f));
                }
            }
            Id::Ctl(CTL, C_LETTER) => self.edit = Some(Edit::Letter(disks::free_letters())),
            Id::Ctl(CTL, C_OPEN) => {
                let path = self.volume().and_then(|v| v.paths.first().cloned());
                if let Some(p) = path
                    && let Err(e) = kit::open_folder(&p)
                {
                    self.note = Some(Note::Bad(e));
                }
            }
            Id::Ctl(CTL, C_COPY) => self.note = self.pane.copy(cx),
            Id::Ctl(CTL, C_FIELD) => {
                if let Some(Edit::Name(f)) = &mut self.edit {
                    f.click(cx);
                }
            }
            Id::Ctl(CTL, C_SAVE) => self.save_name(cx.win),
            Id::Ctl(CTL, C_CANCEL) => self.edit = None,
            _ => {}
        }
    }

    fn key(&mut self, vk: u16, _ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if vk == VK_ESCAPE.0 && self.edit.is_some() {
            self.edit = None;
            return true;
        }
        let Some(Edit::Name(f)) = &mut self.edit else {
            return false;
        };
        if vk == VK_RETURN.0 {
            self.save_name(cx.win);
            return true;
        }
        f.key(vk, shift) != Typed::No
    }

    fn char(&mut self, c: char, cx: &Cx<'_>) -> bool {
        match &mut self.edit {
            // NTFS allows 32 characters.
            Some(Edit::Name(f)) if c.is_control() || f.text.chars().count() < 32 => {
                f.char(c, cx.win) != Typed::No
            }
            _ => false,
        }
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        if !self.pane.wheel(notches, x, y) && self.area.contains(x, y) {
            self.scroll -= notches * 80.0;
        }
    }

    fn footer(&self) -> String {
        if self.first {
            return String::new();
        }
        format!(
            "{}. Formatting and partitioning stay with Windows' Disk Management.",
            kit::count(self.list.len(), "disk", "disks")
        )
    }

    fn note(&mut self) -> &mut Option<Note> {
        &mut self.note
    }

    fn waiting(&self) -> bool {
        self.armed.waiting()
    }

    fn pane_text(&self, line: Option<usize>) -> Option<String> {
        match line {
            Some(i) => self.pane.facts.get(i).map(|f| f.1.clone()),
            None => Some(self.pane.as_text()),
        }
    }

    fn demo(&mut self) {
        if std::env::var_os("CROWSHELL_SNAPSHOT_EDIT").is_some() {
            let at = self.list.iter().enumerate().find_map(|(i, d)| {
                let p = d.parts.iter().position(|p| {
                    p.volume
                        .as_ref()
                        .is_some_and(|v| v.letter().is_some() && !v.system)
                })?;
                Some((i, p))
            });
            if let Some((d, p)) = at {
                self.select(d, Some(p));
                self.edit = Some(Edit::Letter(disks::free_letters()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_fill_their_room() {
        let w = widths(&[100, 1, 899], 506.0, 20.0, 3.0);
        assert_eq!(w[1], 20.0);
        assert!((w.iter().sum::<f32>() - 500.0).abs() < 0.1);
        assert!(w[2] > w[0]);
        assert!(widths(&[0, 0], 100.0, 20.0, 0.0).iter().all(|w| *w >= 0.0));
        assert!(widths(&[], 100.0, 20.0, 0.0).is_empty());
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(number(5), "5");
        assert_eq!(number(12345), "12\u{2009}345");
        assert_eq!(number(1234567), "1\u{2009}234\u{2009}567");
    }
}
