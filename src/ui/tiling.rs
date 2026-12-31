//! Tiling, with you at the wheel: windows float until you join them, and only joined ones move together. How joined windows
//! share a place is `sys::tile`; here are the windows, the keys, the drags and what is drawn over them.
//!
//! * **Mark** a half of the window in front (a key): the next app that opens goes there, joined to it.
//! * **Shift and drag** a window over another: the half under the pointer lights up, and letting go joins the two.
//! * **The edge between two** is their own border: pull it, and the one beside it gives or takes the room.
//! * **Ctrl and drag** moves all that are joined; a plain drag takes one out, and the rest close up.
//! * **By key**: take one out and put it back, turn two, even them out, arrange everything once.
//!
//! Windows tells of what happens to a joined window otherwise (it closes, is minimized, goes to another desktop, is snapped
//! by Windows): its program is listened to as long as it is joined, and a moment after the last word Hull looks at every
//! joined window and puts right what has to be (`look`). Nothing is listened to while nothing is joined or marked.
//!
//! No window is moved in steps: joined ones take their places at once, as anything a key does.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::draw::{self, Surface, Text, theme};
use super::gdi;
use crate::sys::snap::{self, Arrow};
use crate::sys::tile::{self, Ask, Edge, Id, Node, Way};
use crate::sys::{arrange, desktops, tasks};
use crate::util;

/// A window is taken to be no smaller than this until it says so by not getting smaller (pixels at 100%).
const LEAST: (i32, i32) = (200, 120);
/// How much of a difference between where a window is and where it was put is one (pixels).
const OFF: i32 = 3;
/// How long after it was joined a window that puts itself somewhere else is put back: many apps go to where they were last
/// time once their window is open.
const SETTLES: Duration = Duration::from_millis(1500);
/// How long a window that opens has to become an app's window.
const OPENS: Duration = Duration::from_secs(4);

const TIMER_LOOK: usize = 1;
const TIMER_DRAG: usize = 2;
const TIMER_NEW: usize = 3;

const NOT_JOINED: &str = "This window is not joined to another";
const NO_ROOM: &str = "There is not enough room for both there";
const ITS_SIZE: &str = "That window keeps its own size, so it cannot be joined";

/// Windows that are joined: they share `area` (bare, see `tile`) as the tree says.
#[derive(Clone, Debug)]
struct Group {
    tree: Node,
    area: RECT,
    /// The work area of the screen it is on, to notice when that changes.
    work: RECT,
    /// The desktop it is on, counted from 0.
    desk: usize,
}

/// How a joined window is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rest {
    Up,
    Minimized,
    /// Fills the screen, over the others; its place is kept.
    Filled,
}

/// What is known of a window that is joined.
#[derive(Clone, Debug)]
struct Known {
    rest: Rest,
    /// Taken out: it floats, and its place is kept.
    out: bool,
    /// The least it was seen to be (pixels, without a gap).
    least: Option<(i32, i32)>,
    /// Where it showed once it was put in its place.
    at: Option<RECT>,
    /// The size it had before it was joined.
    loose: (i32, i32),
    /// Until when it is put back should it move itself.
    settles: Option<Instant>,
}

/// What a drag does now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Drags {
    Nothing,
    /// Its size changes, and what is beside it gives.
    Edge,
    /// All that are joined come along.
    All,
    /// Over that half of a window.
    Onto(Id, Arrow),
}

struct Drag {
    window: Id,
    from: RECT,
    /// It filled the screen when the drag began: it gets smaller by being moved.
    filled: bool,
    /// The windows it can be dropped on, front to back, and whether each can be joined.
    under: Vec<(Id, RECT, bool)>,
    /// The group as it was, when the window is joined.
    group: Option<Group>,
    does: Drags,
}

#[derive(Default)]
struct State {
    groups: Vec<Group>,
    known: HashMap<Id, Known>,
    /// The half that waits for the next app.
    mark: Option<(Id, Arrow)>,
    drag: Option<Drag>,
    /// Windows that opened while a half was marked, and since when.
    new: Vec<(Id, Instant)>,
    /// Windows whose place went while they were taken out: said once.
    lost: Vec<Id>,
    /// Each program that is listened to.
    hooks: HashMap<u32, Vec<HWINEVENTHOOK>>,
}

/// What is drawn over the windows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Show {
    /// A half that is marked, or that a window would be dropped on (pixels).
    Half(RECT),
    /// The shares on both sides of an edge that is pulled, over the middle of it.
    Shares(RECT, i32),
}

struct Over {
    hwnd: HWND,
    surf: Surface,
    show: Option<Show>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static OVER: RefCell<Option<Over>> = const { RefCell::new(None) };
}

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn hwnd(id: Id) -> HWND {
    HWND(id as *mut _)
}

fn id(h: HWND) -> Id {
    h.0 as isize
}

fn size(r: RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

fn mid(r: RECT) -> (i32, i32) {
    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
}

fn same(a: RECT, b: RECT, by: i32) -> bool {
    [a.left - b.left, a.top - b.top, a.right - b.right, a.bottom - b.bottom].iter().all(|d| d.abs() <= by)
}

/// Whether a window fills its screen: maximized, or an app's own full screen.
fn fills(h: HWND) -> bool {
    unsafe { IsZoomed(h).as_bool() || (!IsIconic(h).as_bool() && same(snap::visible(h), gdi::monitor_of(h), 0)) }
}

/// Why a window cannot be joined to another (None: it can).
fn cannot(h: HWND) -> Option<&'static str> {
    if let Some(why) = arrange::held_back(h) {
        return Some(why);
    }
    let sized = unsafe { GetWindowLongW(h, GWL_STYLE) } as u32 & WS_THICKFRAME.0 != 0;
    (!sized || util::window_pid(h) == std::process::id()).then_some(ITS_SIZE)
}

impl State {
    fn of(&self, w: Id) -> Option<usize> {
        self.groups.iter().position(|g| g.tree.has(w))
    }

    fn away(&self, w: Id) -> bool {
        self.known.get(&w).is_some_and(|k| k.out || k.rest == Rest::Minimized)
    }

    /// Runs `f` with what the tree of group `g` asks.
    fn asking<R>(&self, g: &Group, f: impl FnOnce(&Ask) -> R) -> R {
        let first = hwnd(g.tree.ids()[0]);
        let (gap, dpi) = (snap::gap_of(first), gdi::dpi(first));
        let away = |w: Id| self.away(w);
        let least = |w: Id| {
            let (x, y) = self.known.get(&w).and_then(|k| k.least).unwrap_or((LEAST.0 * dpi / 96, LEAST.1 * dpi / 96));
            (x + gap * 2, y + gap * 2)
        };
        f(&Ask { away: &away, least: &least })
    }

    /// The windows of the group that take room.
    fn here(&self, g: &Group) -> Vec<Id> {
        g.tree.ids().into_iter().filter(|w| !self.away(*w)).collect()
    }

    /// Whether a window is joined to another that shows.
    fn joined(&self, w: Id) -> bool {
        self.of(w).is_some_and(|g| !self.away(w) && self.here(&self.groups[g]).len() > 1)
    }

    /// Where each window of group `g` that shows in its place goes.
    fn wanted(&self, g: usize) -> Vec<(Id, RECT)> {
        let g = &self.groups[g];
        let gap = snap::gap_of(hwnd(g.tree.ids()[0]));
        self.asking(g, |ask| g.tree.places(g.area, ask)).into_iter().map(|(w, r)| (w, snap::with_gap(r, g.work, gap))).collect()
    }

    /// Takes a window out of the tree it is in for good. What is left of the group stays, until it is one window.
    fn drop(&mut self, w: Id) {
        if let Some(i) = self.of(w) {
            match self.groups[i].tree.clone().without(w) {
                Some(t) => self.groups[i].tree = t,
                None => {
                    self.groups.remove(i);
                }
            }
        }
        self.known.remove(&w);
    }

    /// Those joined to `w` came along with a drag, without being waited for: one that is late is put in its place.
    fn settle(&mut self, w: Id) {
        let ids = self.of(w).map(|g| self.groups[g].tree.ids()).unwrap_or_default();
        for w in ids {
            if let Some(k) = self.known.get_mut(&w) {
                k.settles = Some(Instant::now() + SETTLES / 3);
            }
        }
    }

    /// Groups that hold nothing together any more go: one window, or none that is not taken out.
    fn clear(&mut self) {
        let known = &self.known;
        let stays = |g: &Group| {
            let ids = g.tree.ids();
            ids.len() > 1 && ids.iter().any(|w| known.get(w).is_some_and(|k| !k.out))
        };
        let gone: Vec<Id> = self.groups.iter().filter(|g| !stays(g)).flat_map(|g| g.tree.ids()).collect();
        self.groups.retain(stays);
        for w in gone {
            if self.known.remove(&w).is_some_and(|k| k.out) {
                self.lost.push(w);
            }
        }
        self.lost.retain(|w| unsafe { IsWindow(Some(hwnd(*w))).as_bool() });
    }
}

// --------------------------------------------------------------------------------------------------- putting them in place

/// Puts every window of the group that holds `w` in its place. An app that turns out larger than its place cannot be that
/// small: that is remembered, and the others give.
fn lay_with(w: Id) {
    for _ in 0..4 {
        let Some(want) = state(|s| s.of(w).map(|g| s.wanted(g))) else { break };
        let mut again = false;
        for (w, r) in want {
            let h = hwnd(w);
            let filled = state(|s| s.known.get(&w).is_none_or(|k| k.rest == Rest::Filled));
            // One that does not answer would hold Hull up.
            if filled || unsafe { IsHungAppWindow(h).as_bool() } {
                continue;
            }
            if !same(snap::visible(h), r, 0) || fills(h) {
                snap::place(h, r);
            }
            snap::forget(h);
            let at = snap::visible(h);
            let (is, asked) = (size(at), size(r));
            let over = (is.0 > asked.0 + OFF, is.1 > asked.1 + OFF);
            state(|s| {
                let Some(k) = s.known.get_mut(&w) else { return };
                k.at = Some(at);
                // Something else was still moving it (a drag it came along with).
                again |= (at.left - r.left).abs() > OFF || (at.top - r.top).abs() > OFF;
                if over.0 || over.1 {
                    let (x, y) = k.least.unwrap_or((0, 0));
                    let more = (if over.0 { is.0 } else { x }, if over.1 { is.1 } else { y });
                    again |= k.least != Some(more);
                    k.least = Some(more);
                }
            });
        }
        if !again {
            break;
        }
    }
}

/// What holds together of these goes to its places, and what is listened to follows. One that is left alone has the whole
/// place first, and is joined to nothing after that.
fn lay_all(of: &[Id]) {
    let mut done: Vec<Id> = Vec::new();
    for w in of {
        let Some(ids) = state(|s| s.of(*w).map(|g| s.groups[g].tree.ids())) else { continue };
        if !done.contains(&ids[0]) {
            done.push(ids[0]);
            lay_with(*w);
        }
    }
    state(State::clear);
    listen();
}

fn fits(w: Id) -> bool {
    state(|s| s.of(w).is_none_or(|g| s.asking(&s.groups[g], |ask| s.groups[g].tree.fits(s.groups[g].area, ask))))
}

fn known(h: HWND, settles: bool) -> Known {
    let r = snap::visible(h);
    let (w, t) = size(r);
    let work = snap::work_area(h);
    // One that filled the screen has no size of its own to speak of.
    let loose = if fills(h) { ((work.right - work.left) * 6 / 10, (work.bottom - work.top) * 6 / 10) } else { (w, t) };
    Known { rest: Rest::Up, out: false, least: None, at: None, loose, settles: settles.then(|| Instant::now() + SETTLES) }
}

/// Joins `h` to `to`: it gets the half of its place on that side. `opened`: it is a window that just opened.
fn join(h: HWND, to: HWND, side: Arrow, opened: bool) -> Result<(), &'static str> {
    if h == to {
        return Err(NOT_JOINED);
    }
    if let Some(why) = cannot(h).or_else(|| cannot(to)) {
        return Err(why);
    }
    let (w, t) = (id(h), id(to));
    let before = snap::visible(h);
    let filled = fills(h);
    let work = snap::work_area(to);
    let whole = if fills(to) { work } else { tile::bare(snap::visible(to), work, snap::gap_of(to)) };
    let fresh = (known(h, opened), known(to, false));
    let (groups, was) = state(|s| (s.groups.clone(), s.known.clone()));
    let with: Vec<Id> = state(|s| {
        let mut with: Vec<Id> = s.of(w).map(|g| s.groups[g].tree.ids()).unwrap_or_default();
        with.retain(|x| *x != w);
        let loose = s.known.get(&w).map(|k| k.loose);
        s.drop(w);
        // One that is taken out is a window like any other: its own place is let go of.
        if s.known.get(&t).is_some_and(|k| k.out) {
            s.drop(t);
        }
        if s.of(t).is_none() {
            s.groups.push(Group { tree: Node::One(t), area: whole, work, desk: desktops::read().1 });
            s.known.insert(t, fresh.1);
        }
        let mut k = fresh.0;
        k.loose = loose.unwrap_or(k.loose);
        s.known.insert(w, k);
        if let Some(k) = s.known.get_mut(&t) {
            k.rest = Rest::Up;
        }
        let g = s.of(t).unwrap_or_default();
        s.groups[g].tree.beside(t, w, side, 0.5);
        s.lost.retain(|x| *x != w && *x != t);
        with
    });
    lay_all(&[&[t], &with[..]].concat());
    if fits(t) {
        crate::log!("tiling: joined, {} share the place", state(|s| s.of(t).map_or(0, |g| s.groups[g].tree.ids().len())));
        return Ok(());
    }
    // As it was, with what was learnt of how small they can be.
    let least: HashMap<Id, Option<(i32, i32)>> = state(|s| s.known.iter().map(|(w, k)| (*w, k.least)).collect());
    state(|s| {
        s.groups = groups;
        s.known = was;
        for (w, k) in s.known.iter_mut() {
            k.least = least.get(w).copied().flatten().or(k.least);
        }
    });
    if state(|s| s.of(t).is_none()) {
        snap::place(to, snap::with_gap(whole, work, snap::gap_of(to)));
    }
    if state(|s| s.of(w).is_none()) && !filled {
        snap::place(h, before);
    }
    lay_all(&[&[t, w], &with[..]].concat());
    Err(NO_ROOM)
}

// ------------------------------------------------------------------------------------------------------------ what keys do

/// Marks the `side` half of the window in front for the next app that opens. The same again: no half is marked.
pub fn mark(h: HWND, side: Arrow) -> Result<(), &'static str> {
    if let Some(why) = cannot(h) {
        return Err(why);
    }
    state(|s| s.mark = if s.mark == Some((id(h), side)) { None } else { Some((id(h), side)) });
    listen();
    show_mark();
    Ok(())
}

/// Where a window that is taken out floats: at the size it had, over the middle of the place it leaves.
fn afloat(at: RECT, loose: (i32, i32), work: RECT) -> RECT {
    let (x, y) = mid(at);
    // As large as the place it leaves, it would not look taken out.
    let (w, h) = if loose.0 >= at.right - at.left && loose.1 >= at.bottom - at.top { (loose.0 * 8 / 10, loose.1 * 8 / 10) } else { loose };
    tile::inside(RECT { left: x - w / 2, top: y - h / 2, right: x - w / 2 + w, bottom: y - h / 2 + h }, work)
}

/// Takes the window in front out of the ones it is joined to, and they close up. One that was taken out is put back, in
/// the place and at the size it had.
pub fn take_out(h: HWND) -> Result<(), &'static str> {
    if let Some(why) = arrange::held_back(h) {
        return Err(why);
    }
    let w = id(h);
    let Some(k) = state(|s| s.known.get(&w).cloned()) else {
        let lost = state(|s| {
            let n = s.lost.len();
            s.lost.retain(|x| *x != w);
            s.lost.len() < n
        });
        return Err(if lost { "The place it had is gone, so it keeps floating" } else { NOT_JOINED });
    };
    if k.out {
        let loose = if fills(h) { k.loose } else { size(snap::visible(h)) };
        let at = snap::visible(h);
        state(|s| {
            if let Some(k) = s.known.get_mut(&w) {
                (k.out, k.rest, k.loose) = (false, Rest::Up, loose);
            }
        });
        lay_all(&[w]);
        if !fits(w) {
            state(|s| {
                if let Some(k) = s.known.get_mut(&w) {
                    k.out = true;
                }
            });
            snap::place(h, at);
            lay_all(&[w]);
            return Err(NO_ROOM);
        }
        return Ok(());
    }
    if !state(|s| s.joined(w)) {
        return Err(NOT_JOINED);
    }
    let with = state(|s| {
        if let Some(k) = s.known.get_mut(&w) {
            (k.out, k.rest, k.at, k.settles) = (true, Rest::Up, None, None);
        }
        s.of(w).map(|g| s.here(&s.groups[g])).unwrap_or_default()
    });
    snap::place(h, afloat(snap::visible(h), k.loose, snap::work_area(h)));
    lay_all(&with);
    Ok(())
}

/// Changes the tree of the group the window in front is in.
fn change(h: HWND, f: impl FnOnce(&mut Node, &Ask)) -> Result<(), &'static str> {
    if let Some(why) = arrange::held_back(h) {
        return Err(why);
    }
    let w = id(h);
    if !state(|s| s.joined(w)) {
        return Err(NOT_JOINED);
    }
    state(|s| {
        if let Some(i) = s.of(w) {
            let mut t = s.groups[i].tree.clone();
            s.asking(&s.groups[i], |ask| f(&mut t, ask));
            s.groups[i].tree = t;
        }
    });
    lay_all(&[w]);
    Ok(())
}

/// Side by side becomes one above the other, and back, for the window in front and what it shares a place with.
pub fn turn(h: HWND) -> Result<(), &'static str> {
    let before = state(|s| s.of(id(h)).map(|g| s.groups[g].tree.clone()));
    change(h, |t, ask| {
        t.turn(id(h), ask);
    })?;
    if !fits(id(h)) {
        state(|s| {
            if let (Some(g), Some(t)) = (s.of(id(h)), before) {
                s.groups[g].tree = t;
            }
        });
        lay_all(&[id(h)]);
        return Err("There is not enough room for them that way");
    }
    Ok(())
}

/// Equal shares for the windows the one in front is joined to.
pub fn even_out(h: HWND) -> Result<(), &'static str> {
    change(h, |t, ask| t.even(ask))
}

/// Arranges the windows on the screen of the one in front, once: that one gets half of it, the next half of what is left,
/// and so on. They are joined then; what opens later floats.
pub fn tidy(h: HWND) -> Result<(), &'static str> {
    let (x, y) = if tasks::is_task(h) { mid(gdi::monitor_of(h)) } else { gdi::pointer() };
    let (work, screen) = gdi::areas_at(x, y);
    let all: Vec<Id> = tasks::list().iter().filter(|t| !t.minimized && cannot(t.hwnd).is_none() && same(gdi::monitor_of(t.hwnd), screen, 0)).map(|t| id(t.hwnd)).collect();
    if all.len() < 2 {
        return Err("There are no two windows here to arrange");
    }
    let fresh: Vec<(Id, Known)> = all.iter().map(|w| (*w, known(hwnd(*w), false))).collect();
    let Some(tree) = tile::dwindle(&all, work.right - work.left, work.bottom - work.top) else { return Ok(()) };
    let with = state(|s| {
        // What they were joined to elsewhere closes up.
        let with: Vec<Id> = all.iter().filter_map(|w| s.of(*w)).flat_map(|g| s.groups[g].tree.ids()).filter(|w| !all.contains(w)).collect();
        for (w, k) in fresh {
            let was = s.known.get(&w).filter(|k| !k.out).cloned();
            s.drop(w);
            s.known.insert(w, Known { least: was.as_ref().and_then(|k| k.least), loose: was.map_or(k.loose, |k| k.loose), ..k });
        }
        s.groups.push(Group { tree, area: work, work, desk: desktops::read().1 });
        s.lost.retain(|w| !all.contains(w));
        with
    });
    lay_all(&[&all[..], &with[..]].concat());
    crate::log!("tiling: {} windows arranged", all.len());
    Ok(())
}

/// The window in front and the one that lies `dir` of it trade places: a joined one with the joined one there, if there is
/// one. `Ok(false)`: no window lies that way.
pub fn swap(h: HWND, dir: Arrow) -> Result<bool, &'static str> {
    let w = id(h);
    let mates = state(|s| if s.joined(w) { s.of(w).map(|g| s.here(&s.groups[g])).unwrap_or_default() } else { Vec::new() });
    let mates: Vec<HWND> = mates.into_iter().filter(|m| *m != w).map(hwnd).collect();
    let rects: Vec<RECT> = mates.iter().map(|m| snap::visible(*m)).collect();
    let other = arrange::toward(snap::visible(h), &rects, dir).map(|i| mates[i]).or_else(|| arrange::neighbour(h, dir));
    let Some(other) = other else { return arrange::held_back(h).map_or(Ok(false), Err) };
    let o = id(other);
    if !state(|s| s.joined(w) || s.joined(o)) {
        return arrange::swap(h, dir);
    }
    if let Some(why) = cannot(h).or_else(|| cannot(other)) {
        return Err(why);
    }
    let (here, there) = (arrange::place_of(h), arrange::place_of(other));
    let fresh = (known(h, false), known(other, false));
    let (from, to) = state(|s| {
        let (from, to) = (s.of(w).filter(|_| !s.away(w)), s.of(o).filter(|_| !s.away(o)));
        match (from, to) {
            (Some(a), Some(b)) if a == b => s.groups[a].tree.trade(w, o),
            (Some(a), Some(b)) => {
                s.groups[a].tree.trade(w, o);
                s.groups[b].tree.trade(w, o);
            }
            // One of them floats, or was taken out: it gets the place, and the other floats where it was.
            (Some(_), None) => {
                s.drop(o);
                let g = s.of(w).unwrap_or_default();
                s.groups[g].tree.trade(w, o);
                s.known.remove(&w);
                s.known.insert(o, fresh.1);
            }
            _ => {
                s.drop(w);
                let g = s.of(o).unwrap_or_default();
                s.groups[g].tree.trade(o, w);
                s.known.remove(&o);
                s.known.insert(w, fresh.0);
            }
        }
        (from, to)
    });
    match (from, to) {
        (Some(_), None) => arrange::put(h, there),
        (None, _) => arrange::put(other, here),
        _ => {}
    }
    lay_all(&[w, o]);
    Ok(true)
}

/// Makes the window in front wider by `dw` and taller by `dh` (pixels at 100%). A joined one takes it from the one beside
/// it, or gives it; at the edge of them all, their place grows.
pub fn resize(h: HWND, dw: i32, dh: i32) -> Result<(), &'static str> {
    let w = id(h);
    if !state(|s| s.joined(w)) || fills(h) {
        return arrange::resize(h, dw, dh);
    }
    let dpi = gdi::dpi(h);
    let by = [(Way::Across, dw * dpi / 96), (Way::Down, dh * dpi / 96)];
    state(|s| {
        let Some(i) = s.of(w) else { return };
        let mut g = s.groups[i].clone();
        for (way, d) in by.into_iter().filter(|x| x.1 != 0) {
            let Some((_, r)) = s.asking(&g, |ask| g.tree.places(g.area, ask)).into_iter().find(|p| p.0 == w) else { return };
            let (end, start) = if way == Way::Across { ((Arrow::Right, r.right + d), (Arrow::Left, r.left - d)) } else { ((Arrow::Down, r.bottom + d), (Arrow::Up, r.top - d)) };
            let area = g.area;
            let moved = s.asking(&s.groups[i], |ask| g.tree.pull(w, end.0, end.1, area, ask).or_else(|| g.tree.pull(w, start.0, start.1, area, ask)));
            if moved.is_none() {
                let (x, y) = if way == Way::Across { (d, 0) } else { (0, d) };
                g.area = arrange::resized(g.area, g.work, x, y);
            }
        }
        s.groups[i] = g;
    });
    lay_all(&[w]);
    Ok(())
}

/// The gap changed: what is joined takes its places again.
pub fn gap_changed() {
    let all: Vec<Id> = state(|s| s.groups.iter().map(|g| g.tree.ids()[0]).collect());
    if !all.is_empty() {
        lay_all(&all);
    }
    show_mark();
}

// ----------------------------------------------------------------------------------------------------- what Windows tells

/// Listens to the programs of the windows that are joined or marked, and to no other.
fn listen() {
    let want: Vec<u32> = state(|s| {
        let mut v: Vec<u32> = s.groups.iter().flat_map(|g| g.tree.ids()).chain(s.mark.map(|m| m.0)).map(|w| util::window_pid(hwnd(w))).filter(|p| *p != 0).collect();
        v.sort_unstable();
        v.dedup();
        v
    });
    let gone: Vec<HWINEVENTHOOK> = state(|s| {
        let gone: Vec<u32> = s.hooks.keys().copied().filter(|p| !want.contains(p)).collect();
        gone.iter().filter_map(|p| s.hooks.remove(p)).flatten().collect()
    });
    for h in gone {
        unsafe {
            let _ = UnhookWinEvent(h);
        }
    }
    for pid in want {
        if state(|s| s.hooks.contains_key(&pid)) {
            continue;
        }
        // Moves (being minimized and coming back are moves too), and being hidden by Windows: on another desktop.
        let hooks = [EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED]
            .into_iter()
            .map(|e| unsafe { SetWinEventHook(e, e, None, Some(on_event), pid, 0, WINEVENT_OUTOFCONTEXT) })
            .filter(|h| !h.is_invalid())
            .collect();
        state(|s| s.hooks.insert(pid, hooks));
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    let ours = STATE.with(|s| s.try_borrow().is_ok_and(|s| s.drag.is_none() && (s.known.contains_key(&id(h)) || s.mark.is_some_and(|m| m.0 == id(h)))));
    if ours {
        look_soon();
    }
}

/// Looks at the joined windows once Windows has said no more for a moment.
pub fn look_soon() {
    if state(|s| !s.groups.is_empty() || s.mark.is_some()) {
        timer(TIMER_LOOK, 60);
    }
}

/// A window opened (the shell hook tells): the marked half is for it, once it is an app's window. Not while the window with
/// the mark is on another desktop: the app opens on this one.
pub fn opened(h: HWND) {
    if !h.is_invalid() && state(|s| s.mark.is_some_and(|m| m.0 != id(h) && !tasks::is_cloaked(hwnd(m.0))) && !s.known.contains_key(&id(h))) {
        state(|s| s.new.push((id(h), Instant::now())));
        look_new();
    }
}

/// Joins the first of the windows that opened to the marked half.
fn look_new() {
    let new = state(|s| {
        let mark = s.mark;
        s.new.retain(|(w, t)| mark.is_some() && t.elapsed() < OPENS && unsafe { IsWindow(Some(hwnd(*w))).as_bool() });
        s.new.clone()
    });
    // A splash screen or a dialog keeps its own size: the mark waits for the app's window.
    let ready = new.iter().find(|(w, _)| tasks::is_task(hwnd(*w)) && !unsafe { IsIconic(hwnd(*w)).as_bool() } && cannot(hwnd(*w)).is_none());
    let mark = state(|s| s.mark);
    if let (Some((w, _)), Some((to, side))) = (ready, mark) {
        state(|s| {
            s.mark = None;
            s.new.clear();
        });
        if let Err(why) = join(hwnd(*w), hwnd(to), side, true) {
            super::island::hint(draw::icon::WARN, why);
        }
        listen();
        show_mark();
    } else if !new.is_empty() {
        return timer(TIMER_NEW, 40);
    }
    stop_timer(TIMER_NEW);
}

/// Looks at every joined window and puts right what changed: one that closed is out of its group, one that is minimized
/// makes room and one that is back has its place again, one that moved itself was taken out, one on another desktop is
/// joined to nothing.
pub fn look() {
    if state(|s| s.drag.is_some()) {
        return;
    }
    let all: Vec<Id> = state(|s| s.groups.iter().flat_map(|g| g.tree.ids()).collect());
    let mut changed: Vec<Id> = Vec::new();
    // Every window of a group with this one is laid again (its group is asked before it leaves it).
    let touch = |w: Id, changed: &mut Vec<Id>| changed.extend(state(|s| s.of(w).map(|g| s.groups[g].tree.ids()).unwrap_or_default()));
    for w in &all {
        if !unsafe { IsWindow(Some(hwnd(*w))).as_bool() && IsWindowVisible(hwnd(*w)).as_bool() } {
            touch(*w, &mut changed);
            state(|s| s.drop(*w));
        }
    }
    apart(&mut changed);
    // The screen changed: another size, a bar that came or went, or no longer there.
    for g in state(|s| s.groups.clone()) {
        let (x, y) = mid(g.area);
        let (work, _) = gdi::areas_at(x, y);
        let first = g.tree.ids()[0];
        if !same(work, g.work, 0) {
            state(|s| {
                if let Some(i) = s.of(first) {
                    s.groups[i].area = tile::refit(g.area, g.work, work);
                    s.groups[i].work = work;
                    // Windows moved them, not the user.
                    for w in g.tree.ids() {
                        if let Some(k) = s.known.get_mut(&w) {
                            k.at = None;
                        }
                    }
                }
            });
            touch(first, &mut changed);
        }
    }
    for w in all {
        let h = hwnd(w);
        let Some(k) = state(|s| s.known.get(&w).cloned()) else { continue };
        if unsafe { IsIconic(h).as_bool() } {
            if k.rest != Rest::Minimized {
                rests(w, Rest::Minimized);
                touch(w, &mut changed);
            }
            continue;
        }
        let now = if fills(h) { Rest::Filled } else { Rest::Up };
        if now != k.rest {
            rests(w, now);
            touch(w, &mut changed);
            continue;
        }
        let at = snap::visible(h);
        let Some(was) = k.at.filter(|_| now == Rest::Up && !k.out) else { continue };
        if same(at, was, OFF) {
            continue;
        }
        touch(w, &mut changed);
        if k.settles.is_some_and(|t| Instant::now() < t) {
            continue;
        }
        went(w, was, at);
    }
    if !changed.is_empty() {
        lay_all(&changed);
    }
    if let Some((w, _)) = state(|s| s.mark)
        && (cannot(hwnd(w)).is_some() && !tasks::is_cloaked(hwnd(w)) || unsafe { IsIconic(hwnd(w)).as_bool() })
    {
        state(|s| s.mark = None);
        listen();
    }
    show_mark();
}

fn rests(w: Id, now: Rest) {
    state(|s| {
        if let Some(k) = s.known.get_mut(&w) {
            (k.rest, k.at) = (now, None);
        }
    });
}

/// A joined window is at `at` and was at `was`, by no doing of Hull's.
fn went(w: Id, was: RECT, at: RECT) {
    let h = hwnd(w);
    let (work, gap) = (snap::work_area(h), snap::gap_of(h));
    state(|s| {
        let Some(i) = s.of(w) else { return };
        // Alone in its place, it takes the place along: who comes back to it comes to where it is.
        if s.here(&s.groups[i]).len() == 1 {
            (s.groups[i].area, s.groups[i].work) = (tile::bare(at, work, gap), work);
        } else if let Some(sides) = tile::pulled(was, at, OFF) {
            let mut g = s.groups[i].clone();
            pull(s, &mut g, w, at, &sides);
            s.groups[i] = g;
        } else if let Some(k) = s.known.get_mut(&w) {
            (k.out, k.at) = (true, None);
        }
    });
}

/// The sides of `w` in group `g` go to where `at` has them. Returns the last edge between two that moved.
fn pull(s: &State, g: &mut Group, w: Id, at: RECT, sides: &[(Arrow, i32)]) -> Option<Edge> {
    let gap = snap::gap_of(hwnd(w));
    // Where the edges are without the gap.
    let b = tile::bare(at, g.work, gap);
    let mut edge = None;
    for (side, _) in sides {
        let to = match side {
            Arrow::Left => b.left,
            Arrow::Right => b.right,
            Arrow::Up => b.top,
            Arrow::Down => b.bottom,
        };
        let area = g.area;
        let old = g.clone();
        match s.asking(&old, |ask| g.tree.pull(w, *side, to, area, ask)) {
            Some(e) => edge = Some(e),
            None => match side {
                Arrow::Left => g.area.left = to,
                Arrow::Right => g.area.right = to,
                Arrow::Up => g.area.top = to,
                Arrow::Down => g.area.bottom = to,
            },
        }
    }
    edge
}

/// Joined windows that are no longer on one desktop: those on another than their group's leave it.
fn apart(changed: &mut Vec<Id>) {
    for g in state(|s| s.groups.clone()) {
        let ids = g.tree.ids();
        let hidden: Vec<bool> = ids.iter().map(|w| tasks::is_cloaked(hwnd(*w))).collect();
        if hidden.iter().all(|c| *c) {
            continue;
        }
        if !hidden.iter().any(|c| *c) {
            let now = desktops::read().1;
            state(|s| {
                if let Some(i) = s.of(ids[0]) {
                    s.groups[i].desk = now;
                }
            });
            continue;
        }
        // While a desktop is changed some are hidden before others: Windows is asked where each is.
        let on = desktops::of(&ids.iter().map(|w| hwnd(*w)).collect::<Vec<_>>());
        let count = |d: usize| on.iter().filter(|x| **x == Some(d)).count();
        let home = on.iter().flatten().copied().max_by_key(|d| (count(*d), *d == g.desk)).unwrap_or(g.desk);
        for (w, d) in ids.iter().zip(&on) {
            if d.is_some_and(|d| d != home) {
                changed.extend(&ids);
                state(|s| {
                    s.drop(*w);
                    s.lost.push(*w);
                });
            }
        }
    }
}

// ----------------------------------------------------------------------------------------------------------------- drags

/// A window began to be moved or resized.
pub fn drag_start(h: HWND) {
    if h.is_invalid() || !tasks::is_task(h) || tasks::out_of_reach(h) {
        return;
    }
    look();
    let w = id(h);
    let under = tasks::list().into_iter().filter(|t| t.hwnd != h && !t.minimized).map(|t| (id(t.hwnd), snap::visible(t.hwnd), cannot(t.hwnd).is_none())).collect();
    let d = Drag { window: w, from: snap::visible(h), filled: fills(h), under, group: state(|s| if s.joined(w) { s.of(w).map(|g| s.groups[g].clone()) } else { None }), does: Drags::Nothing };
    state(|s| s.drag = Some(d));
    timer(TIMER_DRAG, 16);
}

/// Whether the drag is one of these: Windows' own layouts and Hull's keep out of it.
pub fn steering() -> bool {
    state(|s| s.drag.as_ref().is_some_and(|d| matches!(d.does, Drags::All | Drags::Onto(..)))) || state(|s| s.drag.is_some()) && (held(0x10) || held(0x11))
}

/// Whether Shift and Ctrl are held now.
pub fn held_now() -> (bool, bool) {
    (held(0x10), held(0x11))
}

fn held(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) < 0 }
}

/// The drag so far: the pointer is at `pt`, and Shift and Ctrl are held or not.
pub fn drag_to(pt: (i32, i32), shift: bool, ctrl: bool) {
    let Some((w, from, filled, group, before)) = state(|s| s.drag.as_ref().map(|d| (d.window, d.from, d.filled, d.group.clone(), d.does))) else { return };
    let h = hwnd(w);
    let at = snap::visible(h);
    let moved = !same(at, from, 0);
    let sides = tile::pulled(from, at, 0).filter(|v| !filled && !v.is_empty());
    let mut show = None;
    let does = match (&group, sides) {
        (_, _) if !moved => Drags::Nothing,
        (Some(g), Some(sides)) => {
            let mut now = g.clone();
            let edge = state(|s| pull(s, &mut now, w, at, &sides));
            show = edge.map(|e| Show::Shares(e.at, e.first));
            set_group(w, now);
            Drags::Edge
        }
        // A window by itself that is resized is nobody's business.
        (None, Some(_)) => Drags::Nothing,
        (Some(g), None) if ctrl => {
            let (dx, dy) = (at.left - from.left, at.top - from.top);
            let area = RECT { left: g.area.left + dx, top: g.area.top + dy, right: g.area.right + dx, bottom: g.area.bottom + dy };
            set_group(w, Group { area, ..g.clone() });
            Drags::All
        }
        _ if shift => {
            let over = state(|s| s.drag.as_ref().and_then(|d| d.under.iter().find(|(_, r, _)| pt.0 >= r.left && pt.0 < r.right && pt.1 >= r.top && pt.1 < r.bottom).copied()));
            match over {
                Some((to, r, true)) => {
                    let side = tile::side_at(r, pt.0, pt.1);
                    show = Some(Show::Half(half_of(hwnd(to), r, side)));
                    Drags::Onto(to, side)
                }
                _ => Drags::Nothing,
            }
        }
        _ => Drags::Nothing,
    };
    // The others come along while it goes on, without waiting for them; they are put exactly when it is let go of.
    if matches!(does, Drags::Edge | Drags::All) {
        follow(w);
    } else if matches!(before, Drags::Edge | Drags::All)
        && let Some(g) = group
    {
        set_group(w, g);
        follow(w);
    }
    state(|s| {
        if let Some(d) = s.drag.as_mut() {
            d.does = does;
        }
    });
    over(show);
}

fn set_group(w: Id, g: Group) {
    state(|s| {
        if let Some(i) = s.of(w) {
            s.groups[i] = g;
        }
    });
}

/// The others of the group go where they belong now, but for the one that is dragged. Not waited for.
fn follow(dragged: Id) {
    let Some((want, all)) = state(|s| {
        let i = s.of(dragged)?;
        // While all move, the gap at the screen's edge is not opened and closed again.
        let g = &s.groups[i];
        let gap = snap::gap_of(hwnd(dragged));
        let from = s.drag.as_ref()?.group.as_ref()?;
        let (dx, dy) = (g.area.left - from.area.left, g.area.top - from.area.top);
        let moves = size(g.area) == size(from.area) && g.tree == from.tree;
        let v: Vec<(Id, RECT)> = if moves {
            let home = s.asking(from, |ask| from.tree.places(from.area, ask));
            home.into_iter().map(|(w, r)| (w, snap::with_gap(r, from.work, gap))).map(|(w, r)| (w, RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy })).collect()
        } else {
            s.wanted(i)
        };
        let filled: Vec<Id> = v.iter().map(|x| x.0).filter(|w| s.known.get(w).is_none_or(|k| k.rest == Rest::Filled)).collect();
        Some((v, filled))
    }) else {
        return;
    };
    for (w, r) in want.into_iter().filter(|x| x.0 != dragged && !all.contains(&x.0)) {
        if !same(snap::visible(hwnd(w)), r, 0) {
            snap::place_soon(hwnd(w), r);
        }
    }
}

/// The drag ended with the pointer at `pt`. True: it was one of these, and nothing else is to be done with it.
pub fn drag_end(pt: (i32, i32), shift: bool, ctrl: bool) -> bool {
    drag_to(pt, shift, ctrl);
    stop_timer(TIMER_DRAG);
    over(None);
    let Some(d) = state(|s| s.drag.take()) else { return false };
    let (w, h) = (d.window, hwnd(d.window));
    let at = snap::visible(h);
    let ours = match d.does {
        Drags::Edge => {
            state(|s| s.settle(w));
            lay_all(&[w]);
            true
        }
        Drags::All => {
            // On the screen it was let go of on, whole.
            let (work, _) = gdi::areas_at(pt.0, pt.1);
            state(|s| {
                if let Some(i) = s.of(w) {
                    let g = &mut s.groups[i];
                    // One that was at the edges of its screen is no longer, once it is away from them.
                    (g.area, g.work) = (tile::inside(g.area, work), work);
                }
                s.settle(w);
            });
            lay_all(&[w]);
            true
        }
        Drags::Onto(to, side) => {
            if let Err(why) = join(h, hwnd(to), side, true) {
                super::island::hint(draw::icon::WARN, why);
            }
            true
        }
        Drags::Nothing => {
            // Moved by itself: out of the ones it was joined to, which close up.
            if d.group.is_some() && !same(at, d.from, OFF) {
                let with = state(|s| {
                    if let Some(k) = s.known.get_mut(&w) {
                        (k.out, k.at, k.settles) = (true, None, None);
                    }
                    s.of(w).map(|g| s.here(&s.groups[g])).unwrap_or_default()
                });
                lay_all(&with);
            }
            false
        }
    };
    show_mark();
    look_soon();
    ours
}

// ---------------------------------------------------------------------------------------------------------- what is drawn

fn half_of(h: HWND, r: RECT, side: Arrow) -> RECT {
    let (work, gap) = (snap::work_area(h), snap::gap_of(h));
    let whole = if fills(h) { work } else { tile::bare(r, work, gap) };
    snap::with_gap(tile::half(whole, side), work, gap)
}

/// The marked half shows over its window, as long as that is on this desktop.
fn show_mark() {
    let mark = state(|s| s.mark).filter(|m| !tasks::is_cloaked(hwnd(m.0)));
    over(mark.map(|(w, side)| Show::Half(half_of(hwnd(w), snap::visible(hwnd(w)), side))));
}

fn with_over<R>(f: impl FnOnce(&mut Over) -> R) -> Option<R> {
    OVER.with(|o| {
        let mut o = o.try_borrow_mut().ok()?;
        Some(f(o.get_or_insert_with(|| {
            let class = gdi::register_class("HullTiling", Some(proc_));
            let hwnd = draw::layered_popup(class, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT);
            Over { hwnd, surf: Surface::new(hwnd), show: None }
        })))
    })
}

fn over_hwnd() -> Option<HWND> {
    with_over(|o| o.hwnd)
}

fn timer(which: usize, ms: u32) {
    if let Some(h) = over_hwnd() {
        unsafe {
            let _ = SetTimer(Some(h), which, ms, None);
        }
    }
}

fn stop_timer(which: usize) {
    if let Some(h) = over_hwnd() {
        unsafe {
            let _ = KillTimer(Some(h), which);
        }
    }
}

fn over(show: Option<Show>) {
    // Nothing was ever shown: no window is made to hide it.
    if show.is_none() && OVER.with(|o| o.try_borrow().is_ok_and(|o| o.is_none())) {
        return;
    }
    let what = with_over(|o| {
        if o.show == show {
            return None;
        }
        let shown = o.show.is_some();
        o.show = show;
        if show.is_some() {
            render(o);
        } else {
            o.surf.rest();
        }
        Some((o.hwnd, shown))
    });
    if let Some(Some((h, shown))) = what {
        match show {
            Some(_) if !shown => draw::show(h, true, false),
            Some(_) => {}
            None => gdi::hide(h),
        }
    }
}

fn render(o: &mut Over) {
    let Some(show) = o.show else { return };
    let s = gdi::dpi(o.hwnd) as f32 / 96.0;
    match show {
        Show::Half(r) => {
            let (w, h) = ((r.right - r.left) as f32 / s, (r.bottom - r.top) as f32 / s);
            o.surf.draw(w, h, |c| {
                c.rrect(0.0, 0.0, w, h, draw::round::ROW, theme::accent().alpha(0.32));
                c.rrect_line(1.0, 1.0, w - 2.0, h - 2.0, draw::round::ROW, theme::accent(), 2.0);
            });
            o.surf.present(r.left, r.top, 1.0);
        }
        Show::Shares(line, first) => {
            const W: f32 = 92.0;
            const H: f32 = 34.0;
            const M: f32 = 18.0;
            let t = Text::new(14.0, theme::text()).w(600).num().center();
            o.surf.draw(W + M * 2.0, H + M * 2.0, |c| {
                c.panel(M, M, W, H, H / 2.0);
                c.text(&format!("{first} | {}", 100 - first), M, M, W, H, &t);
            });
            let (x, y) = mid(line);
            o.surf.present(x - o.surf.w / 2, y - o.surf.h / 2, 1.0);
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        super::WM_HULL_REDRAW => {
            gdi::redraw_taken(hwnd);
            with_over(render);
            super::anim::thaw();
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_LOOK => {
                    stop_timer(TIMER_LOOK);
                    look();
                }
                TIMER_DRAG => {
                    let (shift, ctrl) = held_now();
                    drag_to(gdi::pointer(), shift, ctrl);
                },
                TIMER_NEW => look_new(),
                _ => {}
            }
            LRESULT(0)
        }
        // Every window of its own is told when the screens or the room on them change.
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            if state(|s| !s.groups.is_empty()) {
                timer(TIMER_LOOK, 300);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The colours changed.
pub fn redraw() {
    if let Some(Some(h)) = OVER.with(|o| o.try_borrow().ok().map(|o| o.as_ref().filter(|o| o.show.is_some()).map(|o| o.hwnd))) {
        gdi::invalidate(h);
    }
}

/// Hull ends: nothing is listened to any more. The windows stay where they are.
pub fn stop() {
    state(|s| {
        s.groups.clear();
        s.known.clear();
        s.mark = None;
    });
    listen();
}

/// A picture of what is drawn over the windows (`--shots`): a marked half, or the shares at an edge.
pub fn shot(half: bool) {
    let r = gdi::work_area();
    let (x, y) = mid(r);
    let show = if half { Show::Half(RECT { left: x, top: r.top + 40, right: r.right - 40, bottom: y }) } else { Show::Shares(RECT { left: x, top: r.top, right: x, bottom: r.bottom }, 68) };
    over(Some(show));
}

pub fn unshot() {
    over(None);
}

pub fn window() -> HWND {
    over_hwnd().unwrap_or_default()
}

/// For the self-test: the windows that hold together with `h`, and which of them take room.
pub fn mates(h: HWND) -> (Vec<HWND>, Vec<HWND>) {
    state(|s| s.of(id(h)).map(|g| (s.groups[g].tree.ids().into_iter().map(hwnd).collect(), s.here(&s.groups[g]).into_iter().map(hwnd).collect())).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn a_window_taken_out_floats_over_the_place_it_leaves() {
        let work = r(0, 0, 1920, 1040);
        assert_eq!(afloat(r(960, 0, 1920, 1040), (800, 600), work), r(1040, 220, 1840, 820));
        // Kept on the screen, and never as large as the place it leaves.
        assert_eq!(afloat(r(1440, 520, 1920, 1040), (900, 700), work).right, 1920);
        assert_eq!(size(afloat(r(0, 0, 960, 1040), (960, 1040), work)), (768, 832));
    }
}
