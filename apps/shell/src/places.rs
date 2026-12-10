//! Remembers where windows were on a display that goes away (unplugged, or off in a way that
//! Windows takes for it), and puts them back when it is there again. Windows 11 does that
//! itself on most PCs ("Remember window locations based on monitor connection"); this is an
//! option for where it doesn't (`windows.remember_places`).

use std::collections::{HashMap, HashSet};

use crow_win32::PxRect;

/// Where a window is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Spot {
    /// The display's name, which stays the same.
    pub display: String,
    /// From the display's top left.
    pub at: PxRect,
    pub maximized: bool,
    /// Its process: another one's window with the same handle is not it.
    pub pid: u32,
}

pub struct Places<W> {
    /// The displays there were at the last look.
    displays: HashSet<String>,
    spots: HashMap<W, Spot>,
    /// Windows of displays that are gone.
    waiting: HashMap<W, Spot>,
    /// Displays came or went a moment ago: windows are not where they belong.
    unsettled: bool,
}

impl<W> Default for Places<W> {
    fn default() -> Self {
        Self {
            displays: HashSet::new(),
            spots: HashMap::new(),
            waiting: HashMap::new(),
            unsettled: false,
        }
    }
}

impl<W: Copy + Eq + std::hash::Hash> Places<W> {
    /// Where windows are now. False when the displays are not what they were: then it isn't
    /// where they belong.
    pub fn note(&mut self, displays: HashSet<String>, now: Vec<(W, Spot)>) -> bool {
        if !self.unsettled && !self.displays.is_empty() && displays != self.displays {
            self.changed(&displays);
        }
        if self.unsettled {
            return false;
        }
        self.displays = displays;
        self.spots = now.into_iter().collect();
        true
    }

    /// The displays changed: these are there. Windows may have been moved already.
    pub fn changed(&mut self, displays: &HashSet<String>) {
        self.unsettled = true;
        for (w, s) in &self.spots {
            if self.displays.contains(&s.display) && !displays.contains(&s.display) {
                self.waiting.entry(*w).or_insert_with(|| s.clone());
            }
        }
        self.displays.retain(|d| displays.contains(d));
    }

    /// Things have settled with these displays: the windows that go back, and where.
    pub fn settle(&mut self, displays: &HashSet<String>) -> Vec<(W, Spot)> {
        self.changed(displays);
        self.unsettled = false;
        self.displays = displays.clone();
        let back: Vec<W> = self
            .waiting
            .iter()
            .filter(|(_, s)| displays.contains(&s.display))
            .map(|(w, _)| *w)
            .collect();
        back.into_iter()
            .filter_map(|w| Some((w, self.waiting.remove(&w)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(display: &str) -> Spot {
        Spot {
            display: display.into(),
            at: PxRect::default(),
            maximized: false,
            pid: 1,
        }
    }

    fn set(all: &[&str]) -> HashSet<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn windows_go_back_to_a_display_that_returns() {
        let mut p = Places::default();
        p.note(set(&["a", "b"]), vec![(1, spot("a")), (2, spot("b"))]);
        p.changed(&set(&["a"]));
        // Windows moved 2 to a; it doesn't belong there.
        p.note(set(&["a"]), vec![(1, spot("a")), (2, spot("a"))]);
        assert!(p.settle(&set(&["a"])).is_empty());
        p.note(set(&["a"]), vec![(1, spot("a")), (2, spot("a"))]);
        p.changed(&set(&["a", "b"]));
        assert_eq!(p.settle(&set(&["a", "b"])), [(2, spot("b"))]);
        assert!(p.settle(&set(&["a", "b"])).is_empty());
    }

    #[test]
    fn also_when_it_was_only_gone_for_a_moment() {
        let mut p = Places::default();
        p.note(set(&["a", "b"]), vec![(1, spot("a")), (2, spot("b"))]);
        p.changed(&set(&["b"]));
        p.changed(&set(&[]));
        p.changed(&set(&["a", "b"]));
        let mut back = p.settle(&set(&["a", "b"]));
        back.sort_by_key(|(w, _)| *w);
        assert_eq!(back, [(1, spot("a")), (2, spot("b"))]);
    }

    #[test]
    fn a_display_that_went_is_noticed_before_windows_says_so() {
        let mut p = Places::default();
        assert!(p.note(set(&["a", "b"]), vec![(2, spot("b"))]));
        assert!(!p.note(set(&["a"]), vec![(2, spot("a"))]));
        assert!(p.settle(&set(&["a"])).is_empty());
        assert_eq!(p.settle(&set(&["a", "b"])), [(2, spot("b"))]);
    }

    #[test]
    fn a_change_of_resolution_moves_nothing() {
        let mut p = Places::default();
        p.note(set(&["a"]), vec![(1, spot("a"))]);
        p.changed(&set(&["a"]));
        assert!(p.settle(&set(&["a"])).is_empty());
    }
}
