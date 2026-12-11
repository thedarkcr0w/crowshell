//! Disks: what Disk Management shows, and how the disks are doing. Each disk with its
//! partitions drawn to scale; a volume's name and letter can be changed. Partitions can be
//! formatted, made, resized and deleted (`crow_win32::partition`, which refuses what the PC
//! needs), behind a form that wants the drive's name typed and two clicks where something is
//! lost (`disk_forms.rs`). Disk images become drives (`crow_win32::diskimage`).

use std::time::Duration;

use crow_render::{Color, Rect};
use crow_theme::window::{BORDER, CARD, CARD_HOVER};
use crow_theme::{ACCENT, AMBER, GREEN, MUTED, PURPLE, RED, TEXT};
use crow_win32::Win;
use crow_win32::diskimage;
use crow_win32::disks::{self, Disk, Kind as PartKind, Part, Style, Volume};
use crow_win32::filesapp::{self, Pick, Picker};
use crow_win32::msg::{VK_ESCAPE, VK_RETURN};
use crow_win32::partition::{self, Target};

use crate::disk_forms::{Form, Ids, What};
use crate::kit::{
    self, Armed, Cx, Field, GAP, Id, Kind, Note, PANE_W, Pane, Typed, Ui, Worker, button,
};
use crate::{Page, Tool};

const CTL: u16 = 30;
const C_REFRESH: usize = 0;
const C_IMAGE: usize = 1;
const C_RENAME: usize = 2;
const C_LETTER: usize = 3;
const C_OPEN: usize = 4;
const C_COPY: usize = 5;
const C_FIELD: usize = 6;
const C_SAVE: usize = 7;
const C_CANCEL: usize = 8;
const C_GO: usize = 9;
const C_FULL: usize = 10;
const C_NEW_IMAGE: usize = 11;
const C_FORMAT: usize = 12;
const C_DELETE: usize = 13;
const C_RESIZE: usize = 14;
const C_MAKE: usize = 15;
const C_SET_UP: usize = 16;
const C_TAKE_OUT: usize = 17;
const DISK: u16 = 31;
/// Number: 1000 times the disk's, plus the partition's, by their places in the lists.
const PART: u16 = 32;
const LETTER: u16 = 33;
const FIELD: u16 = 34;
const FS: u16 = 35;

const FORM_IDS: Ids = Ids {
    field: FIELD,
    fs: FS,
    full: Id::Ctl(CTL, C_FULL),
    go: Id::Ctl(CTL, C_GO),
    cancel: Id::Ctl(CTL, C_CANCEL),
};

const CARD_H: f32 = 148.0;

enum Reply {
    List(Vec<Disk>),
    Done(Note),
    /// How small and large a partition can be.
    Limits(Target, Result<(u64, u64), String>),
}

/// What is being changed about the selected volume.
enum Edit {
    Name(Field),
    Letter(Vec<char>),
    Form(Form),
}

/// Place of a disk in the list, and of a partition in it.
type Place = (usize, Option<usize>);

pub struct Disks {
    worker: Worker<Reply>,
    list: Vec<Disk>,
    first: bool,
    selected: Option<Place>,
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

/// What is typed to be sure about a drive: its name, or its letter.
fn word(p: &Part) -> String {
    match &p.volume {
        Some(v) if !v.label.trim().is_empty() => v.label.trim().to_string(),
        Some(v) if v.letter().is_some() => format!("{}:", v.letter().unwrap_or('?')),
        _ => format!("Partition {}", p.number),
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
            out.push(',');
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

/// Where what was at `at` of the list before is now: what is there by then may be another.
/// (Pure; unit tested.)
fn again(before: &[Disk], now: &[Disk], at: Place) -> Option<Place> {
    let old = before.get(at.0)?;
    let disk = now
        .iter()
        .position(|d| d.number == old.number && d.name == old.name && d.serial == old.serial)?;
    let part = at.1.and_then(|p| old.parts.get(p)).and_then(|old| {
        let id = |p: &Part| p.volume.as_ref().map(|v| v.id.clone());
        now[disk].parts.iter().position(|p| {
            p.offset == old.offset && (id(p) == id(old) || id(p).is_none() || id(old).is_none())
        })
    });
    Some((disk, part))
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
                    p.fact("Used", format!("{} ({pc:.0}%)", kit::size(used)));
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
            match partition::why_not(&d, &part) {
                _ if part.kind == PartKind::Free => {
                    if d.style != Style::Raw && partition::most(&part) > 0 {
                        p.buttons.push(on('\u{E710}', "New partition", C_MAKE));
                    }
                }
                Some(why) => {
                    p.fact("Can't be formatted or deleted", why);
                    if part.volume.as_ref().is_some_and(|v| v.system) {
                        p.buttons.push(on('\u{E740}', "Resize", C_RESIZE));
                    }
                }
                None => {
                    if part.volume.is_some() {
                        p.buttons.push(on('\u{E740}', "Resize", C_RESIZE));
                        p.buttons.push(on('\u{E75C}', "Format", C_FORMAT));
                    }
                    p.buttons.push(on('\u{E74D}', "Delete", C_DELETE));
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
                    format!("{}%, {}% of its spare blocks left", n.used, n.spare),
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
            if d.style == Style::Raw && d.size > 0 && d.parts.is_empty() {
                p.buttons.push(self.armed.button(
                    '\u{E710}',
                    "Set it up",
                    &["Really set it up?"],
                    "set up",
                    Id::Ctl(CTL, C_SET_UP),
                ));
            }
            if d.bus == "Virtual disk" {
                p.buttons.push(on('\u{F847}', "Take it out", C_TAKE_OUT));
            }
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
        self.worker.act(win, move |send| {
            send(Reply::Done(match f(&v) {
                Ok(()) => Note::Info(did),
                Err(e) => Note::failed(could_not, &e),
            }));
            send(Reply::List(disks::list()));
        });
    }

    /// Whether the rights a change needs are there; says so otherwise.
    fn allowed(&mut self, what: &str) -> bool {
        let yes = crow_win32::elevation::elevated();
        if !yes {
            let text = format!("{what} needs administrator rights.");
            self.note = Some(Note::Admin(text));
        }
        yes
    }

    /// Does something on a worker, then reads the disks again.
    fn run(
        &mut self,
        win: Option<Win>,
        doing: &str,
        did: &'static str,
        could_not: &'static str,
        f: impl FnOnce() -> Result<bool, String> + Send + 'static,
    ) {
        self.edit = None;
        self.armed.clear();
        self.note = Some(Note::Info(doing.into()));
        self.worker.act(win, move |send| {
            let note = match f() {
                Ok(true) => Note::Info(did.into()),
                Ok(false) => Note::Info("Nothing was changed.".into()),
                Err(e) => Note::Bad(format!("{could_not}: {e}")),
            };
            send(Reply::Done(note));
            send(Reply::List(disks::list()));
        });
    }

    /// Opens the form for what is selected.
    fn ask(&mut self, what: What, win: Option<Win>) {
        let (Some(d), Some(p)) = (self.disk().cloned(), self.part().cloned()) else {
            return;
        };
        let t = Target::part(&d, &p);
        let (name, word) = (part_name(&p), word(&p));
        let form = match what {
            What::Format => {
                let label = p.volume.map(|v| v.label).unwrap_or_default();
                Form::format(t, &name, &label, &word)
            }
            What::Delete => Form::delete(t, &name, &word),
            What::New => Form::make(t, partition::most(&p)),
            What::Image => Form::image(),
            What::Resize => {
                self.note = Some(Note::Info("Looking how far it can go\u{2026}".into()));
                self.worker.run(win, move |send| {
                    let limits = partition::limits(&t);
                    send(Reply::Limits(t, limits));
                });
                return;
            }
        };
        self.armed.clear();
        self.edit = Some(Edit::Form(form));
    }

    /// The form is filled in: does what it is for, after the last click.
    fn go(&mut self, win: Option<Win>) {
        let Some(Edit::Form(f)) = &self.edit else {
            return;
        };
        if !f.press(&mut self.armed) {
            return;
        }
        let (what, target) = (f.what, f.target.clone());
        let (name, size, fs, full) = (f.name(), f.size().unwrap_or(0), f.file_system(), f.full);
        match (what, target) {
            (What::Format, Some(t)) => self.run(
                win,
                "Formatting\u{2026}",
                "It is formatted.",
                "Can't format it",
                move || partition::format(&t, fs, &name, full).map(|()| true),
            ),
            (What::Delete, Some(t)) => self.run(
                win,
                "Deleting the partition\u{2026}",
                "The partition is gone.",
                "Can't delete it",
                move || partition::delete(&t).map(|()| true),
            ),
            (What::Resize, Some(t)) => self.run(
                win,
                "Resizing; this can take a while\u{2026}",
                "It has its new size.",
                "Can't resize it",
                move || partition::resize(&t, size).map(|()| true),
            ),
            (What::New, Some(t)) => self.run(
                win,
                "Making the partition\u{2026}",
                "The partition is there.",
                "Can't make it",
                move || partition::create(&t, size, fs, &name).map(|()| true),
            ),
            (What::Image, _) => self.run(
                win,
                "Choose where the file goes\u{2026}",
                "The virtual disk is there. Select it to set it up.",
                "Can't make it",
                move || new_image(size),
            ),
            _ => {}
        }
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
            Some(Edit::Form(f)) => f.draw(ui, r, armed, FORM_IDS),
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

/// Lets the user choose a disk image, and makes it a drive. Worker threads only.
fn open_image() -> Result<bool, String> {
    let picker = Picker {
        what: Pick::File,
        title: "Choose a disk image".into(),
        filters: vec![("Disk images".into(), "*.iso;*.img;*.vhd;*.vhdx".into())],
        ..Default::default()
    };
    let chosen = filesapp::pick(&picker).map_err(|e| e.to_string())?;
    let Some(path) = chosen.first().map(|p| p.to_string_lossy().into_owned()) else {
        return Ok(false);
    };
    diskimage::attach(&path, false).map_err(|e| match crow_win32::elevation::denied(&e) {
        true => "a virtual disk needs administrator rights".into(),
        false => e.message(),
    })?;
    diskimage::letters(&path, Duration::from_secs(5));
    Ok(true)
}

/// Lets the user say where a virtual disk goes, makes it and makes it a drive. Worker
/// threads only.
fn new_image(size: u64) -> Result<bool, String> {
    let picker = Picker {
        what: Pick::Save,
        title: "Where the virtual disk goes".into(),
        filters: vec![("Virtual disks".into(), "*.vhdx".into())],
        name: "Virtual disk.vhdx".into(),
        ..Default::default()
    };
    let chosen = filesapp::pick(&picker).map_err(|e| e.to_string())?;
    let Some(mut path) = chosen.into_iter().next() else {
        return Ok(false);
    };
    path.set_extension("vhdx");
    if path.exists() {
        return Err("there is a file of that name already".into());
    }
    let path = path.to_string_lossy().into_owned();
    diskimage::create(&path, size).map_err(|e| e.message())?;
    diskimage::attach(&path, false).map_err(|e| e.message())?;
    Ok(true)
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
                    let before = std::mem::replace(&mut self.list, list);
                    // The same disk and part as before, wherever they are in the list now.
                    let same = self.selected.and_then(|at| again(&before, &self.list, at));
                    let part = |s: Option<Place>| s.map(|s| s.1.is_some());
                    if part(same) != part(self.selected) {
                        // A name or a letter must not go to another one. (A form knows itself
                        // what it is for.)
                        self.armed.clear();
                        if !matches!(self.edit, Some(Edit::Form(_))) {
                            self.edit = None;
                        }
                    }
                    self.selected = same;
                    self.first = false;
                    if same.is_none() && !self.list.is_empty() {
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
                Reply::Limits(t, Ok(limits)) => {
                    self.note = None;
                    // Unless something else was selected in the meantime.
                    let now = self.disk().zip(self.part());
                    let now = now.filter(|(d, p)| Target::part(d, p) == t);
                    if let Some((name, size)) = now.map(|(_, p)| (part_name(p), p.size)) {
                        self.edit = Some(Edit::Form(Form::resize(t, &name, size, limits)));
                    }
                }
                Reply::Limits(_, Err(e)) => {
                    self.note = Some(Note::Bad(format!("It can't be resized: {e}")));
                }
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
            on('\u{E958}', "Open a disk image", C_IMAGE),
            on('\u{E710}', "New virtual disk", C_NEW_IMAGE),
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
            Some(Edit::Form(f)) => f.height(ui, pane.w).min(pane.h - 120.0),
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
            Id::Ctl(CTL, C_IMAGE) => self.run(
                cx.win,
                "Choose a disk image\u{2026}",
                "The image is a drive now.",
                "Can't open it",
                open_image,
            ),
            Id::Ctl(CTL, C_NEW_IMAGE) => {
                if self.allowed("A virtual disk") {
                    self.armed.clear();
                    self.edit = Some(Edit::Form(Form::image()));
                }
            }
            Id::Ctl(CTL, C_FORMAT) => {
                if self.allowed("Formatting") {
                    self.ask(What::Format, cx.win);
                }
            }
            Id::Ctl(CTL, C_DELETE) => {
                if self.allowed("Deleting a partition") {
                    self.ask(What::Delete, cx.win);
                }
            }
            Id::Ctl(CTL, C_RESIZE) => {
                if self.allowed("Resizing") {
                    self.ask(What::Resize, cx.win);
                }
            }
            Id::Ctl(CTL, C_MAKE) => {
                if self.allowed("A new partition") {
                    self.ask(What::New, cx.win);
                }
            }
            Id::Ctl(CTL, C_SET_UP) => {
                if self.allowed("Setting up a disk")
                    && self.armed.press("set up", 2)
                    && let Some(t) = self.disk().map(Target::disk)
                {
                    self.run(
                        cx.win,
                        "Setting up the disk\u{2026}",
                        "The disk is set up.",
                        "Can't set it up",
                        move || partition::initialize(&t).map(|()| true),
                    );
                }
                self.show_selected();
            }
            Id::Ctl(CTL, C_TAKE_OUT) => {
                if let Some(n) = self.disk().map(|d| d.number)
                    && self.allowed("Taking out a virtual disk")
                {
                    self.run(
                        cx.win,
                        "Taking it out\u{2026}",
                        "The virtual disk was taken out; its file stays.",
                        "Can't take it out",
                        move || {
                            let file = diskimage::file_behind(n)
                                .ok_or("Windows doesn't say which file it is")?;
                            diskimage::detach(&file).map_err(|e| e.message())?;
                            Ok(true)
                        },
                    );
                }
            }
            Id::Ctl(CTL, C_GO) => self.go(cx.win),
            Id::Ctl(CTL, C_FULL) => {
                if let Some(Edit::Form(f)) = &mut self.edit {
                    f.full = !f.full;
                }
            }
            Id::Ctl(FIELD, i) => {
                if let Some(Edit::Form(f)) = &mut self.edit {
                    f.click_field(i, cx);
                }
            }
            Id::Ctl(FS, i) => {
                if let Some(Edit::Form(f)) = &mut self.edit {
                    f.fs = i;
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

    fn typing(&self) -> Option<Id> {
        match &self.edit {
            Some(Edit::Form(f)) => Some(Id::Ctl(FIELD, f.focus())),
            Some(Edit::Name(_)) => Some(Id::Ctl(CTL, C_FIELD)),
            _ => None,
        }
    }

    fn key(&mut self, vk: u16, _ctrl: bool, shift: bool, cx: &Cx<'_>) -> bool {
        if vk == VK_ESCAPE.0 && self.edit.is_some() {
            self.edit = None;
            return true;
        }
        if let Some(Edit::Form(f)) = &mut self.edit {
            return f.key(vk, shift);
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
            Some(Edit::Form(f)) => f.char(c, cx.win),
            // NTFS allows 32 characters.
            Some(Edit::Name(f)) if c.is_control() || f.text.chars().count() < 32 => {
                f.char(c, cx.win) != Typed::No
            }
            _ => false,
        }
    }

    fn wheel(&mut self, notches: f32, x: f32, y: f32) {
        if !self.pane.wheel(notches, x, y) && self.area.contains(x, y) {
            self.scroll -= crow_win32::wheel::by(notches, 80.0, self.area.h);
        }
    }

    fn footer(&self) -> String {
        if self.first {
            return String::new();
        }
        let n = kit::count(self.list.len(), "disk", "disks");
        match self.selected {
            Some((_, Some(_))) => n,
            _ => format!("{n}. Select a part of one to change it."),
        }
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
        // CROWSHELL_SNAPSHOT_FORM: the form before a drive is formatted (nothing is done).
        if std::env::var_os("CROWSHELL_SNAPSHOT_FORM").is_some() {
            let at = self.list.iter().enumerate().find_map(|(i, d)| {
                let p = d
                    .parts
                    .iter()
                    .position(|p| p.volume.is_some() && partition::why_not(d, p).is_none())?;
                Some((i, p))
            });
            if let Some((d, p)) = at {
                self.select(d, Some(p));
                self.ask(What::Format, None);
            }
            return;
        }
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
    fn what_is_selected_stays_so_when_disks_come_and_go() {
        let part = |offset: u64, volume: &str| Part {
            number: 1,
            offset,
            size: 100,
            kind: PartKind::Data,
            volume: (!volume.is_empty()).then(|| Volume {
                id: volume.into(),
                paths: Vec::new(),
                label: String::new(),
                fs: "NTFS".into(),
                free: 0,
                total: 0,
                system: false,
            }),
        };
        let disk = |number, serial: &str, parts| Disk {
            number,
            name: "Maker Model".into(),
            serial: serial.into(),
            bus: "USB",
            ssd: None,
            removable: false,
            size: 1000,
            style: Style::Gpt,
            parts,
            health: Default::default(),
        };
        let a = disk(0, "a", vec![part(10, "v1"), part(200, "v2")]);
        let b = disk(2, "b", vec![part(10, "v3")]);
        let before = [a.clone(), b.clone()];
        // Another disk comes between them; a partition goes.
        let c = disk(1, "c", vec![part(10, "v4")]);
        let now = [a.clone(), c.clone(), b.clone()];
        assert_eq!(again(&before, &now, (1, Some(0))), Some((2, Some(0))));
        assert_eq!(again(&before, &now, (1, None)), Some((2, None)));
        let mut less = a.clone();
        less.parts.remove(0);
        assert_eq!(again(&before, &[less], (0, Some(1))), Some((0, Some(0))));
        // Unplugged, or another under its number: not that one.
        assert_eq!(again(&before, &[a.clone(), c], (1, Some(0))), None);
        let other = disk(2, "x", vec![part(10, "v3")]);
        assert_eq!(again(&before, &[a.clone(), other], (1, Some(0))), None);
        let mut other = b.clone();
        other.parts[0] = part(10, "v9");
        assert_eq!(again(&before, &[a, other], (1, Some(0))), Some((1, None)));
    }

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
        assert_eq!(number(12345), "12,345");
        assert_eq!(number(1234567), "1,234,567");
    }
}
