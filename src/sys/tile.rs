//! Joined windows: how a few windows share one place. Everything here is pure; `ui::tiling` keeps the windows and moves them.
//!
//! Windows float until they are joined. Joined ones form a tree: a place is one window's, or it is cut in two, side by side
//! or one above the other, and each part is a place again. Where a window goes follows from the tree and the place the whole
//! of it has, so nothing ever overlaps and the rest closes up when one leaves. One that is only away for a while (minimized,
//! or taken out) keeps its part of the tree and takes no room: when it returns, it is where it was, at the size it had.
//!
//! Places here are bare: they meet, and the gap is taken off afterwards (`snap::with_gap`).

use windows::Win32::Foundation::RECT;

use super::snap::Arrow;

/// A window, by its handle.
pub type Id = isize;

/// How a place is cut in two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Side by side.
    Across,
    /// One above the other.
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    One(Id),
    Two(Box<Split>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub way: Way,
    /// The first one's part of the whole, 0..1.
    pub share: f32,
    pub first: Node,
    pub second: Node,
}

/// An edge two places share, once it was pulled: where it is, and the first one's part in per cent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub way: Way,
    pub at: RECT,
    pub first: i32,
}

/// What the tree asks about its windows.
pub struct Ask<'a> {
    /// Takes no room now (minimized, taken out).
    pub away: &'a dyn Fn(Id) -> bool,
    /// The least a window can be, with the gap around it: (width, height).
    pub least: &'a dyn Fn(Id) -> (i32, i32),
}

/// What came of looking for a window's side in a tree.
enum Pull {
    NotHere,
    /// The window is here, and its side is the edge of this whole place.
    Outer,
    Moved(Edge),
}

fn len(r: RECT, way: Way) -> i32 {
    match way {
        Way::Across => r.right - r.left,
        Way::Down => r.bottom - r.top,
    }
}

/// `r` cut at `at` from its start.
fn cut_at(r: RECT, way: Way, at: i32) -> (RECT, RECT) {
    match way {
        Way::Across => (RECT { right: r.left + at, ..r }, RECT { left: r.left + at, ..r }),
        Way::Down => (RECT { bottom: r.top + at, ..r }, RECT { top: r.top + at, ..r }),
    }
}

impl Split {
    /// Where it is cut, from its start: by the share, but no part smaller than what is in it can be. Too little room for
    /// both: each gets its part of what they ask for.
    fn at(&self, r: RECT, ask: &Ask) -> i32 {
        self.limit((self.share * len(r, self.way) as f32).round() as i32, r, ask)
    }

    fn limit(&self, at: i32, r: RECT, ask: &Ask) -> i32 {
        let all = len(r, self.way);
        let (a, b) = (self.first.least(self.way, ask), self.second.least(self.way, ask));
        if a + b <= all { at.clamp(a, all - b) } else { (a as f32 / (a + b) as f32 * all as f32).round() as i32 }
    }

    /// Cuts it at screen coordinate `to`, as far as its windows let it.
    fn pull(&mut self, to: i32, r: RECT, ask: &Ask) -> Edge {
        let start = if self.way == Way::Across { r.left } else { r.top };
        let at = self.limit(to - start, r, ask);
        self.share = at as f32 / len(r, self.way).max(1) as f32;
        let (a, _) = cut_at(r, self.way, at);
        let line = match self.way {
            Way::Across => RECT { left: a.right, ..a },
            Way::Down => RECT { top: a.bottom, ..a },
        };
        Edge { way: self.way, at: line, first: (self.share * 100.0).round() as i32 }
    }
}

impl Node {
    pub fn ids(&self) -> Vec<Id> {
        match self {
            Node::One(id) => vec![*id],
            Node::Two(s) => [s.first.ids(), s.second.ids()].concat(),
        }
    }

    pub fn has(&self, id: Id) -> bool {
        match self {
            Node::One(x) => *x == id,
            Node::Two(s) => s.first.has(id) || s.second.has(id),
        }
    }

    /// Whether anything in it takes room.
    fn here(&self, ask: &Ask) -> bool {
        match self {
            Node::One(id) => !(ask.away)(*id),
            Node::Two(s) => s.first.here(ask) || s.second.here(ask),
        }
    }

    /// The least it can be, that way.
    pub fn least(&self, way: Way, ask: &Ask) -> i32 {
        match self {
            Node::One(id) if (ask.away)(*id) => 0,
            Node::One(id) => {
                let (w, h) = (ask.least)(*id);
                if way == Way::Across { w } else { h }
            }
            Node::Two(s) => {
                let (a, b) = (s.first.least(way, ask), s.second.least(way, ask));
                if s.way == way { a + b } else { a.max(b) }
            }
        }
    }

    /// Whether everything in it fits in `r`.
    pub fn fits(&self, r: RECT, ask: &Ask) -> bool {
        self.least(Way::Across, ask) <= len(r, Way::Across) && self.least(Way::Down, ask) <= len(r, Way::Down)
    }

    /// Where each window that takes room goes, when the whole of it has `r`.
    pub fn places(&self, r: RECT, ask: &Ask) -> Vec<(Id, RECT)> {
        match self {
            Node::One(id) if (ask.away)(*id) => Vec::new(),
            Node::One(id) => vec![(*id, r)],
            Node::Two(s) => match (s.first.here(ask), s.second.here(ask)) {
                (true, true) => {
                    let (a, b) = cut_at(r, s.way, s.at(r, ask));
                    [s.first.places(a, ask), s.second.places(b, ask)].concat()
                }
                (true, false) => s.first.places(r, ask),
                _ => s.second.places(r, ask),
            },
        }
    }

    /// Puts `id` on the `side` half of what `to` has. `share`: the newcomer's part.
    pub fn beside(&mut self, to: Id, id: Id, side: Arrow, share: f32) -> bool {
        match self {
            Node::One(x) if *x == to => {
                let way = if matches!(side, Arrow::Left | Arrow::Right) { Way::Across } else { Way::Down };
                let (first, second, share) = match side {
                    Arrow::Left | Arrow::Up => (id, to, share),
                    _ => (to, id, 1.0 - share),
                };
                *self = Node::Two(Box::new(Split { way, share, first: Node::One(first), second: Node::One(second) }));
                true
            }
            Node::One(_) => false,
            Node::Two(s) => s.first.beside(to, id, side, share) || s.second.beside(to, id, side, share),
        }
    }

    /// Without `id`: what it was cut from is whole again (None: nothing is left).
    pub fn without(self, id: Id) -> Option<Node> {
        match self {
            Node::One(x) => (x != id).then_some(self),
            Node::Two(s) => {
                let Split { way, share, first, second } = *s;
                match (first.without(id), second.without(id)) {
                    (Some(first), Some(second)) => Some(Node::Two(Box::new(Split { way, share, first, second }))),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    /// Every `a` becomes `b` and every `b` becomes `a`: two windows trade places.
    pub fn trade(&mut self, a: Id, b: Id) {
        match self {
            Node::One(x) if *x == a => *x = b,
            Node::One(x) if *x == b => *x = a,
            Node::One(_) => {}
            Node::Two(s) => {
                s.first.trade(a, b);
                s.second.trade(a, b);
            }
        }
    }

    /// Moves the side `side` of window `id` to screen coordinate `to`. What lies beyond that edge gives or takes the room.
    /// None: that side is the edge of the whole.
    pub fn pull(&mut self, id: Id, side: Arrow, to: i32, r: RECT, ask: &Ask) -> Option<Edge> {
        match self.pull_in(id, side, to, r, ask) {
            Pull::Moved(e) => Some(e),
            _ => None,
        }
    }

    fn pull_in(&mut self, id: Id, side: Arrow, to: i32, r: RECT, ask: &Ask) -> Pull {
        let s = match self {
            Node::One(x) => return if *x == id { Pull::Outer } else { Pull::NotHere },
            Node::Two(s) => s,
        };
        match (s.first.here(ask), s.second.here(ask)) {
            (true, true) => {}
            (true, false) => return s.first.pull_in(id, side, to, r, ask),
            _ => return s.second.pull_in(id, side, to, r, ask),
        }
        let (a, b) = cut_at(r, s.way, s.at(r, ask));
        // The side of the first that meets the second, and the other way round.
        let (end, start) = if s.way == Way::Across { (Arrow::Right, Arrow::Left) } else { (Arrow::Down, Arrow::Up) };
        match s.first.pull_in(id, side, to, a, ask) {
            Pull::Outer if side == end => return Pull::Moved(s.pull(to, r, ask)),
            Pull::NotHere => {}
            done => return done,
        }
        match s.second.pull_in(id, side, to, b, ask) {
            Pull::Outer if side == start => Pull::Moved(s.pull(to, r, ask)),
            done => done,
        }
    }

    /// The cut `id` shares with what is beside it is turned: side by side becomes one above the other, and back.
    pub fn turn(&mut self, id: Id, ask: &Ask) -> bool {
        let Node::Two(s) = self else { return false };
        if s.first.turn(id, ask) || s.second.turn(id, ask) {
            return true;
        }
        let ours = (s.first.has(id) || s.second.has(id)) && s.first.here(ask) && s.second.here(ask);
        if ours {
            s.way = if s.way == Way::Across { Way::Down } else { Way::Across };
        }
        ours
    }

    /// How many lie in a row that way.
    fn row(&self, way: Way, ask: &Ask) -> usize {
        match self {
            Node::Two(s) if s.way == way && s.first.here(ask) && s.second.here(ask) => s.first.row(way, ask) + s.second.row(way, ask),
            Node::Two(s) if !s.first.here(ask) => s.second.row(way, ask),
            Node::Two(s) if !s.second.here(ask) => s.first.row(way, ask),
            _ => 1,
        }
    }

    /// Everything that lies in a row gets the same share of it.
    pub fn even(&mut self, ask: &Ask) {
        if let Node::Two(s) = self {
            if s.first.here(ask) && s.second.here(ask) {
                let (a, b) = (s.first.row(s.way, ask), s.second.row(s.way, ask));
                s.share = a as f32 / (a + b) as f32;
            }
            s.first.even(ask);
            s.second.even(ask);
        }
    }
}

/// Arranges windows over a place of `w` x `h`: the first gets half of it, the next half of what is left, each time along
/// the longer side. None: there are none.
pub fn dwindle(ids: &[Id], w: i32, h: i32) -> Option<Node> {
    let (first, rest) = ids.split_first()?;
    let way = if w >= h { Way::Across } else { Way::Down };
    let (w, h) = if way == Way::Across { (w / 2, h) } else { (w, h / 2) };
    Some(match dwindle(rest, w, h) {
        Some(second) => Node::Two(Box::new(Split { way, share: 0.5, first: Node::One(*first), second })),
        None => Node::One(*first),
    })
}

/// The half of `r` on that side.
pub fn half(r: RECT, side: Arrow) -> RECT {
    let (x, y) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    match side {
        Arrow::Left => RECT { right: x, ..r },
        Arrow::Right => RECT { left: x, ..r },
        Arrow::Up => RECT { bottom: y, ..r },
        Arrow::Down => RECT { top: y, ..r },
    }
}

/// The side of `r` the point is nearest to, measured in parts of its width and height.
pub fn side_at(r: RECT, x: i32, y: i32) -> Arrow {
    let u = (x - r.left) as f32 / (r.right - r.left).max(1) as f32;
    let v = (y - r.top) as f32 / (r.bottom - r.top).max(1) as f32;
    [(u, Arrow::Left), (1.0 - u, Arrow::Right), (v, Arrow::Up), (1.0 - v, Arrow::Down)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Arrow::Right, |x| x.1)
}

/// The bare place of a window that shows at `r`: `snap::with_gap` turned round. A side no farther from the edge of `work`
/// than the gap is at that edge.
pub fn bare(r: RECT, work: RECT, gap: i32) -> RECT {
    let (near, far) = (gap / 2, gap - gap / 2);
    RECT {
        left: if r.left - gap <= work.left { work.left } else { r.left - far },
        top: if r.top - gap <= work.top { work.top } else { r.top - far },
        right: if r.right + gap >= work.right { work.right } else { r.right + near },
        bottom: if r.bottom + gap >= work.bottom { work.bottom } else { r.bottom + near },
    }
}

/// A place on a screen with work area `from`, on one with work area `to`: the same parts of it.
pub fn refit(r: RECT, from: RECT, to: RECT) -> RECT {
    let side = |v: i32, f: (i32, i32), t: (i32, i32)| t.0 + ((v - f.0) as f32 / (f.1 - f.0).max(1) as f32 * (t.1 - t.0) as f32).round() as i32;
    let x = |v| side(v, (from.left, from.right), (to.left, to.right));
    let y = |v| side(v, (from.top, from.bottom), (to.top, to.bottom));
    RECT { left: x(r.left), top: y(r.top), right: x(r.right), bottom: y(r.bottom) }
}

/// `r` moved until it is whole on `work` (cut to it when it is larger).
pub fn inside(r: RECT, work: RECT) -> RECT {
    let side = |a: i32, b: i32, lo: i32, hi: i32| {
        let size = (b - a).min(hi - lo);
        let a = a.clamp(lo, hi - size);
        (a, a + size)
    };
    let (left, right) = side(r.left, r.right, work.left, work.right);
    let (top, bottom) = side(r.top, r.bottom, work.top, work.bottom);
    RECT { left, top, right, bottom }
}

/// Which sides a window was pulled by, when it went from `a` to `b` and at most one side each way moved: a window that was
/// resized. None: it was moved. `by`: how much counts as a change.
pub fn pulled(a: RECT, b: RECT, by: i32) -> Option<Vec<(Arrow, i32)>> {
    let off = |x: i32, y: i32| (x - y).abs() > by;
    if off(a.left, b.left) && off(a.right, b.right) || off(a.top, b.top) && off(a.bottom, b.bottom) {
        return None;
    }
    let all = [(Arrow::Left, a.left, b.left), (Arrow::Right, a.right, b.right), (Arrow::Up, a.top, b.top), (Arrow::Down, a.bottom, b.bottom)];
    Some(all.into_iter().filter(|(_, x, y)| off(*x, *y)).map(|(s, _, y)| (s, y)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::snap::with_gap;

    const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    fn all(n: &Node, away: &[Id], least: &[(Id, (i32, i32))]) -> Vec<(Id, RECT)> {
        n.places(WORK, &Ask { away: &|i| away.contains(&i), least: &|i| least.iter().find(|x| x.0 == i).map_or((100, 100), |x| x.1) })
    }

    fn plain() -> Ask<'static> {
        Ask { away: &|_| false, least: &|_| (100, 100) }
    }

    /// 1 on the left half; on the right 2 above 3.
    fn three() -> Node {
        let mut n = Node::One(1);
        assert!(n.beside(1, 2, Arrow::Right, 0.5) && n.beside(2, 3, Arrow::Down, 0.5));
        n
    }

    #[test]
    fn a_window_takes_half_of_the_place_of_another() {
        assert_eq!(all(&three(), &[], &[]), [(1, r(0, 0, 960, 1040)), (2, r(960, 0, 1920, 520)), (3, r(960, 520, 1920, 1040))]);
        // On the left or above, it comes first.
        let mut n = Node::One(1);
        n.beside(1, 2, Arrow::Left, 0.25);
        assert_eq!(all(&n, &[], &[]), [(2, r(0, 0, 480, 1040)), (1, r(480, 0, 1920, 1040))]);
        assert!(!n.beside(9, 3, Arrow::Up, 0.5), "not beside one that is not there");
    }

    #[test]
    fn the_rest_closes_up_and_one_that_returns_is_where_it_was() {
        let n = three();
        assert_eq!(all(&n, &[2], &[]), [(1, r(0, 0, 960, 1040)), (3, r(960, 0, 1920, 1040))]);
        assert_eq!(all(&n, &[2, 3], &[]), [(1, WORK)]);
        assert_eq!(all(&n, &[1, 2, 3], &[]), []);
        // Closed for good: the same, and the tree is smaller.
        let less = n.clone().without(1).unwrap();
        assert_eq!(all(&less, &[], &[]), [(2, r(0, 0, 1920, 520)), (3, r(0, 520, 1920, 1040))]);
        assert_eq!(less.without(2).unwrap(), Node::One(3));
        assert_eq!(Node::One(3).without(3), None);
    }

    #[test]
    fn an_edge_moves_both_sides_and_stops_at_the_least() {
        let mut n = three();
        let e = n.pull(1, Arrow::Right, 1305, WORK, &plain()).unwrap();
        assert_eq!((e.first, e.way, e.at), (68, Way::Across, r(1305, 0, 1305, 1040)));
        assert_eq!(all(&n, &[], &[]), [(1, r(0, 0, 1305, 1040)), (2, r(1305, 0, 1920, 520)), (3, r(1305, 520, 1920, 1040))]);
        // The same edge, from the other side of it, by a window that is only a part of that side.
        n.pull(3, Arrow::Left, 960, WORK, &plain()).unwrap();
        assert_eq!(all(&n, &[], &[])[0].1, r(0, 0, 960, 1040));
        // The edge between the two on the right.
        n.pull(2, Arrow::Down, 300, WORK, &plain()).unwrap();
        assert_eq!(all(&n, &[], &[])[2].1, r(960, 300, 1920, 1040));
        // The edges of the whole are nobody's to share.
        assert!(n.pull(1, Arrow::Left, 50, WORK, &plain()).is_none() && n.pull(2, Arrow::Up, 50, WORK, &plain()).is_none());
        assert!(n.pull(9, Arrow::Up, 50, WORK, &plain()).is_none());
        // Never smaller than an app can be, also when it stands behind another of its side.
        let ask = Ask { away: &|_| false, least: &|i| if i == 3 { (700, 100) } else { (100, 100) } };
        n.pull(1, Arrow::Right, 1900, WORK, &ask).unwrap();
        assert_eq!(n.places(WORK, &ask)[0].1.right, 1220);
        // One that is away is no edge: what is beyond it is.
        let ask = Ask { away: &|i| i == 2, least: &|_| (100, 100) };
        assert!(n.pull(3, Arrow::Up, 50, WORK, &ask).is_none());
        n.pull(3, Arrow::Left, 500, WORK, &ask).unwrap();
        assert_eq!(n.places(WORK, &ask), [(1, r(0, 0, 500, 1040)), (3, r(500, 0, 1920, 1040))]);
    }

    #[test]
    fn an_app_that_cannot_be_that_small_gets_what_it_needs() {
        let n = three();
        let p = all(&n, &[], &[(1, (1200, 100))]);
        assert_eq!((p[0].1, p[1].1.left), (r(0, 0, 1200, 1040), 1200));
        let ask = Ask { away: &|_| false, least: &|_| (1000, 100) };
        assert!(!n.fits(WORK, &ask) && n.fits(WORK, &plain()));
        // Both ask for too much: each its part, and none outside.
        assert_eq!(n.places(WORK, &ask)[0].1, r(0, 0, 960, 1040));
    }

    #[test]
    fn turned_evened_and_traded() {
        let mut n = three();
        assert!(n.turn(3, &plain()));
        assert_eq!(all(&n, &[], &[]), [(1, r(0, 0, 960, 1040)), (2, r(960, 0, 1440, 1040)), (3, r(1440, 0, 1920, 1040))]);
        // Three in a row: a third each.
        n.even(&plain());
        assert_eq!(all(&n, &[], &[]).iter().map(|x| x.1.right - x.1.left).collect::<Vec<_>>(), [640, 640, 640]);
        n.trade(1, 3);
        assert_eq!(n.ids(), [3, 2, 1]);
        // 2 is away: the cut 1 shares is the one with 3.
        let mut n = three();
        assert!(n.turn(3, &Ask { away: &|i| i == 2, least: &|_| (100, 100) }));
        assert_eq!(all(&n, &[2], &[]), [(1, r(0, 0, 1920, 520)), (3, r(0, 520, 1920, 1040))]);
        assert!(!Node::One(1).turn(1, &plain()));
        // One above the other counts as one in the row beside it.
        let mut n = three();
        n.pull(1, Arrow::Right, 1500, WORK, &plain());
        n.even(&plain());
        assert_eq!(n, three());
    }

    #[test]
    fn tidied_over_the_whole_place() {
        let n = dwindle(&[1, 2, 3, 4], 1920, 1040).unwrap();
        assert_eq!(all(&n, &[], &[]), [(1, r(0, 0, 960, 1040)), (2, r(960, 0, 1920, 520)), (3, r(960, 520, 1440, 1040)), (4, r(1440, 520, 1920, 1040))]);
        assert_eq!(dwindle(&[7], 100, 100), Some(Node::One(7)));
        assert_eq!(dwindle(&[], 100, 100), None);
    }

    #[test]
    fn the_gap_goes_on_and_comes_off() {
        for gap in [0, 7, 8] {
            for place in [r(0, 0, 960, 1040), r(960, 520, 1920, 1040), r(300, 200, 1100, 800), WORK] {
                assert_eq!(bare(with_gap(place, WORK, gap), WORK, gap), place, "{gap}");
            }
        }
        // Between two of the same place, and around them, it is as wide.
        let p = all(&three(), &[], &[]);
        let g: Vec<RECT> = p.iter().map(|x| with_gap(x.1, WORK, 8)).collect();
        assert_eq!((g[0].left, g[1].left - g[0].right, g[2].top - g[1].bottom, WORK.right - g[2].right), (8, 8, 8, 8));
    }

    #[test]
    fn the_half_that_lights_up() {
        let w = r(100, 100, 1100, 500);
        assert_eq!(side_at(w, 150, 300), Arrow::Left);
        assert_eq!(side_at(w, 1000, 300), Arrow::Right);
        assert_eq!(side_at(w, 600, 110), Arrow::Up);
        assert_eq!(side_at(w, 600, 480), Arrow::Down);
        assert_eq!(half(w, Arrow::Down), r(100, 300, 1100, 500));
        assert_eq!(half(w, Arrow::Left), r(100, 100, 600, 500));
    }

    #[test]
    fn resized_or_moved() {
        let a = r(100, 100, 500, 400);
        assert_eq!(pulled(a, r(100, 100, 600, 400), 2), Some(vec![(Arrow::Right, 600)]));
        assert_eq!(pulled(a, r(50, 100, 500, 450), 2), Some(vec![(Arrow::Left, 50), (Arrow::Down, 450)]));
        assert_eq!(pulled(a, r(101, 99, 500, 401), 2), Some(vec![]), "as good as where it was");
        assert_eq!(pulled(a, r(150, 100, 550, 400), 2), None);
        assert_eq!(pulled(a, r(100, 90, 600, 390), 2), None);
    }

    #[test]
    fn a_place_on_another_screen() {
        let to = r(1920, 0, 3200, 984);
        assert_eq!(refit(WORK, WORK, to), to);
        assert_eq!(refit(r(960, 0, 1920, 1040), WORK, to), r(2560, 0, 3200, 984));
        assert_eq!(inside(r(-50, 900, 450, 1200), WORK), r(0, 740, 500, 1040));
        assert_eq!(inside(r(-50, 0, 2500, 100), WORK), r(0, 0, 1920, 100));
    }
}
