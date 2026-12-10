//! The process that magnifies: a window nobody sees takes [`Command`]s, and a
//! [`Magnifier`] does as they say. It ends when nothing is enlarged and no colors are
//! filtered any more.

use crow_config::magnifier::{self as config, Filter};
use crow_win32::hotkey::{HotKey, Mods};
use crow_win32::magnify::{self, Colors, Command, Lens, Look, Magnifier};
use crow_win32::msg::{self, WM_ENDSESSION, WM_HOTKEY, WM_TIMER};
use crow_win32::{
    Hwnd, Msg, Win, Window, WindowClass, WindowHandler, WindowKind, WindowOptions, dpi,
};

/// Posted to the Magnifier's window: how much is enlarged, in percent (100: not at all).
pub const STATE: &str = "CrowShell.Magnifier.State";

/// Ends the process once the view has glided back.
const T_END: usize = 1;

const K_INVERT: usize = 1;
const K_FULL: usize = 2;
const K_LENS: usize = 3;
const K_OFF: usize = 4;
const K_PLAIN: usize = 5;
const K_PLAIN_TOO: usize = 6;

struct Engine {
    settings: config::Magnifier,
    /// Percent; 100: not enlarged.
    now: u32,
    magnifier: Option<Magnifier>,
    keys: Vec<HotKey>,
    /// Which shortcuts there are now: for what is enlarged, for filtered colors.
    keys_for: (bool, bool),
    message: u32,
    state: u32,
    /// A check: nothing on the screen changes.
    blind: bool,
}

/// First `a`, then `b`.
fn compose(a: &Colors, b: &Colors) -> Colors {
    std::array::from_fn(|n| {
        let (i, j) = (n / 5, n % 5);
        (0..5).map(|k| a[i * 5 + k] * b[k * 5 + j]).sum()
    })
}

/// What the settings come to, at `now` percent. `unit`: pixels of a DIP.
fn look(s: &config::Magnifier, now: u32, unit: f32) -> Look {
    let inverted = config::colors(Filter::Inverted, 1.0);
    let on = now > 100;
    let filter = s.screen_colors();
    let side = (200.0 + s.lens_size as f32 * 6.0) * unit;
    Look {
        zoom: now as f32 / 100.0,
        lens: s.lens.then_some(Lens {
            width: (side * if s.round { 1.0 } else { 1.5 }) as i32,
            height: side as i32,
            round: s.round,
        }),
        centered: s.centered,
        typing: s.typing,
        smooth: s.smooth && crow_win32::access::animations(),
        screen: if s.inverted && on && !s.lens {
            compose(&filter, &inverted)
        } else {
            filter
        },
        through: if s.inverted { inverted } else { magnify::PLAIN },
    }
}

impl Engine {
    fn command(&mut self, win: Win, c: Command) {
        match c {
            Command::In | Command::Out => {
                // Settings may have written it since.
                self.settings = config::Magnifier::load();
                self.now = self.settings.stepped(self.now, c == Command::In);
                if self.now > 100 && self.now != self.settings.zoom {
                    self.settings.zoom = self.now;
                    self.save();
                }
            }
            Command::Off => self.now = 100,
            Command::Reload => {
                self.settings = config::Magnifier::load();
                if self.now > 100 {
                    self.now = self.settings.zoom;
                }
            }
            Command::Ask => {}
        }
        self.apply(win);
    }

    fn save(&self) {
        if let Err(e) = self.settings.save() {
            eprintln!("magnifier settings not saved: {e}");
        }
    }

    fn apply(&mut self, win: Win) {
        let on = self.now > 100;
        let unit = dpi::system_dpi() as f32 / 96.0;
        let look = look(&self.settings, self.now, unit);
        match &self.magnifier {
            Some(m) => m.set(look),
            None if self.blind => {}
            None if on || self.settings.filter_on => match Magnifier::start(look) {
                Ok(m) => self.magnifier = Some(m),
                Err(e) => {
                    eprintln!("can't magnify: {e}");
                    self.now = 100;
                    self.settings.filter_on = false;
                }
            },
            None => {}
        }
        self.arm_keys(win);
        if let Some(h) = Hwnd::find_by_class(crate::CLASS) {
            h.post(self.state, self.now as usize, 0);
        }
        win.kill_timer(T_END);
        if self.now <= 100 && !self.settings.filter_on {
            win.set_timer(T_END, if look.smooth { 500 } else { 30 });
        }
    }

    /// The shortcuts that make sense now. (Win+Plus, Win+Minus and Win+Esc are the dock's.)
    fn arm_keys(&mut self, win: Win) {
        let want = (self.now > 100, self.settings.filter_on);
        if want == self.keys_for || self.blind {
            return;
        }
        self.keys_for = want;
        self.keys.clear();
        let ctrl_alt = Mods {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        let win_key = Mods {
            win: true,
            ..Default::default()
        };
        let mut keys = Vec::new();
        if want.0 {
            keys.push((K_INVERT, ctrl_alt, u32::from(b'I')));
            keys.push((K_FULL, ctrl_alt, u32::from(b'F')));
            keys.push((K_LENS, ctrl_alt, u32::from(b'L')));
            keys.push((K_OFF, win_key, 0x1B));
        }
        if want.1 {
            let ctrl_win = Mods {
                ctrl: true,
                ..win_key
            };
            let all = Mods {
                shift: true,
                ..ctrl_alt
            };
            keys.push((K_PLAIN, ctrl_win, u32::from(b'C')));
            keys.push((K_PLAIN_TOO, all, u32::from(b'C')));
        }
        for (id, mods, key) in keys {
            match HotKey::register(win, id as i32, mods, key) {
                Ok(k) => self.keys.push(k),
                Err(e) => eprintln!("shortcut {id} is taken: {e}"),
            }
        }
    }

    fn key(&mut self, win: Win, id: usize) {
        if id == K_OFF {
            return self.command(win, Command::Off);
        }
        self.settings = config::Magnifier::load();
        match id {
            K_INVERT => self.settings.inverted = !self.settings.inverted,
            K_FULL => self.settings.lens = false,
            K_LENS => self.settings.lens = true,
            K_PLAIN | K_PLAIN_TOO => self.settings.filter_on = false,
            _ => return,
        }
        self.save();
        self.apply(win);
    }
}

impl WindowHandler for Engine {
    fn on_message(&mut self, win: Win, m: Msg) -> Option<isize> {
        match m.id {
            id if id == self.message && id != 0 => {
                self.command(win, Command::from_wparam(m.wparam)?);
            }
            WM_HOTKEY => self.key(win, m.wparam),
            WM_TIMER => {
                win.kill_timer(T_END);
                if self.now <= 100 && !self.settings.filter_on {
                    msg::post_quit(0);
                }
            }
            WM_ENDSESSION if m.wparam != 0 => {
                // Right away: Windows need not wait for what comes after.
                self.magnifier = None;
                msg::post_quit(0);
            }
            msg::WM_CLOSE => msg::post_quit(0),
            _ => return None,
        }
        Some(0)
    }
}

/// Does `first`, and stays as long as there is something to do. Where another process
/// magnifies already, that one is told instead.
pub fn run(first: Command) -> crow_win32::Result<()> {
    if magnify::tell(first) {
        return Ok(());
    }
    // One is enough, also when two are started in the same moment.
    let Some(_only) = crow_win32::process::Only::one("Local\\CrowShell.Magnifier", 0) else {
        std::thread::sleep(std::time::Duration::from_millis(300));
        magnify::tell(first);
        return Ok(());
    };
    let settings = config::Magnifier::load();
    let blind = std::env::var_os("CROWSHELL_TEST_MONITOR").is_some();
    let wanted = first == Command::In || settings.filter_on;
    if !wanted {
        // Nothing to do, but to put right what a crash may have left.
        if first == Command::Off && !blind {
            magnify::restore();
        }
        return Ok(());
    }
    // Panics abort; the hook runs before.
    std::panic::set_hook(Box::new(|what| {
        magnify::reset();
        eprintln!("{what}");
    }));
    let class = WindowClass::register(magnify::CLASS)?;
    let opts = WindowOptions {
        title: "Magnifier".into(),
        kind: WindowKind::Popup,
        width_dips: 1.0,
        height_dips: 1.0,
        no_redirection_bitmap: false,
    };
    let message = msg::register(magnify::MESSAGE);
    let engine = Engine {
        settings,
        now: 100,
        magnifier: None,
        keys: Vec::new(),
        keys_for: (false, false),
        message,
        state: msg::register(STATE),
        blind,
    };
    let window = Window::create(&class, &opts, Box::new(engine))?;
    window.win().post(message, first as usize, 0);
    msg::run_message_loop();
    drop(window); // and with it the magnifier: everything goes back
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverted_twice_is_plain() {
        let i = config::colors(Filter::Inverted, 1.0);
        let p = compose(&i, &i);
        for (a, b) in p.iter().zip(magnify::PLAIN) {
            assert!((a - b).abs() < 1e-5);
        }
        assert_eq!(compose(&magnify::PLAIN, &i), i);
    }

    #[test]
    fn looks() {
        let mut s = config::Magnifier {
            inverted: true,
            ..Default::default()
        };
        let i = config::colors(Filter::Inverted, 1.0);
        // Inverting is for what is enlarged.
        assert_eq!(look(&s, 100, 1.0).screen, magnify::PLAIN);
        let full = look(&s, 300, 1.0);
        assert_eq!((full.screen, full.zoom, full.lens), (i, 3.0, None));
        s.lens = true;
        let l = look(&s, 300, 2.0);
        assert_eq!((l.screen, l.through), (magnify::PLAIN, i));
        let lens = l.lens.unwrap();
        assert!(lens.round && lens.width == lens.height);
        // A filter is for everything, always.
        s.filter_on = true;
        assert_ne!(look(&s, 100, 1.0).screen, magnify::PLAIN);
    }
}
