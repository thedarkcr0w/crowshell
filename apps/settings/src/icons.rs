//! Icons of files: read on a thread that is there only while some are wanted (the shell takes
//! 2 to 10 ms for each), drawn once they came. Without a window (a snapshot) they are waited
//! for.

use std::cell::{Cell, Ref, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crow_render::{Image, Pixels, Renderer};
use crow_win32::Win;

thread_local! {
    static WINDOW: Cell<Option<Win>> = const { Cell::new(None) };
}

/// The window icons are drawn in.
pub fn drawn_in(win: Win) {
    WINDOW.set(Some(win));
}

struct Found {
    file: String,
    pixels: Option<Pixels>,
}

#[derive(Default)]
struct Queue {
    files: VecDeque<String>,
    /// A thread is at it.
    running: bool,
}

fn lock(q: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(PoisonError::into_inner)
}

type Images = HashMap<String, Option<Image>>;

/// Icons `size` pixels square.
pub struct Icons {
    size: u32,
    /// Not their icons: the pictures that are in the files, no larger than that.
    pictures: bool,
    /// `None`: there is none, or it was asked for and isn't there yet.
    images: RefCell<Images>,
    /// So many aren't there yet.
    coming: Cell<usize>,
    queue: Arc<Mutex<Queue>>,
    tx: Sender<Found>,
    rx: Receiver<Found>,
}

impl Icons {
    pub fn new(size: u32) -> Self {
        let (tx, rx) = channel();
        Self {
            size,
            pictures: false,
            images: Default::default(),
            coming: Cell::new(0),
            queue: Default::default(),
            tx,
            rx,
        }
    }

    /// Pictures, made small.
    pub fn pictures(size: u32) -> Self {
        let mut i = Self::new(size);
        i.pictures = true;
        i
    }

    /// Has none any more, until they are drawn again.
    pub fn clear(&mut self) {
        let mut i = Self::new(self.size);
        i.pictures = self.pictures;
        *self = i;
    }

    /// Another size from now on.
    pub fn resize(&mut self, size: u32) {
        if self.size != size {
            *self = Self::new(size);
        }
    }

    /// Whether some are still being read.
    pub fn coming(&self) -> bool {
        self.coming.get() > 0
    }

    /// The icons that are there.
    pub fn images(&self) -> Ref<'_, Images> {
        self.images.borrow()
    }

    /// Calls `f` with the icon of a file, if it is there; otherwise the window is drawn again
    /// when it is.
    pub fn with(&self, r: &Renderer, file: &str, f: impl FnOnce(&Image)) {
        self.want(r, file);
        if let Some(Some(i)) = self.images().get(file) {
            f(i);
        }
    }

    /// Has an icon read, if it wasn't.
    pub fn want(&self, r: &Renderer, file: &str) {
        let image = |p: Pixels| r.image_from_pixels(&p, 96.0).ok();
        let mut images = self.images.borrow_mut();
        for found in self.rx.try_iter() {
            images.insert(found.file, found.pixels.and_then(image));
            self.coming.update(|n| n.saturating_sub(1));
        }
        if images.contains_key(file) {
            return;
        }
        let pointer = pointer(file);
        let now = match WINDOW.get() {
            // A pointer is made by this thread, at once.
            _ if pointer => {
                crow_win32::pointers::load(file, 32).and_then(|icon| r.image_from_icon(&icon).ok())
            }
            None => read(file, self.size, self.pictures).and_then(image),
            Some(win) => {
                self.ask(win, file);
                None
            }
        };
        images.insert(file.into(), now);
    }

    fn ask(&self, win: Win, file: &str) {
        self.coming.update(|n| n + 1);
        let mut q = lock(&self.queue);
        q.files.push_back(file.into());
        if q.running {
            return;
        }
        let (queue, tx) = (self.queue.clone(), self.tx.clone());
        let (size, pictures) = (self.size, self.pictures);
        let thread = std::thread::Builder::new().name("icons".into());
        q.running = thread
            .spawn(move || {
                let _com = crow_win32::com::init_sta();
                loop {
                    let file = {
                        let mut q = lock(&queue);
                        match q.files.pop_front() {
                            Some(f) => f,
                            None => {
                                q.running = false;
                                return;
                            }
                        }
                    };
                    let pixels = read(&file, size, pictures);
                    if tx.send(Found { file, pixels }).is_ok() {
                        win.invalidate();
                    }
                }
            })
            .is_ok();
    }

    /// Lets go of the copies made for drawing.
    pub fn release(&self) {
        self.images().values().flatten().for_each(Image::release);
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        lock(&self.queue).files.clear();
    }
}

fn pointer(file: &str) -> bool {
    let name = file.to_lowercase();
    name.ends_with(".cur") || name.ends_with(".ani")
}

fn read(file: &str, size: u32, picture: bool) -> Option<Pixels> {
    let b = match picture || file.to_lowercase().ends_with(".png") {
        true => crow_win32::files::thumbnail(file, size)?, // of a Store app
        false => crow_win32::files::icon(file, size)?,
    };
    Some(Pixels {
        width: b.width,
        height: b.height,
        data: b.data,
    })
}
