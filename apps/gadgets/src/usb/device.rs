//! The thread that speaks to one USB screen (as InfoPanel's send loop): it sends the newest
//! picture as soon as there is one, and the last one again after a while (the screen shows its
//! own logo two or three seconds after the last), until the display is off or the PC locked.
//! A screen that stops answering, fails or can't be opened is opened again a second later,
//! then every three, while it is connected; one that comes is opened when it comes. Which
//! protocol it speaks is its port's ([`Port::wire`]); a picture of another size than the
//! screen's (drawn before its answer said what it is) is not sent.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crow_win32::usbscreen::{Hello, Link, Picture, Refused, Session, Trouble, Wire};
use crow_win32::winusb::{self, Screen};

/// What the thread is told.
pub enum Ask {
    /// The newest picture, as it is sent.
    Frame(Arc<Picture>),
    /// Stop sending (the display is off, the PC locked: the screen shows its logo), or go on.
    Pause(bool),
    /// USB devices came or went, or the PC woke up.
    Devices,
    /// How long after the last picture it is sent again.
    Resend(Duration),
    Quit,
}

/// What the thread says.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Hello(Hello),
    /// Pictures arrive.
    Showing,
    /// How it goes, and whether that is bad news.
    State(String, bool),
}

/// A screen that may be connected.
pub trait Port {
    type Link: Link;
    /// Whether it is connected (nothing is opened to know).
    fn here(&self) -> bool;
    /// The protocol it speaks.
    fn wire(&self) -> Wire;
    fn open(&mut self) -> crow_win32::Result<Self::Link>;
    /// Between opening it and the handshake.
    fn settle(&self) {}
}

/// The real one, by its serial number.
pub struct Real(pub String);

impl Real {
    fn found(&self) -> Option<winusb::Found> {
        winusb::find()
            .into_iter()
            .find(|f| f.serial == self.0 && f.supported())
    }
}

impl Port for Real {
    type Link = Screen;

    fn here(&self) -> bool {
        self.found().is_some()
    }

    fn wire(&self) -> Wire {
        self.found().and_then(|f| f.wire()).unwrap_or_default()
    }

    fn open(&mut self) -> crow_win32::Result<Screen> {
        // Never in a check.
        if cfg!(test) || std::env::var_os("CROWSHELL_TEST_MONITOR").is_some() {
            return Err(winusb::refused("USB screens are not opened in a check"));
        }
        let f = self.found().ok_or_else(crow_win32::Error::empty)?;
        Screen::open(&f)
    }

    fn settle(&self) {
        // As TRCC and InfoPanel, before the handshake.
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// First a second, then three, between tries (InfoPanel's).
const FIRST_TRY: Duration = Duration::from_millis(1000);
const NEXT_TRIES: Duration = Duration::from_millis(3000);

/// Runs until told to quit, or until whoever tells it is gone.
pub fn run<P: Port>(mut port: P, rx: Receiver<Ask>, resend: Duration, say: impl Fn(Said)) {
    let mut d = Device {
        session: None,
        last: None,
        paused: false,
        retry: Some(Instant::now()),
        tries: 0,
        showing: false,
        said: None,
        resend,
    };
    loop {
        let now = Instant::now();
        if d.session.is_none() && !d.paused && d.retry.is_some_and(|t| t <= now) {
            d.connect(&mut port, &say);
        }
        let wait = if d.paused {
            None
        } else if d.session.is_some() {
            d.last.as_ref().map(|_| d.resend)
        } else {
            d.retry.map(|t| t.saturating_duration_since(now))
        };
        let ask = match wait {
            Some(w) => rx.recv_timeout(w),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match ask {
            Ok(Ask::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(Ask::Frame(j)) => {
                d.last = Some(j);
                if !d.paused && d.session.is_some() {
                    d.send(&say);
                }
            }
            Ok(Ask::Pause(p)) => {
                d.paused = p;
                if p {
                    d.state(
                        &say,
                        "Resting while the display is off or the PC is locked",
                        false,
                    );
                } else if d.session.is_some() {
                    d.send(&say);
                } else {
                    d.retry = Some(Instant::now());
                }
            }
            Ok(Ask::Devices) => {
                if d.session.is_some() {
                    if !port.here() {
                        d.session = None;
                        d.retry = None;
                        d.state(
                            &say,
                            "Unplugged: it is drawn on again when it comes back",
                            false,
                        );
                    }
                } else if d.retry.is_none() && port.here() {
                    d.tries = 0;
                    d.retry = Some(Instant::now());
                }
            }
            Ok(Ask::Resend(r)) => d.resend = r,
            Err(RecvTimeoutError::Timeout) => {
                if d.session.is_some() {
                    d.send(&say);
                } else {
                    d.connect(&mut port, &say);
                }
            }
        }
    }
}

struct Device<L> {
    session: Option<Session<L>>,
    last: Option<Arc<Picture>>,
    paused: bool,
    /// When to try to open it; `None`: when it comes.
    retry: Option<Instant>,
    tries: u32,
    /// Pictures arrive, and it was said.
    showing: bool,
    said: Option<(String, bool)>,
    resend: Duration,
}

impl<L: Link> Device<L> {
    fn state(&mut self, say: &impl Fn(Said), text: &str, bad: bool) {
        self.showing = false;
        let now = Some((text.to_string(), bad));
        if self.said != now {
            self.said = now;
            say(Said::State(text.into(), bad));
        }
    }

    fn later(&mut self) {
        self.tries += 1;
        let after = if self.tries <= 1 {
            FIRST_TRY
        } else {
            NEXT_TRIES
        };
        self.retry = Some(Instant::now() + after);
    }

    fn connect<P: Port<Link = L>>(&mut self, port: &mut P, say: &impl Fn(Said)) {
        self.retry = None;
        if !port.here() {
            return self.state(say, "Not connected", false);
        }
        let link = match port.open() {
            Ok(l) => l,
            Err(e) => {
                let text = format!(
                    "Not found, or in use by another app (close Thermalright's TRCC): {}",
                    e.message()
                );
                self.state(say, &text, true);
                return self.later();
            }
        };
        port.settle();
        match Session::start(link, port.wire()) {
            Ok(s) => {
                say(Said::Hello(s.said()));
                self.session = Some(s);
                self.tries = 0;
                self.send(say);
            }
            Err(Trouble::Unknown(h)) => {
                // Left alone until it is plugged in again.
                say(Said::Hello(h));
                self.state(say, &format!("{}: not supported yet", h.name()), true);
            }
            Err(Trouble::Booting) => {
                self.state(say, "It is still starting", false);
                self.tries = self.tries.max(1);
                self.later();
            }
            Err(e) => {
                self.state(say, &format!("It did not work: {e}"), true);
                self.later();
            }
        }
    }

    fn send(&mut self, say: &impl Fn(Said)) {
        let (Some(j), Some(s)) = (&self.last, &mut self.session) else {
            return;
        };
        match s.show(j) {
            Ok(true) => {
                if !self.showing {
                    self.said = None;
                    self.showing = true;
                    say(Said::Showing);
                }
            }
            Ok(false) => {}
            // Drawn for another size before its answer came: the next one will fit.
            Err(Trouble::Refused(Refused::Misfit)) => self.last = None,
            Err(Trouble::Refused(r)) => {
                // Never sent again.
                self.last = None;
                self.state(say, &format!("A picture was not sent: {r}"), true);
            }
            Err(e) => {
                self.session = None;
                self.state(say, &format!("{e}: it is opened again"), true);
                self.later();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crow_win32::usbscreen::{Checked, Format, PACKET, handshake};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::mpsc::channel;

    /// What the fake screen saw, shared with the test.
    #[derive(Default)]
    struct Bench {
        sent: Vec<Vec<u8>>,
        answers: VecDeque<Vec<u8>>,
        opened: u32,
        /// Opening fails so many times more.
        refuse: u32,
    }

    struct FakeLink(Rc<RefCell<Bench>>);

    impl Link for FakeLink {
        fn put(&mut self, what: Checked<'_>) -> crow_win32::Result<()> {
            self.0.borrow_mut().sent.push(what.bytes().to_vec());
            Ok(())
        }

        fn get(&mut self, into: &mut [u8], _ms: u32) -> crow_win32::Result<usize> {
            let Some(a) = self.0.borrow_mut().answers.pop_front() else {
                return Ok(0);
            };
            into[..a.len()].copy_from_slice(&a);
            Ok(a.len())
        }
    }

    struct FakePort(Rc<RefCell<Bench>>);

    impl Port for FakePort {
        type Link = FakeLink;

        fn here(&self) -> bool {
            true
        }

        fn wire(&self) -> crow_win32::usbscreen::Wire {
            crow_win32::usbscreen::Wire::Ly
        }

        fn open(&mut self) -> crow_win32::Result<FakeLink> {
            let mut w = self.0.borrow_mut();
            if w.refuse > 0 {
                w.refuse -= 1;
                return Err(crow_win32::Error::empty());
            }
            w.opened += 1;
            Ok(FakeLink(self.0.clone()))
        }
    }

    /// A picture of the bar's, of `n` bytes.
    fn pic(n: usize) -> Arc<Picture> {
        let mut bytes = vec![7u8; n];
        bytes[..2].copy_from_slice(&[0xFF, 0xD8]);
        Arc::new(Picture {
            width: 1920,
            height: 462,
            format: Format::Jpeg,
            bytes,
        })
    }

    fn reply() -> Vec<u8> {
        let mut r = vec![0u8; PACKET];
        (r[0], r[1], r[8], r[20], r[22]) = (3, 0xFF, 1, 1, 2);
        r
    }

    /// Runs the thread here, with what it is asked queued up front.
    fn run_with(wire: &Rc<RefCell<Bench>>, asks: Vec<Ask>) -> Vec<Said> {
        let (tx, rx) = channel();
        for a in asks {
            tx.send(a).unwrap();
        }
        drop(tx);
        let said = RefCell::new(Vec::new());
        run(FakePort(wire.clone()), rx, Duration::from_millis(5), |s| {
            said.borrow_mut().push(s);
        });
        said.into_inner()
    }

    #[test]
    fn greets_then_shows_the_newest_picture() {
        let wire = Rc::new(RefCell::new(Bench::default()));
        wire.borrow_mut()
            .answers
            .extend([reply(), vec![1], vec![1]]);
        let p = pic(1000);
        // One of another size first (drawn before the answer came): not sent.
        let mut other = (*p).clone();
        other.width = 320;
        let asks = vec![
            Ask::Frame(Arc::new(other)),
            Ask::Frame(p.clone()),
            Ask::Frame(p),
        ];
        let said = run_with(&wire, asks);
        let w = wire.borrow();
        assert_eq!(w.opened, 1);
        assert_eq!(w.sent[0], handshake(crow_win32::usbscreen::Wire::Ly));
        // Two pictures of one write each.
        assert_eq!(w.sent.len(), 3);
        assert!(matches!(said[0], Said::Hello(h) if h.sub == 3));
        assert_eq!(said[1], Said::Showing);
    }

    #[test]
    fn a_silent_screen_is_opened_again() {
        let wire = Rc::new(RefCell::new(Bench::default()));
        wire.borrow_mut().answers.push_back(reply());
        let p = pic(100);
        // Five pictures without an answer; the sixth comes after the screen was opened again.
        let mut asks: Vec<Ask> = (0..5).map(|_| Ask::Frame(p.clone())).collect();
        asks.push(Ask::Pause(true)); // nothing is tried while paused
        let said = run_with(&wire, asks);
        let w = wire.borrow();
        assert_eq!(w.opened, 1);
        assert_eq!(w.sent.len(), 1 + 5);
        assert!(
            said.iter()
                .any(|s| matches!(s, Said::State(t, true) if t.contains("opened again")))
        );
        assert!(matches!(said.last(), Some(Said::State(t, false)) if t.starts_with("Resting")));
    }

    #[test]
    fn a_screen_in_use_is_tried_again_later() {
        let wire = Rc::new(RefCell::new(Bench::default()));
        wire.borrow_mut().refuse = 1;
        wire.borrow_mut().answers.push_back(reply());
        let (tx, rx) = channel();
        let w2 = wire.clone();
        let said = RefCell::new(Vec::new());
        // The thread waits a second before the second try; a picture sent meanwhile waits too.
        tx.send(Ask::Frame(pic(10))).unwrap();
        let started = Instant::now();
        let quit_after = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1300));
            let _ = tx.send(Ask::Quit);
        });
        run(FakePort(w2), rx, Duration::from_millis(400), |s| {
            said.borrow_mut().push(s);
        });
        quit_after.join().unwrap();
        let said = said.into_inner();
        assert!(matches!(&said[0], Said::State(t, true) if t.contains("in use by another app")));
        assert!(matches!(said[1], Said::Hello(_)));
        assert_eq!(wire.borrow().opened, 1);
        assert!(started.elapsed() >= FIRST_TRY);
    }
}
