//! A picture on the desktop, in a frame or without one; an animated one moves while it can
//! be seen.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use crow_render::{AnimationFrame, Canvas, Color, Image, Pixels, Rect, Renderer};

use crate::gadget::{Cx, Gadget, Kit, Look, Seen, TOLD, Type, black, white, work};
use crate::options::Control;
use crate::pictures::{self, Scene};
use crate::store::Opts;

const LOADED: u32 = TOLD;
const T_NEXT: usize = 1;
const T_LOOK: usize = 2;
/// The most frames of an animation kept, and the most pixels of all of them.
const FRAMES: usize = 400;
const PIXELS: usize = 60_000_000;

const KINDS: &[(&str, &str)] = &[
    (
        "Pictures",
        "*.jpg;*.jpeg;*.png;*.gif;*.bmp;*.webp;*.heic;*.tif;*.tiff",
    ),
    ("All files", "*.*"),
];

enum Loaded {
    Still(Pixels),
    Moving(Vec<(Pixels, u32)>),
    Nothing,
}

pub struct Picture {
    path: Option<PathBuf>,
    size: (f32, f32),
    frame: &'static str,
    round: f32,
    all: Vec<(Image, u32)>,
    at: usize,
    loading: Option<Receiver<Loaded>>,
    failed: bool,
    sample: bool,
}

fn load(path: &Path, size: (u32, u32)) -> Loaded {
    let Ok(r) = Renderer::new() else {
        return Loaded::Nothing;
    };
    let gif = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("gif") || e.eq_ignore_ascii_case("webp"));
    if gif && let Ok(Some(frames)) = r.decode_animation(&path.to_string_lossy()) {
        let mut v = Vec::new();
        let mut total = 0;
        for AnimationFrame { pixels, ms } in frames.into_iter().take(FRAMES) {
            let cut = pictures::cut(&pixels, size);
            let small = match cut.width > size.0 && size.0 > 0 {
                true => r.resized(&cut, size.0, size.1, true).unwrap_or(cut),
                false => cut,
            };
            total += (small.width * small.height) as usize;
            if total > PIXELS {
                break;
            }
            v.push((small, ms.max(20)));
        }
        if v.len() > 1 {
            return Loaded::Moving(v);
        }
    }
    match pictures::cover(path, size) {
        Some(p) => Loaded::Still(p),
        None => Loaded::Nothing,
    }
}

impl Picture {
    pub fn new(_kit: &Kit, opts: &Opts) -> Self {
        let mut p = Self {
            path: None,
            size: (320.0, 220.0),
            frame: "",
            round: 14.0,
            all: Vec::new(),
            at: 0,
            loading: None,
            failed: false,
            sample: false,
        };
        p.read(opts);
        p
    }

    fn read(&mut self, opts: &Opts) {
        self.path = opts.get("path").map(PathBuf::from);
        let n = |k: &str, usual: f32| opts.number(k).unwrap_or(usual).clamp(48.0, 4000.0);
        self.size = (n("w", 320.0), n("h", 220.0));
        self.frame = match opts.get("frame") {
            Some("paper") => "paper",
            Some("none") => "none",
            _ => "",
        };
        self.round = opts.number("round").unwrap_or(14.0).clamp(0.0, 400.0);
    }

    /// Where the picture is.
    fn inside(&self) -> Rect {
        let (w, h) = self.size;
        match self.frame {
            "paper" => Rect::new(10.0, 10.0, w - 20.0, h - 44.0),
            _ => Rect::new(0.0, 0.0, w, h),
        }
    }

    fn fetch(&mut self, cx: &Cx<'_>) {
        let Some(path) = self.path.clone() else {
            self.all.clear();
            return;
        };
        let r = self.inside();
        let size = (
            (r.w * cx.scale).round().max(1.0) as u32,
            (r.h * cx.scale).round().max(1.0) as u32,
        );
        self.loading = Some(work(cx.win, LOADED, move || load(&path, size)));
    }

    /// The next frame's time; not while nobody sees it.
    fn arm(&mut self, cx: &mut Cx<'_>) {
        cx.win.kill_timer(T_NEXT);
        if self.all.len() < 2 {
            return;
        }
        match cx.seen() {
            Seen::Yes => {
                cx.set_paused(false);
                cx.win.set_timer(T_NEXT, self.all[self.at].1);
            }
            Seen::Covered => {
                cx.set_paused(true);
                cx.win.set_timer(T_LOOK, 10_000);
            }
            Seen::Off => cx.win.kill_timer(T_LOOK),
        }
    }
}

impl Gadget for Picture {
    fn size(&self) -> (f32, f32) {
        self.size
    }

    fn draw(&self, c: &mut Canvas<'_>, kit: &Kit, _look: Look) {
        let (w, h) = self.size;
        let all = Rect::new(0.0, 0.0, w, h);
        let r = self.inside();
        let radius = match self.frame {
            "paper" => 2.0,
            _ => self.round,
        };
        match self.frame {
            "paper" => {
                c.shadow(all, 3.0, 4.0, 16.0, black(0.42));
                c.fill_round_rect(all, 3.0, Color::rgba(250, 248, 243, 1.0));
            }
            "none" => {}
            _ => c.shadow(all, radius, 4.0, 18.0, black(0.42)),
        }
        match self.all.get(self.at) {
            Some((i, _)) => c.fill_round_rect_image_cover(i, r, radius),
            None if self.sample => Scene::Dusk.draw(c, r),
            None => {
                c.fill_round_rect(r, radius, Color::rgba(26, 28, 34, 0.86));
                let says = match (self.failed, self.path.is_some()) {
                    (true, _) => "This picture can\u{2019}t be shown",
                    (_, true) => "",
                    _ => "Double-click to choose a picture",
                };
                kit.text(c, says, Type::text(13.0).center(), r, white(0.75));
            }
        }
        if self.frame.is_empty() {
            let edge = r.inset(0.5, 0.5);
            c.stroke_round_rect(edge, (radius - 0.5).max(0.0), white(0.14), 1.0);
        }
    }

    fn start(&mut self, cx: &mut Cx<'_>) {
        self.fetch(cx);
    }

    fn told(&mut self, cx: &mut Cx<'_>, _msg: u32) {
        let Some(l) = self.loading.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.loading = None;
        let image = |p: &Pixels| cx.kit.r.image_from_pixels(p, 96.0).ok();
        self.at = 0;
        self.failed = false;
        self.all = match l {
            Loaded::Still(p) => image(&p).map(|i| (i, 0)).into_iter().collect(),
            Loaded::Moving(v) => v
                .iter()
                .filter_map(|(p, ms)| Some((image(p)?, *ms)))
                .collect(),
            Loaded::Nothing => {
                self.failed = true;
                Vec::new()
            }
        };
        self.arm(cx);
        cx.redraw = true;
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: usize) {
        cx.win.kill_timer(id);
        if id == T_NEXT && !self.all.is_empty() {
            self.at = (self.at + 1) % self.all.len();
            cx.redraw = true;
        }
        self.arm(cx);
    }

    fn wake(&mut self, cx: &mut Cx<'_>) {
        self.arm(cx);
    }

    fn double_click(&mut self, cx: &mut Cx<'_>, _hit: Option<u32>) {
        match &self.path {
            Some(p) => {
                if let Err(e) = crow_win32::shell::open(&p.to_string_lossy()) {
                    eprintln!("{} not opened: {e}", p.display());
                }
            }
            None => cx.open_options(),
        }
    }

    fn free_size(&self) -> Option<((f32, f32), (f32, f32))> {
        Some(((48.0, 48.0), (4000.0, 4000.0)))
    }

    fn resize(&mut self, cx: &mut Cx<'_>, w: f32, h: f32) {
        self.size = (w.round(), h.round());
        cx.opts.set("w", self.size.0.to_string());
        cx.opts.set("h", self.size.1.to_string());
        cx.redraw = true;
    }

    fn controls(&self, _opts: &Opts) -> Vec<Control> {
        let mut v = vec![
            Control::File {
                key: "path",
                label: "Picture",
                kinds: KINDS,
            },
            Control::choice(
                "frame",
                "Frame",
                &[("", "Shadow"), ("paper", "Paper"), ("none", "None")],
            ),
        ];
        if self.frame != "paper" {
            v.push(Control::Slider {
                key: "round",
                label: "Corners",
                range: (0.0, 120.0, 2.0),
                usual: 14.0,
                unit: "",
            });
        }
        for (key, label, usual) in [("w", "Width", 320.0), ("h", "Height", 220.0)] {
            v.push(Control::Slider {
                key,
                label,
                range: (80.0, 1200.0, 10.0),
                usual,
                unit: "",
            });
        }
        v
    }

    fn reload(&mut self, cx: &mut Cx<'_>) {
        self.read(cx.opts);
        self.fetch(cx);
        cx.redraw = true;
    }

    fn show_sample(&mut self, _kit: &Kit) {
        self.sample = true;
    }
}
