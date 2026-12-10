//! Several desktops of windows: which desktop each window is on, and what is done to change
//! that. The bookkeeping only; windows are hidden and shown through a [`World`], so it can be
//! tried without touching any. [`crate::multitask`] is what the user sees of it.
//!
//! Windows' own virtual desktops are Explorer's. Here a desktop is left by hiding its windows
//! (`SW_HIDE`) and shown by showing the same ones again. What could go wrong, and what is done
//! about it:
//!
//! - **A hidden window must never be lost.** Before a window is hidden it is written into a
//!   ledger on disk (its handle, its process and when that began, its class). The dock's end,
//!   the next start after a crash, the supervisor and `crowshell --show-windows` show what is
//!   in there. Where the ledger can't be written, nothing is hidden.
//! - **A window an app hid itself is never shown**: only what was visible when its desktop was
//!   left is hidden and noted. (An app that closes its own window to the tray *while* its
//!   desktop is away can't be told from one that doesn't: that window comes back.)
//! - Minimized windows are left alone: they are out of sight already, and only noted.
//! - Dialogs and other windows a window owns go with it; menus and tooltips don't.
//! - A window that fills a display (a game, a film) stays where it is, on every desktop: games
//!   take it badly to be hidden. So does one that doesn't answer, and one that refuses (it
//!   runs as an administrator and the dock doesn't).
//! - A window that shows itself while its desktop is away is wanted here, and is here then.
//! - With one desktop nothing is ever touched.

use std::collections::HashSet;

use crow_win32::Hwnd;

/// A window, so that it is not mistaken for a later one with the same handle.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Who {
    pub hwnd: Hwnd,
    pub pid: u32,
    /// When its process began.
    pub started: u64,
    pub class: String,
}

impl Who {
    fn to_line(&self) -> String {
        let class = self.class.replace(['\r', '\n'], " ");
        format!(
            "{} {} {} {class}\n",
            self.hwnd.to_param(),
            self.pid,
            self.started
        )
    }

    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.splitn(4, ' ');
        let hwnd = Hwnd::from_param(parts.next()?.parse().ok()?)?;
        Some(Self {
            hwnd,
            pid: parts.next()?.parse().ok()?,
            started: parts.next()?.parse().ok()?,
            class: parts.next()?.to_string(),
        })
    }
}

/// An app's window and the dialogs and such that belong to it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Group {
    pub main: Hwnd,
    pub owned: Vec<Hwnd>,
    pub minimized: bool,
    /// Its program's path, lowercase.
    pub app: String,
}

/// The windows on the screen.
pub trait World {
    /// Those that go with a desktop, the one in front first: what a taskbar shows, without
    /// what has to stay.
    fn here(&self) -> Vec<Group>;
    /// `None` when it is gone.
    fn who(&self, h: Hwnd) -> Option<Who>;
    fn is_visible(&self, h: Hwnd) -> bool;
    fn is_minimized(&self, h: Hwnd) -> bool;
    fn is_hung(&self, h: Hwnd) -> bool;
    /// False when it refuses.
    fn hide(&mut self, h: Hwnd) -> bool;
    fn show(&mut self, h: Hwnd);
    /// Keeps the ledger on disk (or removes it, when it is empty); false when it can't.
    fn keep(&mut self, ledger: &str) -> bool;
}

/// A window of a desktop that is away.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Away {
    who: Who,
    /// The app's window it goes with (itself, for that one).
    main: Hwnd,
    desk: u32,
    /// We hid it; not a minimized one.
    hidden: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Desk {
    id: u32,
    /// Empty: it only has a number.
    name: String,
}

/// The ledger could not be written: nothing was done.
#[derive(Debug, PartialEq, Eq)]
pub struct NotKept;

/// How many there may be.
pub const MOST: usize = 20;

pub struct Desktops {
    desks: Vec<Desk>,
    current: usize,
    next_id: u32,
    away: Vec<Away>,
    /// Shown again a moment ago: in the ledger until they are seen to be there.
    coming: Vec<Who>,
    /// Windows on every desktop, and programs whose windows all are.
    sticky: HashSet<Hwnd>,
    pub sticky_apps: HashSet<String>,
}

impl Default for Desktops {
    fn default() -> Self {
        Self {
            desks: vec![Desk {
                id: 0,
                name: String::new(),
            }],
            current: 0,
            next_id: 1,
            away: Vec::new(),
            coming: Vec::new(),
            sticky: HashSet::new(),
            sticky_apps: HashSet::new(),
        }
    }
}

impl Desktops {
    pub fn count(&self) -> usize {
        self.desks.len()
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// "Desktop 2", or what the user calls it.
    pub fn name(&self, i: usize) -> String {
        match self.desks.get(i) {
            Some(d) if !d.name.is_empty() => d.name.clone(),
            _ => format!("Desktop {}", i + 1),
        }
    }

    /// Every desktop's own name, for [`Desktops::restore_names`].
    pub fn names(&self) -> String {
        let names: Vec<&str> = self.desks.iter().map(|d| d.name.as_str()).collect();
        names.join("\n")
    }

    /// As many desktops as there were, with their names; all windows are on the first.
    pub fn restore_names(&mut self, text: &str) {
        if self.desks.len() > 1 || !self.away.is_empty() {
            return;
        }
        for (i, name) in text.split('\n').take(MOST).enumerate() {
            if i >= self.desks.len() {
                self.add();
            }
            self.rename(i, name);
        }
    }

    pub fn rename(&mut self, i: usize, name: &str) {
        if let Some(d) = self.desks.get_mut(i) {
            let name = name.replace(char::is_control, " ");
            d.name = name.trim().chars().take(40).collect();
        }
    }

    /// Another desktop, the last one. `None` when there are enough.
    pub fn add(&mut self) -> Option<usize> {
        if self.desks.len() >= MOST {
            return None;
        }
        self.desks.push(Desk {
            id: self.next_id,
            name: String::new(),
        });
        self.next_id += 1;
        Some(self.desks.len() - 1)
    }

    pub fn is_away(&self, h: Hwnd) -> bool {
        self.away.iter().any(|a| a.who.hwnd == h)
    }

    /// Every window that is on another desktop.
    pub fn away(&self) -> HashSet<Hwnd> {
        self.away.iter().map(|a| a.who.hwnd).collect()
    }

    /// The apps' windows of a desktop that is away.
    pub fn windows_of(&self, i: usize) -> Vec<Hwnd> {
        let Some(d) = self.desks.get(i) else {
            return Vec::new();
        };
        self.away
            .iter()
            .filter(|a| a.desk == d.id && a.main == a.who.hwnd)
            .map(|a| a.main)
            .collect()
    }

    /// The desktop a window that is away is on.
    pub fn desk_of(&self, h: Hwnd) -> Option<usize> {
        let a = self.away.iter().find(|a| a.who.hwnd == h)?;
        self.desks.iter().position(|d| d.id == a.desk)
    }

    pub fn is_sticky(&self, h: Hwnd, app: &str) -> bool {
        self.sticky.contains(&h) || (!app.is_empty() && self.sticky_apps.contains(app))
    }

    /// Puts a window on every desktop, or only on this one; whether it is on every one now.
    pub fn toggle_sticky(&mut self, h: Hwnd) -> bool {
        if !self.sticky.remove(&h) {
            self.sticky.insert(h);
            return true;
        }
        false
    }

    fn ledger(&self, more: &[Away]) -> String {
        let hidden = |a: &&Away| a.hidden;
        let mut text = String::new();
        for a in self.away.iter().chain(more).filter(hidden) {
            text += &a.who.to_line();
        }
        for w in &self.coming {
            text += &w.to_line();
        }
        text
    }

    /// Notes the windows of `group` as those of desktop `desk`.
    fn note(w: &impl World, group: &Group, desk: u32) -> Vec<Away> {
        let Some(main) = w.who(group.main) else {
            return Vec::new();
        };
        let away = |who, hidden| Away {
            who,
            main: group.main,
            desk,
            hidden,
        };
        let mut out = vec![away(main, !group.minimized)];
        if !group.minimized {
            let owned = group.owned.iter().filter_map(|h| w.who(*h));
            out.extend(owned.map(|who| away(who, true)));
        }
        out
    }

    /// Hides windows that are in the ledger; those that refuse stay, with what belongs to
    /// them.
    fn hide(&mut self, w: &mut impl World, leaving: Vec<Away>) {
        let mut refused = HashSet::new();
        // The app's windows come first in their groups.
        for a in leaving {
            if refused.contains(&a.main) {
                continue;
            }
            if a.hidden && !w.hide(a.who.hwnd) {
                if a.who.hwnd == a.main {
                    refused.insert(a.main);
                }
                continue;
            }
            self.away.push(a);
        }
    }

    /// Shows the windows that `want` picks, and forgets that they were away.
    fn show(&mut self, w: &mut impl World, want: impl Fn(&Away) -> bool) -> Vec<Hwnd> {
        let mut mains = Vec::new();
        let (come, stay) = core::mem::take(&mut self.away).into_iter().partition(want);
        self.away = stay;
        for a in come {
            if w.who(a.who.hwnd).as_ref() != Some(&a.who) {
                continue; // gone, or another window by now
            }
            if a.hidden {
                w.show(a.who.hwnd);
            }
            if a.main == a.who.hwnd {
                mains.push(a.main);
            }
            if a.hidden {
                self.coming.push(a.who);
            }
        }
        mains
    }

    /// Goes to desktop `to`, and takes a window `along`. Returns the apps' windows that came.
    pub fn switch(
        &mut self,
        w: &mut impl World,
        to: usize,
        along: Option<Hwnd>,
    ) -> Result<Vec<Hwnd>, NotKept> {
        if to == self.current || to >= self.desks.len() {
            return Ok(Vec::new());
        }
        let (from, desk) = (self.desks[self.current].id, self.desks[to].id);
        let mut leaving = Vec::new();
        for g in w.here() {
            let goes = along != Some(g.main)
                && along.is_none_or(|h| !g.owned.contains(&h))
                && !self.is_sticky(g.main, &g.app)
                && !self.is_away(g.main);
            if goes {
                leaving.extend(Self::note(w, &g, from));
            }
        }
        if !w.keep(&self.ledger(&leaving)) {
            return Err(NotKept);
        }
        self.current = to;
        // First what comes: the screen is never empty in between.
        let came = self.show(w, |a| a.desk == desk);
        self.hide(w, leaving);
        Ok(came)
    }

    /// Puts an app's window (here, or away) on desktop `to`.
    pub fn send(&mut self, w: &mut impl World, h: Hwnd, to: usize) -> Result<(), NotKept> {
        let Some(desk) = self.desks.get(to).map(|d| d.id) else {
            return Ok(());
        };
        if self.is_away(h) {
            if to == self.current {
                self.show(w, |a| a.main == h);
            } else {
                for a in self.away.iter_mut().filter(|a| a.main == h) {
                    a.desk = desk;
                }
            }
            return Ok(());
        }
        if to == self.current {
            return Ok(());
        }
        let Some(g) = w.here().into_iter().find(|g| g.main == h) else {
            return Ok(());
        };
        let leaving = Self::note(w, &g, desk);
        if !w.keep(&self.ledger(&leaving)) {
            return Err(NotKept);
        }
        self.sticky.remove(&h);
        self.hide(w, leaving);
        Ok(())
    }

    /// Removes desktop `i`; its windows go to the one before it (or after the first).
    /// Returns the apps' windows that came here.
    pub fn close(&mut self, w: &mut impl World, i: usize) -> Vec<Hwnd> {
        if i >= self.desks.len() || self.desks.len() < 2 {
            return Vec::new();
        }
        let to = if i == 0 { 1 } else { i - 1 };
        let (gone, stays) = (self.desks[i].id, self.desks[to].id);
        let here = self.desks[self.current].id;
        for a in self.away.iter_mut().filter(|a| a.desk == gone) {
            a.desk = stays;
        }
        let now = if i == self.current { stays } else { here };
        let came = self.show(w, |a| a.desk == now);
        self.desks.remove(i);
        self.current = self.desks.iter().position(|d| d.id == now).unwrap_or(0);
        came
    }

    /// Everything on one desktop, the only one from now on.
    pub fn gather(&mut self, w: &mut impl World) -> Vec<Hwnd> {
        let came = self.show(w, |_| true);
        self.desks.truncate(1);
        self.current = 0;
        came
    }

    /// Everything here, and the desktops stay.
    pub fn gather_here(&mut self, w: &mut impl World) -> Vec<Hwnd> {
        self.show(w, |_| true)
    }

    /// A window that is away showed itself: it is here now.
    pub fn adopt(&mut self, w: &mut impl World, h: Hwnd) -> bool {
        let seen = |a: &Away| {
            a.who.hwnd == h && w.is_visible(h) && (a.hidden || !w.is_minimized(h)) && !w.is_hung(h)
        };
        let Some(a) = self.away.iter().find(|a| seen(a)).cloned() else {
            return false;
        };
        // Its dialogs come with it. It is told to show itself although it is visible: perhaps
        // it was only too busy to hide, and still would.
        self.show(w, |x| {
            if a.main == h {
                x.main == h
            } else {
                x.who.hwnd == h
            }
        });
        true
    }

    /// A moment after windows were hidden and shown: looks whether they are, and keeps the
    /// ledger as it is now. Returns whether something was not as it was thought to be.
    pub fn settle(&mut self, w: &mut impl World) -> bool {
        let before = self.away.len();
        self.away
            .retain(|a| w.who(a.who.hwnd).as_ref() == Some(&a.who));
        let all: Vec<Hwnd> = self.away.iter().map(|a| a.who.hwnd).collect();
        for h in all {
            self.adopt(w, h);
        }
        self.coming.retain(|c| {
            w.who(c.hwnd).as_ref() == Some(c) && !w.is_visible(c.hwnd) && w.is_hung(c.hwnd)
        });
        self.sticky.retain(|h| w.who(*h).is_some());
        w.keep(&self.ledger(&[]));
        self.away.len() != before
    }

    /// A window is gone.
    pub fn gone(&mut self, h: Hwnd) -> bool {
        self.sticky.remove(&h);
        let before = self.away.len();
        self.away.retain(|a| a.who.hwnd != h);
        self.coming.retain(|w| w.hwnd != h);
        self.away.len() != before
    }
}

/// Shows every window a ledger lists that is still the one that was hidden; how many.
pub fn rescue(w: &mut impl World, ledger: &str) -> usize {
    let mut n = 0;
    for who in ledger.lines().filter_map(Who::parse) {
        if w.who(who.hwnd).as_ref() == Some(&who) {
            w.show(who.hwnd);
            n += 1;
        }
    }
    w.keep("");
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Clone, Default)]
    struct Fake {
        visible: bool,
        minimized: bool,
        hung: bool,
        refuses: bool,
        owner: usize,
        pid: u32,
        app: &'static str,
        /// Not in what `here` says (a game, a helper window).
        left_out: bool,
    }

    #[derive(Default)]
    struct Screen {
        all: BTreeMap<usize, Fake>,
        ledger: String,
        full_disk: bool,
        log: Vec<String>,
    }

    fn h(v: usize) -> Hwnd {
        Hwnd::from_param(v).unwrap()
    }

    impl Screen {
        fn with(n: usize) -> Self {
            let mut s = Self::default();
            for i in 1..=n {
                s.add(i);
            }
            s
        }

        fn add(&mut self, i: usize) -> &mut Fake {
            let w = Fake {
                visible: true,
                pid: i as u32,
                app: "app",
                ..Default::default()
            };
            self.all.insert(i, w);
            self.all.get_mut(&i).unwrap()
        }

        fn get(&mut self, i: usize) -> &mut Fake {
            self.all.get_mut(&i).unwrap()
        }

        fn seen(&self) -> Vec<usize> {
            let v = self.all.iter().filter(|(_, f)| f.visible);
            v.map(|(i, _)| *i).collect()
        }

        /// The dock crashes, and the next one cleans up.
        fn crash(&mut self) -> usize {
            let ledger = self.ledger.clone();
            rescue(self, &ledger)
        }
    }

    impl World for Screen {
        fn here(&self) -> Vec<Group> {
            let all = self.all.iter();
            all.filter(|(_, f)| f.visible && f.owner == 0 && !f.left_out && !f.hung)
                .map(|(i, f)| Group {
                    main: h(*i),
                    owned: self
                        .all
                        .iter()
                        .filter(|(_, o)| o.visible && o.owner == *i)
                        .map(|(o, _)| h(*o))
                        .collect(),
                    minimized: f.minimized,
                    app: f.app.into(),
                })
                .collect()
        }

        fn who(&self, w: Hwnd) -> Option<Who> {
            let f = self.all.get(&w.to_param())?;
            Some(Who {
                hwnd: w,
                pid: f.pid,
                started: 7,
                class: "A Class".into(),
            })
        }

        fn is_visible(&self, w: Hwnd) -> bool {
            self.all.get(&w.to_param()).is_some_and(|f| f.visible)
        }

        fn is_minimized(&self, w: Hwnd) -> bool {
            self.all.get(&w.to_param()).is_some_and(|f| f.minimized)
        }

        fn is_hung(&self, w: Hwnd) -> bool {
            self.all.get(&w.to_param()).is_some_and(|f| f.hung)
        }

        fn hide(&mut self, w: Hwnd) -> bool {
            let line = format!("{} ", w.to_param());
            assert!(
                self.ledger.lines().any(|l| l.starts_with(&line)),
                "hidden without being in the ledger"
            );
            self.log.push(format!("-{}", w.to_param()));
            let f = self.get(w.to_param());
            if f.refuses {
                return false;
            }
            f.visible = false;
            true
        }

        fn show(&mut self, w: Hwnd) {
            self.log.push(format!("+{}", w.to_param()));
            self.get(w.to_param()).visible = true;
        }

        fn keep(&mut self, ledger: &str) -> bool {
            if self.full_disk {
                return false;
            }
            self.ledger = ledger.into();
            true
        }
    }

    fn two(n: usize) -> (Desktops, Screen) {
        let mut d = Desktops::default();
        assert_eq!(d.add(), Some(1));
        (d, Screen::with(n))
    }

    #[test]
    fn there_and_back() {
        let (mut d, mut s) = two(2);
        assert_eq!(d.switch(&mut s, 1, None), Ok(vec![]));
        assert_eq!((s.seen(), d.current()), (vec![], 1));
        assert!(d.is_away(h(1)) && d.desk_of(h(2)) == Some(0));
        s.add(3);
        assert_eq!(d.switch(&mut s, 0, None), Ok(vec![h(1), h(2)]));
        assert_eq!(s.seen(), [1, 2]);
        assert_eq!(d.windows_of(1), [h(3)]);
        // What comes is shown before what goes is hidden.
        assert_eq!(s.log, ["-1", "-2", "+1", "+2", "-3"]);
        assert!(!d.settle(&mut s));
        assert_eq!(s.ledger.lines().count(), 1);
        assert_eq!(d.switch(&mut s, 0, None), Ok(vec![]));
        assert_eq!(d.switch(&mut s, 9, None), Ok(vec![]));
    }

    #[test]
    fn one_desktop_touches_nothing() {
        let (mut d, mut s) = (Desktops::default(), Screen::with(3));
        assert_eq!(d.switch(&mut s, 1, None), Ok(vec![]));
        assert_eq!(d.close(&mut s, 0), []);
        d.settle(&mut s);
        assert_eq!(d.gather(&mut s), []);
        assert!(s.log.is_empty() && s.ledger.is_empty());
    }

    #[test]
    fn nothing_is_hidden_that_is_not_written_down() {
        let (mut d, mut s) = two(2);
        s.full_disk = true;
        assert_eq!(d.switch(&mut s, 1, None), Err(NotKept));
        assert_eq!((s.seen(), d.current()), (vec![1, 2], 0));
        assert_eq!(d.send(&mut s, h(1), 1), Err(NotKept));
        assert_eq!(s.seen(), [1, 2]);
    }

    #[test]
    fn a_crash_loses_no_window() {
        let (mut d, mut s) = two(3);
        d.switch(&mut s, 1, None).unwrap();
        s.add(4);
        d.switch(&mut s, 0, None).unwrap();
        // Before the dust settles, after it, and twice.
        assert_eq!(s.crash(), 4);
        assert_eq!(s.seen(), [1, 2, 3, 4]);
        assert!(s.ledger.is_empty());
        assert_eq!(s.crash(), 0);

        let (mut d, mut s) = two(2);
        d.switch(&mut s, 1, None).unwrap();
        d.settle(&mut s);
        // One of them is another window by now.
        s.get(2).pid = 99;
        assert_eq!(s.crash(), 1);
        assert_eq!(s.seen(), [1]);
    }

    #[test]
    fn what_an_app_hid_stays_hidden() {
        let (mut d, mut s) = two(2);
        s.get(2).visible = false;
        d.switch(&mut s, 1, None).unwrap();
        d.switch(&mut s, 0, None).unwrap();
        d.gather(&mut s);
        assert_eq!(s.seen(), [1]);
        assert_eq!(s.crash(), 1);
        assert_eq!(s.seen(), [1]);
    }

    #[test]
    fn dialogs_go_with_their_window() {
        let (mut d, mut s) = two(1);
        s.add(5).owner = 1;
        let hidden = s.add(6);
        hidden.owner = 1;
        hidden.visible = false;
        d.switch(&mut s, 1, None).unwrap();
        assert!(s.seen().is_empty() && d.is_away(h(5)));
        assert_eq!(d.windows_of(0), [h(1)]);
        d.switch(&mut s, 0, None).unwrap();
        assert_eq!(s.seen(), [1, 5]);
    }

    #[test]
    fn minimized_windows_are_not_touched() {
        let (mut d, mut s) = two(1);
        s.get(1).minimized = true;
        d.switch(&mut s, 1, None).unwrap();
        assert!(s.log.is_empty() && d.is_away(h(1)) && s.ledger.is_empty());
        // Somebody restores it: it is here now.
        s.get(1).minimized = false;
        assert!(d.adopt(&mut s, h(1)));
        assert!(!d.is_away(h(1)) && s.log.is_empty());
    }

    #[test]
    fn what_cannot_be_hidden_stays() {
        let (mut d, mut s) = two(3);
        s.get(1).refuses = true;
        s.add(5).owner = 1;
        s.get(2).left_out = true;
        s.get(3).hung = true;
        d.switch(&mut s, 1, None).unwrap();
        assert_eq!(s.seen(), [1, 2, 3, 5]);
        assert!(d.away().is_empty());
        // The ledger forgets what was not hidden.
        d.settle(&mut s);
        assert!(s.ledger.is_empty());
    }

    #[test]
    fn a_window_that_shows_itself_is_here() {
        let (mut d, mut s) = two(2);
        s.add(5).owner = 1;
        d.switch(&mut s, 1, None).unwrap();
        s.get(1).visible = true;
        assert!(d.settle(&mut s));
        assert!(
            s.log.contains(&"+1".to_string()),
            "a hide may still be on its way"
        );
        // With its dialog, and the other one stays away.
        assert_eq!(s.seen(), [1, 5]);
        assert!(d.is_away(h(2)) && !d.is_away(h(1)));
        // One that hangs has not been hidden yet, that's all.
        s.get(2).visible = true;
        s.get(2).hung = true;
        assert!(!d.adopt(&mut s, h(2)));
    }

    #[test]
    fn windows_go_along_and_are_sent() {
        let (mut d, mut s) = two(2);
        s.add(5).owner = 1;
        d.switch(&mut s, 1, Some(h(1))).unwrap();
        assert_eq!(s.seen(), [1, 5]);
        d.send(&mut s, h(1), 0).unwrap();
        assert!(s.seen().is_empty());
        assert_eq!(d.windows_of(0), [h(2), h(1)]);
        d.add();
        d.send(&mut s, h(2), 2).unwrap();
        assert_eq!(d.windows_of(2), [h(2)]);
        // And here, from afar.
        d.send(&mut s, h(1), 1).unwrap();
        assert_eq!(s.seen(), [1, 5]);
        // A dialog in front takes its window along.
        d.switch(&mut s, 0, Some(h(5))).unwrap();
        assert_eq!(s.seen(), [1, 5]);
    }

    #[test]
    fn some_windows_are_everywhere() {
        let (mut d, mut s) = two(3);
        s.get(2).app = "music";
        d.sticky_apps.insert("music".into());
        assert!(d.toggle_sticky(h(1)));
        d.switch(&mut s, 1, None).unwrap();
        assert_eq!(s.seen(), [1, 2]);
        assert!(!d.toggle_sticky(h(1)));
        d.switch(&mut s, 0, None).unwrap();
        assert_eq!(s.seen(), [2, 3]);
        assert_eq!(d.windows_of(1), [h(1)]);
        assert!(!d.is_sticky(h(3), ""));
    }

    #[test]
    fn a_closed_desktop_gives_its_windows_to_the_next() {
        // The current one.
        let (mut d, mut s) = two(2);
        d.switch(&mut s, 1, None).unwrap();
        s.add(3);
        assert_eq!(d.close(&mut s, 1), [h(1), h(2)]);
        assert_eq!((s.seen(), d.count(), d.current()), (vec![1, 2, 3], 1, 0));
        // Another one, away from here.
        let (mut d, mut s) = two(1);
        d.add();
        d.switch(&mut s, 1, None).unwrap();
        s.add(2);
        d.switch(&mut s, 2, None).unwrap();
        d.rename(2, "Here");
        assert_eq!(d.close(&mut s, 1), []);
        assert_eq!((d.current(), d.name(1)), (1, "Here".into()));
        assert_eq!(d.windows_of(0), [h(1), h(2)]);
        assert_eq!(d.close(&mut s, 0), [h(1), h(2)]);
        assert_eq!(s.seen(), [1, 2]);
        assert!(d.away().is_empty());
    }

    #[test]
    fn everything_can_be_had_back() {
        let (mut d, mut s) = two(2);
        d.switch(&mut s, 1, None).unwrap();
        d.gather_here(&mut s);
        assert_eq!((s.seen(), d.count(), d.current()), (vec![1, 2], 2, 1));
        d.settle(&mut s);
        assert!(s.ledger.is_empty());
        d.switch(&mut s, 0, None).unwrap();
        d.gather(&mut s);
        assert_eq!((s.seen(), d.count()), (vec![1, 2], 1));
    }

    #[test]
    fn windows_that_go_are_forgotten() {
        let (mut d, mut s) = two(2);
        d.switch(&mut s, 1, None).unwrap();
        s.all.remove(&1);
        assert!(d.gone(h(1)) && !d.gone(h(1)));
        s.all.remove(&2);
        assert_eq!(d.switch(&mut s, 0, None), Ok(vec![]));
        assert!(!s.log.iter().any(|l| l.starts_with('+')));
    }

    #[test]
    fn names_are_kept() {
        let mut d = Desktops::default();
        d.restore_names("Work\n\n Games \u{7} ");
        assert_eq!(d.count(), 3);
        assert_eq!(d.name(0), "Work");
        assert_eq!(d.name(1), "Desktop 2");
        assert_eq!(d.name(2), "Games");
        assert_eq!(d.names(), "Work\n\nGames");
        let mut one = Desktops::default();
        one.restore_names("");
        assert_eq!(one.count(), 1);
        while d.add().is_some() {}
        assert_eq!(d.count(), MOST);
    }

    #[test]
    fn the_ledger_reads_what_it_wrote() {
        let w = Who {
            hwnd: h(0x1_0002),
            pid: 4,
            started: 133_000_000_000_000_000,
            class: "Chrome_WidgetWin_1 x".into(),
        };
        assert_eq!(Who::parse(w.to_line().trim_end()), Some(w));
        assert_eq!(Who::parse("1 2 3"), None);
        assert_eq!(Who::parse("0 2 3 c"), None);
        assert_eq!(Who::parse(""), None);
    }
}
