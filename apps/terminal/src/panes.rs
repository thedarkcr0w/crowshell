//! How a tab is split into panes (pure).

use crow_render::Rect;

/// Between two panes.
pub const GAP: f32 = 6.0;
/// No pane gets smaller than this.
pub const LEAST: (f32, f32) = (120.0, 70.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Node {
    Leaf(usize),
    Split {
        /// Side by side, or one above the other.
        beside: bool,
        /// How much of the room the first one gets.
        share: f32,
        parts: Box<[Node; 2]>,
    },
}

/// Where two panes meet.
#[derive(Clone, PartialEq, Debug)]
pub struct Divider {
    /// Which split it is: first or second part, from the top.
    pub path: Vec<usize>,
    pub beside: bool,
    /// Between the panes.
    pub rect: Rect,
    /// What both panes have together.
    pub area: Rect,
}

pub fn cut(area: Rect, beside: bool, share: f32) -> [Rect; 2] {
    if beside {
        let w = ((area.w - GAP) * share).max(0.0);
        let x = area.x + w + GAP;
        [
            Rect::new(area.x, area.y, w, area.h),
            Rect::new(x, area.y, (area.right() - x).max(0.0), area.h),
        ]
    } else {
        let h = ((area.h - GAP) * share).max(0.0);
        let y = area.y + h + GAP;
        [
            Rect::new(area.x, area.y, area.w, h),
            Rect::new(area.x, y, area.w, (area.bottom() - y).max(0.0)),
        ]
    }
}

impl Node {
    /// The panes, from the top left on.
    pub fn panes(&self) -> Vec<usize> {
        match self {
            Node::Leaf(id) => vec![*id],
            Node::Split { parts, .. } => parts.iter().flat_map(Node::panes).collect(),
        }
    }

    /// Puts a new pane beside or below another one.
    pub fn split(&mut self, id: usize, beside: bool, new: usize) -> bool {
        match self {
            Node::Leaf(i) if *i == id => {
                *self = Node::Split {
                    beside,
                    share: 0.5,
                    parts: Box::new([Node::Leaf(id), Node::Leaf(new)]),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { parts, .. } => parts.iter_mut().any(|p| p.split(id, beside, new)),
        }
    }

    /// Another pane in the place of one; whether it was there.
    pub fn replace(&mut self, id: usize, new: usize) -> bool {
        match self {
            Node::Leaf(i) if *i == id => {
                *i = new;
                true
            }
            Node::Leaf(_) => false,
            Node::Split { parts, .. } => parts.iter_mut().any(|p| p.replace(id, new)),
        }
    }

    /// Without a pane, whose room the one beside it gets; `None` when it was the last.
    pub fn without(self, id: usize) -> Option<Node> {
        match self {
            Node::Leaf(i) => (i != id).then_some(Node::Leaf(i)),
            Node::Split {
                beside,
                share,
                parts,
            } => {
                let [a, b] = *parts;
                match (a.without(id), b.without(id)) {
                    (Some(a), Some(b)) => Some(Node::Split {
                        beside,
                        share,
                        parts: Box::new([a, b]),
                    }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// Where each pane is.
    pub fn places(&self, area: Rect) -> Vec<(usize, Rect)> {
        match self {
            Node::Leaf(id) => vec![(*id, area)],
            Node::Split {
                beside,
                share,
                parts,
            } => {
                let [a, b] = cut(area, *beside, *share);
                let mut v = parts[0].places(a);
                v.extend(parts[1].places(b));
                v
            }
        }
    }

    pub fn dividers(&self, area: Rect) -> Vec<Divider> {
        let mut v = Vec::new();
        self.add_dividers(area, &mut Vec::new(), &mut v);
        v
    }

    fn add_dividers(&self, area: Rect, path: &mut Vec<usize>, v: &mut Vec<Divider>) {
        let Node::Split {
            beside,
            share,
            parts,
        } = self
        else {
            return;
        };
        let halves = cut(area, *beside, *share);
        let a = halves[0];
        let rect = match beside {
            true => Rect::new(a.right(), area.y, GAP, area.h),
            false => Rect::new(area.x, a.bottom(), area.w, GAP),
        };
        v.push(Divider {
            path: path.clone(),
            beside: *beside,
            rect,
            area,
        });
        for (i, half) in halves.into_iter().enumerate() {
            path.push(i);
            parts[i].add_dividers(half, path, v);
            path.pop();
        }
    }

    /// Moves a divider to a point.
    pub fn drag(&mut self, d: &Divider, x: f32, y: f32) {
        let mut node = self;
        for i in &d.path {
            let Node::Split { parts, .. } = node else {
                return;
            };
            node = &mut parts[*i];
        }
        let Node::Split { share, .. } = node else {
            return;
        };
        let (at, from, room, least) = match d.beside {
            true => (x, d.area.x, d.area.w, LEAST.0),
            false => (y, d.area.y, d.area.h, LEAST.1),
        };
        let room = (room - GAP).max(1.0);
        let edge = (least / room).min(0.5);
        *share = ((at - from - GAP / 2.0) / room).clamp(edge, 1.0 - edge);
    }

    /// Moves the edge of a pane by so much of the room ([`Side`]: where to).
    pub fn push(&mut self, id: usize, side: Side, by: f32) -> bool {
        if !self.panes().contains(&id) {
            return false;
        }
        let Node::Split {
            beside,
            share,
            parts,
        } = self
        else {
            return false;
        };
        // The innermost split that can move that way.
        if parts.iter_mut().any(|p| p.push(id, side, by)) {
            return true;
        }
        if *beside != matches!(side, Side::Left | Side::Right) {
            return false;
        }
        let by = match side {
            Side::Left | Side::Up => -by,
            Side::Right | Side::Down => by,
        };
        *share = (*share + by).clamp(0.1, 0.9);
        true
    }
}

/// The pane one gets to from another one.
pub fn neighbor(places: &[(usize, Rect)], from: usize, side: Side) -> Option<usize> {
    let a = places.iter().find(|p| p.0 == from)?.1;
    let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
    places
        .iter()
        .filter(|p| p.0 != from)
        .filter_map(|&(id, b)| {
            let (far, shared) = match side {
                Side::Left => (a.x - b.right(), overlap(a.y, a.bottom(), b.y, b.bottom())),
                Side::Right => (b.x - a.right(), overlap(a.y, a.bottom(), b.y, b.bottom())),
                Side::Up => (a.y - b.bottom(), overlap(a.x, a.right(), b.x, b.right())),
                Side::Down => (b.y - a.bottom(), overlap(a.x, a.right(), b.x, b.right())),
            };
            (far >= 0.0 && shared > 0.0).then_some((id, far, shared))
        })
        .min_by(|a, b| (a.1, -a.2).partial_cmp(&(b.1, -b.2)).expect("no NaN"))
        .map(|n| n.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0.0, 0.0, 806.0, 606.0);

    /// 1 | 2 above 3
    fn three() -> Node {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, true, 2));
        assert!(n.split(2, false, 3));
        assert!(!n.split(9, false, 4));
        n
    }

    #[test]
    fn panes_share_the_room() {
        let n = three();
        assert_eq!(n.panes(), [1, 2, 3]);
        let p = n.places(AREA);
        assert_eq!(p[0], (1, Rect::new(0.0, 0.0, 400.0, 606.0)));
        assert_eq!(p[1], (2, Rect::new(406.0, 0.0, 400.0, 300.0)));
        assert_eq!(p[2], (3, Rect::new(406.0, 306.0, 400.0, 300.0)));
        // One that goes gives its room to the one beside it.
        assert_eq!(three().without(2).unwrap().panes(), [1, 3]);
        assert_eq!(three().without(1).unwrap().places(AREA)[0].1.w, AREA.w);
        assert_eq!(Node::Leaf(1).without(1), None);
    }

    /// Split, closed and dragged this way and that: each pane has its place, and they fill
    /// the room.
    #[test]
    fn any_number_of_panes() {
        let mut x = 0x9E37_79B9u32;
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize % n
        };
        for round in 0..200 {
            let (mut n, mut id) = (Node::Leaf(0), 0);
            let area = match round % 4 {
                0 => Rect::new(0.0, 0.0, 3.0, 2.0),
                1 => Rect::new(5.0, 5.0, 0.0, 0.0),
                _ => AREA,
            };
            for _ in 0..60 {
                let there = n.panes();
                let one = there[next(there.len())];
                match next(5) {
                    0 | 1 if there.len() < 12 => {
                        id += 1;
                        assert!(n.split(one, next(2) == 0, id));
                    }
                    2 => {
                        n = n.without(one).unwrap_or(Node::Leaf(id));
                    }
                    3 => {
                        let d = n.dividers(area);
                        if let Some(d) = d.get(next(d.len().max(1))) {
                            let at = |n: usize| n as f32 * 3.0 - 500.0;
                            n.drag(d, at(next(600)), at(next(600)));
                        }
                    }
                    _ => {
                        let side = [Side::Left, Side::Right, Side::Up, Side::Down][next(4)];
                        n.push(one, side, next(20) as f32 / 20.0);
                        let _ = neighbor(&n.places(area), one, side);
                    }
                }
                let (places, ids) = (n.places(area), n.panes());
                assert!(places.iter().map(|p| p.0).eq(ids.iter().copied()));
                assert_eq!(n.dividers(area).len() + 1, ids.len());
                for (_, r) in places {
                    assert!(r.w >= 0.0 && r.h >= 0.0, "{r:?}");
                    assert!(area != AREA || r.right() <= area.right() + 8.0, "{r:?}");
                }
            }
        }
    }

    #[test]
    fn a_pane_takes_the_place_of_another() {
        let mut n = three();
        let before = n.places(AREA);
        assert!(n.replace(2, 7));
        assert!(!n.replace(2, 8));
        assert_eq!(n.panes(), [1, 7, 3]);
        let after = n.places(AREA);
        assert_eq!(before[1].1, after[1].1);
    }

    #[test]
    fn one_goes_to_the_next() {
        let p = three().places(AREA);
        assert_eq!(neighbor(&p, 1, Side::Right), Some(2));
        assert_eq!(neighbor(&p, 2, Side::Down), Some(3));
        assert_eq!(neighbor(&p, 3, Side::Up), Some(2));
        assert_eq!(neighbor(&p, 3, Side::Left), Some(1));
        assert_eq!(neighbor(&p, 1, Side::Left), None);
        assert_eq!(neighbor(&p, 1, Side::Down), None);
    }

    #[test]
    fn dividers_are_dragged() {
        let mut n = three();
        let d = n.dividers(AREA);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].rect, Rect::new(400.0, 0.0, GAP, 606.0));
        assert_eq!(d[1].path, [1]);
        n.drag(&d[0], 203.0, 0.0);
        assert_eq!(n.places(AREA)[0].1.w, 200.0);
        // Not to nothing.
        n.drag(&d[0], -500.0, 0.0);
        assert!(n.places(AREA)[0].1.w >= LEAST.0 - 0.1);
        let before = n.places(AREA)[1].1.h;
        assert!(n.push(3, Side::Down, 0.1));
        assert!(n.places(AREA)[1].1.h > before);
        assert!(!Node::Leaf(1).push(1, Side::Left, 0.1));
        // The left one has nothing above or below it.
        assert!(!n.push(1, Side::Up, 0.1));
    }
}
