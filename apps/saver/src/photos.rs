//! Photos: the pictures of a folder, one fading into the next, each slowly coming closer.

use std::sync::mpsc::{Receiver, Sender, channel};

use crow_render::stage::{Draw, Gpu, Picture, Shader, Stage};
use crow_render::{Pixels, Renderer, Result};
use std::rc::Rc;

use crate::math::Dice;
use crate::styles::{Style, World, full};

const FADE: f32 = 1.4;
const MOST: usize = 4000;

/// A picture being shown.
struct Shown {
    picture: Picture,
    since: f32,
    /// Where it drifts to.
    to: (f32, f32),
}

pub struct Photos {
    gpu: Rc<Gpu>,
    shader: Shader,
    empty: Shader,
    /// What to decode next; dropping it ends the worker.
    wish: Sender<()>,
    come: Receiver<Pixels>,
    now: Option<Shown>,
    next: Option<Shown>,
    ready: Option<Pixels>,
    seconds: f32,
    dice: Dice,
}

/// The pictures of the folder, in the order they are shown.
fn list(folder: &str, shuffle: bool, dice: &mut Dice) -> Vec<String> {
    let folder = match folder.is_empty() {
        true => {
            crow_win32::files::known_folder(crow_win32::files::Known::Pictures).unwrap_or_default()
        }
        false => folder.to_string(),
    };
    let mut all = crow_win32::personalize::pictures(&[folder], MOST);
    if shuffle {
        for i in (1..all.len()).rev() {
            all.swap(i, dice.below(i + 1));
        }
    }
    all
}

impl Photos {
    pub fn new(w: &World<'_>) -> Result<Self> {
        let (wish, wished) = channel::<()>();
        let (send, come) = channel();
        let mut dice = w.dice();
        let (folder, shuffle) = (w.saver.folder.clone(), w.saver.shuffle);
        let seed = w.seed;
        // As sharp as the screen is, but no bigger.
        let max = (w.size.0.min(5120), w.size.1.min(2880));
        let _ = std::thread::Builder::new()
            .name("photos".into())
            .spawn(move || {
                let _com = crow_win32::com::init_mta();
                let Ok(r) = Renderer::new() else { return };
                let all = list(&folder, shuffle, &mut Dice::new(seed));
                let mut failed = 0;
                for path in all.iter().cycle() {
                    if failed > all.len() {
                        return; // none of them can be read
                    }
                    match r.decode_photo(path, max, 0) {
                        Ok(p) => {
                            failed = 0;
                            if wished.recv().is_err() || send.send(p.pixels).is_err() {
                                return;
                            }
                        }
                        Err(_) => failed += 1,
                    }
                }
            });
        let _ = (wish.send(()), dice.below(2));
        Ok(Self {
            gpu: w.gpu.clone(),
            shader: full!(w.gpu, "photos")?,
            empty: full!(w.gpu, "backdrop")?,
            wish,
            come,
            now: None,
            next: None,
            ready: None,
            seconds: w.saver.photo_seconds as f32,
            dice,
        })
    }

    fn show(&mut self, p: &Pixels, t: f32) -> Option<Shown> {
        Some(Shown {
            picture: self.gpu.picture(p).ok()?,
            since: t,
            to: (
                self.dice.range(-0.012, 0.012),
                self.dice.range(-0.012, 0.012),
            ),
        })
    }
}

impl Style for Photos {
    fn frame(&mut self, stage: &mut Stage, t: f32, _: f32) {
        if self.ready.is_none() {
            self.ready = self.come.try_recv().ok();
        }
        // The old one has gone when the new one is there.
        if self.next.as_ref().is_some_and(|n| t - n.since >= FADE) {
            self.now = self.next.take();
        }
        let over = match &self.now {
            Some(s) => self.next.is_none() && t - s.since >= self.seconds,
            None => self.next.is_none(),
        };
        if over && let Some(p) = self.ready.take() {
            self.next = self.show(&p, t);
            let _ = self.wish.send(());
        }
        let place = |s: &Shown| {
            let k = (t - s.since) / (self.seconds + FADE);
            let (w, h) = s.picture.size;
            [
                w as f32 / h.max(1) as f32,
                1.0 + 0.05 * k,
                s.to.0 * k,
                s.to.1 * k,
            ]
        };
        stage.draw(None, |s| {
            let (a, b) = match (&self.now, &self.next) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) => (a, a),
                (None, Some(b)) => (b, b),
                (None, None) => {
                    let dark = [0.0, 0.0, 0.0, 0.0, 0.02, 0.02, 0.025];
                    let d = Draw {
                        uniforms: &dark,
                        ..Default::default()
                    };
                    s.draw(&self.empty, &d);
                    return;
                }
            };
            let far = ((t - b.since) / FADE).min(1.0);
            let mut u = vec![s.aspect(), far, 0.0, 0.0];
            u.extend(place(a));
            u.extend(place(b));
            s.draw(
                &self.shader,
                &Draw {
                    uniforms: &u,
                    pictures: &[&a.picture, &b.picture],
                    ..Default::default()
                },
            );
        });
    }
}
