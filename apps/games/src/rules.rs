//! How the card games are played: what lies where, what may be moved, when it is won.

use crate::cards::{Card, Rng, deck};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Klondike,
    FreeCell,
    Spider,
}

/// What a pile is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Stock,
    Waste,
    Cell,
    /// Where the cards end up.
    Home,
    Column,
}

/// Where a pile is: its role, and its place in cards from the left; columns are in the lower
/// row, all else in the upper.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub role: Role,
    pub col: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct State {
    pub piles: Vec<Vec<Card>>,
    pub moves: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rules {
    pub kind: Kind,
    /// Klondike: how many cards are turned over at once.
    pub draw: u8,
    /// Spider: 1, 2 or 4.
    pub suits: u8,
}

/// Cards from one pile to another: from which on, and where to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Move {
    pub from: usize,
    pub index: usize,
    pub to: usize,
}

fn down_one(a: Card, b: Card) -> bool {
    a.rank == b.rank + 1
}

/// The cards from the first on go down one by one in alternating colors.
fn alternating(v: &[Card]) -> bool {
    v.windows(2)
        .all(|w| down_one(w[0], w[1]) && w[0].red() != w[1].red())
}

fn same_suit(v: &[Card]) -> bool {
    v.windows(2)
        .all(|w| down_one(w[0], w[1]) && w[0].suit == w[1].suit)
}

/// The deal of this number in Windows' FreeCell, whose numbers people know.
fn numbered(seed: u32) -> Vec<Card> {
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
        (state >> 16) & 0x7FFF
    };
    // Aces first; clubs, diamonds, hearts, spades of each.
    let mut d: Vec<Card> = (0..52u8)
        .map(|i| Card {
            rank: i / 4 + 1,
            suit: i % 4,
            deck: 0,
            up: true,
        })
        .collect();
    let mut out = Vec::new();
    while !d.is_empty() {
        let n = d.len();
        d.swap(next() as usize % n, n - 1);
        out.extend(d.pop());
    }
    out
}

impl Rules {
    pub fn columns(&self) -> f32 {
        match self.kind {
            Kind::Klondike => 7.0,
            Kind::FreeCell => 8.0,
            Kind::Spider => 10.0,
        }
    }

    pub fn spots(&self) -> Vec<Spot> {
        let s = |role, col| Spot { role, col };
        match self.kind {
            Kind::Klondike => [s(Role::Stock, 0.0), s(Role::Waste, 1.0)]
                .into_iter()
                .chain((3..7).map(|i| s(Role::Home, i as f32)))
                .chain((0..7).map(|i| s(Role::Column, i as f32)))
                .collect(),
            Kind::FreeCell => (0..4)
                .map(|i| s(Role::Cell, i as f32 - 0.06))
                .chain((4..8).map(|i| s(Role::Home, i as f32 + 0.06)))
                .chain((0..8).map(|i| s(Role::Column, i as f32)))
                .collect(),
            Kind::Spider => [s(Role::Stock, 9.0), s(Role::Home, 0.0)]
                .into_iter()
                .chain((0..10).map(|i| s(Role::Column, i as f32)))
                .collect(),
        }
    }

    fn piles(&self, role: Role) -> Vec<usize> {
        let spots = self.spots();
        (0..spots.len())
            .filter(|&i| spots[i].role == role)
            .collect()
    }

    pub fn role(&self, pile: usize) -> Role {
        self.spots()[pile].role
    }

    pub fn deal(&self, seed: u32) -> State {
        let mut piles = vec![Vec::new(); self.spots().len()];
        let mut cards = match self.kind {
            Kind::FreeCell => numbered(seed),
            Kind::Klondike => deck(1, 4),
            Kind::Spider => deck(2, self.suits),
        };
        if self.kind != Kind::FreeCell {
            Rng(u64::from(seed)).shuffle(&mut cards);
        }
        match self.kind {
            Kind::FreeCell => {
                for (i, c) in cards.into_iter().enumerate() {
                    piles[8 + i % 8].push(c);
                }
            }
            Kind::Klondike => {
                for col in 0..7 {
                    for _ in 0..=col {
                        piles[6 + col].extend(cards.pop());
                    }
                }
                piles[0] = cards;
            }
            Kind::Spider => {
                for i in 0..54 {
                    piles[2 + i % 10].extend(cards.pop());
                }
                piles[0] = cards;
            }
        }
        let mut s = State { piles, moves: 0 };
        self.tidy(&mut s);
        s
    }

    /// Turns up what lies on top of the columns, and takes whole suits away (Spider).
    pub fn tidy(&self, s: &mut State) {
        for p in self.piles(Role::Column) {
            if self.kind == Kind::Spider {
                let n = s.piles[p].len();
                if n >= 13 {
                    let run = &s.piles[p][n - 13..];
                    if run[0].rank == 13 && run.iter().all(|c| c.up) && same_suit(run) {
                        let run = s.piles[p].split_off(n - 13);
                        s.piles[1].extend(run);
                    }
                }
            }
            if let Some(c) = s.piles[p].last_mut() {
                c.up = true;
            }
        }
    }

    pub fn won(&self, s: &State) -> bool {
        let home: usize = self
            .piles(Role::Home)
            .iter()
            .map(|&p| s.piles[p].len())
            .sum();
        home == s.piles.iter().map(Vec::len).sum::<usize>()
    }

    /// How many cards may be moved at once to a pile (FreeCell: as many as could be moved one
    /// by one through the free places).
    fn at_once(&self, s: &State, to: usize) -> usize {
        if self.kind != Kind::FreeCell {
            return usize::MAX;
        }
        let free = |role| {
            self.piles(role)
                .iter()
                .filter(|&&p| p != to && s.piles[p].is_empty())
                .count()
        };
        (free(Role::Cell) + 1) << free(Role::Column)
    }

    /// Whether the cards of a pile from one on may be picked up.
    pub fn can_lift(&self, s: &State, pile: usize, index: usize) -> bool {
        let Some(v) = s.piles[pile].get(index..).filter(|v| !v.is_empty()) else {
            return false;
        };
        if !v.iter().all(|c| c.up) {
            return false;
        }
        match self.role(pile) {
            Role::Stock => false,
            Role::Home => self.kind == Kind::Klondike && v.len() == 1,
            Role::Waste | Role::Cell => v.len() == 1,
            Role::Column => match self.kind {
                Kind::Spider => same_suit(v),
                // The largest number there could be a place for.
                Kind::FreeCell => alternating(v) && v.len() <= self.at_once(s, usize::MAX),
                Kind::Klondike => alternating(v),
            },
        }
    }

    pub fn can_drop(&self, s: &State, m: Move) -> bool {
        let Some(&first) = s.piles[m.from].get(m.index) else {
            return false;
        };
        let n = s.piles[m.from].len() - m.index;
        if m.from == m.to || n > self.at_once(s, m.to) {
            return false;
        }
        let top = s.piles[m.to].last().copied();
        match self.role(m.to) {
            Role::Stock | Role::Waste => false,
            Role::Cell => n == 1 && top.is_none(),
            Role::Home => {
                n == 1
                    && self.kind != Kind::Spider
                    && match top {
                        None => first.rank == 1,
                        Some(t) => t.suit == first.suit && down_one(first, t),
                    }
            }
            Role::Column => match (self.kind, top) {
                (Kind::Klondike, None) => first.rank == 13,
                (_, None) => true,
                (Kind::Spider, Some(t)) => t.up && down_one(t, first),
                (_, Some(t)) => t.up && down_one(t, first) && t.red() != first.red(),
            },
        }
    }

    /// Moves cards, if that is allowed.
    pub fn play(&self, s: &mut State, m: Move) -> bool {
        if !self.can_lift(s, m.from, m.index) || !self.can_drop(s, m) {
            return false;
        }
        let v = s.piles[m.from].split_off(m.index);
        s.piles[m.to].extend(v);
        s.moves += 1;
        self.tidy(s);
        true
    }

    /// The stock was clicked: the next cards. `Err` says why not.
    pub fn draw_cards(&self, s: &mut State) -> Result<(), &'static str> {
        match self.kind {
            Kind::FreeCell => return Err(""),
            Kind::Klondike => {
                if s.piles[0].is_empty() {
                    if s.piles[1].is_empty() {
                        return Err("There are no more cards");
                    }
                    // Over again.
                    let mut v = std::mem::take(&mut s.piles[1]);
                    v.reverse();
                    v.iter_mut().for_each(|c| c.up = false);
                    s.piles[0] = v;
                } else {
                    for _ in 0..self.draw {
                        if let Some(c) = s.piles[0].pop() {
                            s.piles[1].push(Card { up: true, ..c });
                        }
                    }
                }
            }
            Kind::Spider => {
                if s.piles[0].is_empty() {
                    return Err("There are no more cards");
                }
                let columns = self.piles(Role::Column);
                if columns.iter().any(|&p| s.piles[p].is_empty()) {
                    return Err("Every column needs a card first");
                }
                for p in columns {
                    if let Some(c) = s.piles[0].pop() {
                        s.piles[p].push(Card { up: true, ..c });
                    }
                }
                self.tidy(s);
            }
        }
        s.moves += 1;
        Ok(())
    }

    /// Where the top card of a pile can go home to.
    pub fn home_of(&self, s: &State, pile: usize) -> Option<Move> {
        let index = s.piles[pile].len().checked_sub(1)?;
        if self.role(pile) == Role::Home || !self.can_lift(s, pile, index) {
            return None;
        }
        self.piles(Role::Home)
            .into_iter()
            .map(|to| Move {
                from: pile,
                index,
                to,
            })
            .find(|m| self.can_drop(s, *m))
    }

    /// Nothing is hidden any more: what is left can be done without thinking.
    pub fn can_finish(&self, s: &State) -> bool {
        self.kind != Kind::Spider
            && !self.won(s)
            && s.piles.iter().flatten().all(|c| c.up)
            && (self.kind == Kind::FreeCell || s.piles[1].len() <= 1)
            && (self.kind == Kind::Klondike || self.all_falling(s))
    }

    /// Every column goes down all the way, so nothing lies on anything it must not.
    fn all_falling(&self, s: &State) -> bool {
        self.piles(Role::Column)
            .iter()
            .all(|&p| s.piles[p].windows(2).all(|w| w[0].rank >= w[1].rank))
    }

    /// The next move of finishing.
    pub fn finish_step(&self, s: &State) -> Option<Move> {
        // The lowest card first, so that none waits for another.
        (0..s.piles.len())
            .filter_map(|p| self.home_of(s, p))
            .min_by_key(|m| s.piles[m.from][m.index].rank)
    }

    /// The best place for cards that were clicked twice: home, or where they fit.
    pub fn best(&self, s: &State, pile: usize, index: usize) -> Option<Move> {
        if index + 1 == s.piles[pile].len()
            && let Some(m) = self.home_of(s, pile)
        {
            return Some(m);
        }
        if !self.can_lift(s, pile, index) {
            return None;
        }
        // Of equal ones, the first.
        (0..s.piles.len())
            .rev()
            .filter(|&to| self.role(to) != Role::Home)
            .map(|to| Move {
                from: pile,
                index,
                to,
            })
            .filter(|m| self.can_drop(s, *m))
            .max_by_key(|m| self.worth(s, *m))
    }

    /// How good a move looks; 0 and less is not worth a hint.
    fn worth(&self, s: &State, m: Move) -> i32 {
        let v = &s.piles[m.from];
        let card = v[m.index];
        let under = m.index.checked_sub(1).map(|i| v[i]);
        let to = &s.piles[m.to];
        match (self.role(m.from), self.role(m.to)) {
            (Role::Home, _) => -10,
            (_, Role::Home) => 60 - i32::from(card.rank),
            (_, Role::Cell) => 1,
            (from, Role::Column) => {
                let mut w = 5;
                if let Some(t) = to.last() {
                    if self.kind == Kind::Spider {
                        w += if t.suit == card.suit { 22 } else { 2 };
                    }
                } else {
                    // To an empty column: only what uncovers something.
                    w -= 4;
                    if under.is_none() {
                        return -5;
                    }
                }
                match (from, under) {
                    (Role::Column, Some(u)) if !u.up => w += 30,
                    (Role::Column, None) => w += 18,
                    (Role::Column, Some(u)) => {
                        // Off something it fits on already: mostly going round in circles.
                        let fits = down_one(u, card)
                            && match self.kind {
                                Kind::Spider => u.suit == card.suit,
                                _ => u.red() != card.red(),
                            };
                        let no_better = self.kind == Kind::Spider
                            && down_one(u, card)
                            && to.last().is_some_and(|t| t.suit != card.suit);
                        if fits || no_better {
                            w -= 30;
                        }
                    }
                    (Role::Waste, _) => w += 20,
                    (Role::Cell, _) => w += 15,
                    _ => {}
                }
                w
            }
            _ => -10,
        }
    }

    /// A move to make.
    pub fn hint(&self, s: &State) -> Option<Move> {
        let n = s.piles.len();
        let mut best: Option<(i32, Move)> = None;
        for from in 0..n {
            for index in 0..s.piles[from].len() {
                if !self.can_lift(s, from, index) {
                    continue;
                }
                for to in 0..n {
                    let m = Move { from, index, to };
                    if !self.can_drop(s, m) {
                        continue;
                    }
                    let w = self.worth(s, m);
                    if w > 0 && best.is_none_or(|(b, _)| w > b) {
                        best = Some((w, m));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Rules; 5] = [
        Rules {
            kind: Kind::Klondike,
            draw: 1,
            suits: 4,
        },
        Rules {
            kind: Kind::Klondike,
            draw: 3,
            suits: 4,
        },
        Rules {
            kind: Kind::FreeCell,
            draw: 1,
            suits: 4,
        },
        Rules {
            kind: Kind::Spider,
            draw: 1,
            suits: 1,
        },
        Rules {
            kind: Kind::Spider,
            draw: 1,
            suits: 4,
        },
    ];

    fn card(s: &str) -> Card {
        let (r, u) = s.split_at(s.len() - 1);
        let rank = match r {
            "A" => 1,
            "J" => 11,
            "Q" => 12,
            "K" => 13,
            n => n.parse().unwrap(),
        };
        Card {
            rank,
            suit: "CDHS".find(u).unwrap() as u8,
            deck: 0,
            up: true,
        }
    }

    fn cards(s: &str) -> Vec<Card> {
        s.split_whitespace().map(card).collect()
    }

    /// The deal number 1 and 617 everybody's FreeCell has.
    #[test]
    fn known_deals() {
        let d = ALL[2].deal(1);
        let row: Vec<Card> = (8..16).map(|p| d.piles[p][0]).collect();
        assert_eq!(row, cards("JD 2D 9H JC 5D 7H 7C 5H"));
        let last: Vec<Card> = (8..12).map(|p| *d.piles[p].last().unwrap()).collect();
        assert_eq!(last, cards("6S 9C 2H 6H"));
        let d = ALL[2].deal(617);
        let row: Vec<Card> = (8..16).map(|p| d.piles[p][0]).collect();
        assert_eq!(row, cards("7D AD 5C 3S 5S 8C 2D AH"));
    }

    #[test]
    fn deals() {
        for r in ALL {
            let s = r.deal(5);
            let n: usize = s.piles.iter().map(Vec::len).sum();
            assert_eq!(n, if r.kind == Kind::Spider { 104 } else { 52 });
            assert!(!r.won(&s));
        }
        let s = ALL[0].deal(9);
        assert_eq!(s.piles[0].len(), 24);
        assert_eq!(s.piles[12].len(), 7);
        assert_eq!(s.piles[12].iter().filter(|c| c.up).count(), 1);
        let s = ALL[3].deal(9);
        assert_eq!(
            (s.piles[0].len(), s.piles[2].len(), s.piles[11].len()),
            (50, 6, 5)
        );
    }

    /// Games played at random: cards are never lost and every move keeps to the rules.
    #[test]
    fn played_at_random() {
        for r in ALL {
            for seed in 1..30 {
                let mut s = r.deal(seed);
                let mut ids: Vec<usize> = s.piles.iter().flatten().map(|c| c.id()).collect();
                ids.sort_unstable();
                for _ in 0..150 {
                    match r.hint(&s) {
                        Some(m) => assert!(r.play(&mut s, m)),
                        None => {
                            if r.draw_cards(&mut s).is_err() {
                                break;
                            }
                        }
                    }
                }
                let mut now: Vec<usize> = s.piles.iter().flatten().map(|c| c.id()).collect();
                now.sort_unstable();
                assert_eq!(ids, now);
            }
        }
    }

    #[test]
    fn klondike() {
        let r = ALL[0];
        let mut s = State {
            piles: vec![Vec::new(); 13],
            moves: 0,
        };
        s.piles[6] = cards("9H 8S 7D");
        s.piles[7] = cards("10C");
        s.piles[8] = cards("QH KS");
        s.piles[1] = cards("AC 2C");
        let m = |from, index, to| Move { from, index, to };
        assert!(r.can_lift(&s, 6, 1) && r.can_lift(&s, 6, 0));
        assert!(!r.can_lift(&s, 8, 0)); // a queen on no king
        assert!(r.can_drop(&s, m(6, 0, 7)));
        assert!(!r.can_drop(&s, m(6, 1, 7)));
        assert!(r.can_drop(&s, m(8, 1, 9)) && !r.can_drop(&s, m(7, 0, 9)));
        assert!(!r.can_drop(&s, m(1, 1, 2)) && !r.can_lift(&s, 1, 0));
        assert!(r.play(&mut s, m(6, 0, 7)));
        assert_eq!(s.piles[7], cards("10C 9H 8S 7D"));
        s.piles[1].pop();
        assert!(r.play(&mut s, m(1, 0, 4)));
        s.piles[1] = cards("2C");
        assert_eq!(r.home_of(&s, 1), Some(m(1, 0, 4)));
        // Turning over, and starting again.
        s.piles[0] = cards("3D 4D")
            .into_iter()
            .map(|c| Card { up: false, ..c })
            .collect();
        s.piles[1].clear();
        assert!(r.draw_cards(&mut s).is_ok());
        assert!(s.piles[1][0] == card("4D"));
        assert!(r.draw_cards(&mut s).is_ok() && r.draw_cards(&mut s).is_ok());
        assert_eq!((s.piles[0].len(), s.piles[1].len()), (2, 0));
        assert_eq!(s.piles[0][1].rank, 4);
    }

    #[test]
    fn freecell() {
        let r = ALL[2];
        let mut s = State {
            piles: vec![Vec::new(); 16],
            moves: 0,
        };
        for p in 9..16 {
            s.piles[p] = cards("KC");
        }
        s.piles[8] = cards("9H 8S 7D 6C 5H 4S");
        s.piles[9] = cards("10C");
        let m = |from, index, to| Move { from, index, to };
        // Four free cells: five cards at once.
        assert!(r.can_lift(&s, 8, 1) && !r.can_lift(&s, 8, 0));
        s.piles[0] = cards("2D");
        assert!(!r.can_lift(&s, 8, 1) && r.can_lift(&s, 8, 2));
        // A free column doubles it, unless it is the one they go to.
        s.piles[15].clear();
        assert!(r.can_drop(&s, m(8, 0, 9)));
        assert!(!r.can_drop(&s, m(8, 1, 15)) && r.can_drop(&s, m(8, 2, 15)));
        assert!(r.can_drop(&s, m(0, 0, 1)) && !r.can_drop(&s, m(8, 5, 0)));
    }

    #[test]
    fn spider() {
        let r = ALL[4];
        let mut s = State {
            piles: vec![Vec::new(); 12],
            moves: 0,
        };
        s.piles[2] = cards("KS QS JS 10S 9S 8S 7S 6S 5S 4S 3S 2S");
        s.piles[3] = cards("2H AS");
        s.piles[4] = cards("2H AH");
        let m = |from, index, to| Move { from, index, to };
        assert!(!r.can_lift(&s, 3, 0) && r.can_lift(&s, 4, 0));
        assert!(r.draw_cards(&mut s).is_err());
        assert!(r.play(&mut s, m(3, 1, 2)));
        assert!(s.piles[2].is_empty());
        assert_eq!(s.piles[1].len(), 13);
    }

    #[test]
    fn finishing() {
        let r = ALL[0];
        let mut s = State {
            piles: vec![Vec::new(); 13],
            moves: 0,
        };
        s.piles[6] = cards("2C AC");
        s.piles[7] = cards("2D AD");
        assert!(r.can_finish(&s));
        while let Some(m) = r.finish_step(&s) {
            assert!(r.play(&mut s, m));
        }
        assert!(r.won(&s) && !r.can_finish(&s));
    }
}
