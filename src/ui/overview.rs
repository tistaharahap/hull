//! Task View (Win+Tab, a swipe up, a corner of the screen): every window of this desktop as a live picture, near where it
//! is on the screen, with its name under it, and the virtual desktops as small pictures along the top.
//!
//! Click a picture (or arrows and Enter) to go to that window; the cross on it or a middle click closes it; letters narrow
//! the windows to those with that in their name. Drag a picture onto a desktop to put the window there, onto the plus for a
//! desktop of its own; the view stays. Click a desktop to go to it. Esc, Win+Tab or a click beside the windows closes the
//! view. Each screen shows its own windows; minimized ones are a row of names at the bottom.
//!
//! Two windows on each screen. The one behind is black and holds every live picture (DWM thumbnails): the desktop itself,
//! dimmed, so that no window is seen twice, the small desktops, and the windows. The one in front is see-through and has
//! what Hull draws: names, rings, buttons. A window's own picture lies under the live pictures in it, and its opacity fades
//! them too, so names over pictures need a window of their own.
//!
//! Opened by a key it is there at once, as everything a key opens. Opened by the pointer or the fingers, the windows fly from
//! where they are to their places (320 ms) and back (240 ms): only the pictures are placed anew each frame, which costs
//! Windows about a millisecond for a dozen; what Hull draws is drawn once and fades. The flight begins with the first frame
//! drawn once the view is on the screen, and each frame is where the windows are at the refresh that shows it.
//!
//! When a window goes (closed, or dropped on a desktop) the pictures that stay glide to their new places the same way
//! (260 ms). Drawing a screen of names again takes most of a frame's time, so it is not done while pictures move: the names
//! of those that glide step aside and are back when they land, and what the pointer is on is marked when they have landed.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::anim::{self, Curve, Tween};
use super::draw::{self, Canvas, R, Surface, Text, icon, round, theme};
use super::{App, gdi, with_app};
use crate::sys::tasks::{self, Picture, Task};
use crate::sys::thumbs::{Shown, Stack};
use crate::sys::{desktops, snap};
use crate::util;

/// Under a picture: its window's name.
const NAME: f32 = 32.0;
/// Between two pictures, and between a picture and the edge of their room.
const GAP: f32 = 28.0;
/// A picture is never more of its window than this, and all of a screen's are as much of theirs.
const LARGEST: f32 = 0.66;
const SMALLEST: f32 = 0.08;
/// How far from the middle of its screen a window's picture stays, as a part of how far the window is.
const KEPT: f32 = 0.86;
/// How high a small desktop is.
const MINI: f32 = 78.0;
/// How much of the desktop behind is seen.
const DIM: f32 = 0.42;
/// A window that does not fit what was typed.
const FAINT: u8 = 56;
/// How long the pictures that stay glide to their new places, on the flight's curve: at 60 frames a second no frame carries
/// more than 15% of the way (220 ms of ease-in-out carried 32% in one, and half the way in two).
const SHIFTS: u32 = 260;
const TIMER_REFRESH: usize = 1;
const TIMER_AGAIN: usize = 2;
/// Words right on the dimmed desktop, which is dark in a light theme too.
const ON_DARK: draw::Color = draw::hex(0xffffff, 0.62);
const WHITE: draw::Color = draw::hex(0xffffff, 1.0);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Win(usize),
    Close(usize),
    Desktop(usize),
    /// The plus: a new desktop.
    Add,
}

/// A window of this desktop.
struct Win {
    task: Task,
    /// The screen it is on, as one of `views`.
    view: usize,
    /// Where it shows on its screen: pixels, and DIPs.
    frame: RECT,
    from: R,
    /// Where its picture lies in the view (a minimized one: its name at the bottom), and where it lay before the places
    /// last changed.
    place: R,
    was: R,
    /// It has a picture: it is not minimized.
    live: bool,
    /// What was typed is in its name.
    fits: bool,
    /// Dropped on another desktop: on its way there.
    gone: bool,
}

/// A window of another desktop, for that desktop's small picture.
struct Away {
    hwnd: HWND,
    desk: usize,
    view: usize,
    frame: RECT,
}

struct Drag {
    win: usize,
    /// The pointer, in DIPs of the view.
    at: (f32, f32),
    /// Where in the picture it was taken, 0 to 1 each way.
    grab: (f32, f32),
    /// How large the picture is in the hand, of what it was.
    size: Tween,
    over: Option<Hit>,
}

/// What one screen shows.
struct View {
    /// What Hull draws, and behind it what Windows does (not shown for a picture of Hull).
    hwnd: HWND,
    stage: HWND,
    screen: RECT,
    scale: f32,
    /// What no bar is on, in DIPs of the screen.
    free: R,
    surf: Surface,
    pics: Stack,
    hits: Vec<(R, Hit)>,
    /// The small desktops, and the plus after them.
    minis: Vec<R>,
    add: Option<R>,
}

pub struct Overview {
    /// The main screen's view.
    pub hwnd: HWND,
    pub open: bool,
    views: Vec<View>,
    /// How many of them are shown: one for each screen there is.
    screens: usize,
    wins: Vec<Win>,
    /// Which of them lies over which: the last one on top.
    order: Vec<usize>,
    away: Vec<Away>,
    sel: Option<usize>,
    /// A key chose: what is chosen is marked.
    keyed: bool,
    hover: Option<Hit>,
    typed: String,
    desktops: (usize, usize),
    /// 0: the windows as they are on the desktop. 1: spread.
    t: Tween,
    /// 0: each picture where it was. 1: at its place.
    shift: Tween,
    /// Closed, the pictures on their way back.
    leaving: bool,
    /// A flight that begins with the next frame drawn: where to. Its clock starts there and not where it was asked for,
    /// since by the time the view is on the screen and has the keyboard a third of the flight would be over.
    launch: Option<f32>,
    /// A glide that begins with the next frame drawn, for the same reason: finding the windows and drawing the names again
    /// take time, and all of it would show as one large first step.
    glide: bool,
    /// The window gone to, on the way back: its picture lies over all others.
    top: Option<usize>,
    /// What Hull draws was last drawn without the names of the pictures that glide.
    bare: bool,
    /// Pictures moved, or are other ones, since the pointer was last asked what it is on.
    unsettled: bool,
    /// Windows dropped on another desktop that Windows has not put there yet: they are not shown again meanwhile.
    sent: Vec<HWND>,
    drag: Option<Drag>,
    /// Where the button went down, on what, in which view.
    press: Option<(i32, i32, Option<Hit>, usize)>,
    /// What Hull draws has changed.
    dirty: bool,
    /// The window that was in front when it opened.
    before: HWND,
    /// The desktop itself, and where its window is.
    shell: Option<(HWND, RECT)>,
}

/// Whether it is open, for whoever changes the desktop on another thread: the keyboard then stays with it.
static SHOWING: AtomicBool = AtomicBool::new(false);

pub fn showing() -> bool {
    SHOWING.load(Ordering::Relaxed)
}

thread_local! {
    /// The pointer or the fingers asked for what comes next, a moment ago: it moves.
    static HAND: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// What is asked for next is asked for by the pointer or the fingers, not by a key: Task View then flies open and shut.
pub fn by_hand() {
    HAND.with(|h| h.set(Some(std::time::Instant::now())));
}

fn hand() -> bool {
    HAND.with(|h| h.take()).is_some_and(|t| t.elapsed().as_millis() < 200)
}

/// Pictures of Hull and films of it: nothing of the PC's own is shown, and nothing moves.
fn flat() -> bool {
    super::shots::active() || super::film::on()
}

/// Whether it may fly open and shut: not where nothing moves, and not unseen (no frame comes while the screen is off).
fn moves() -> bool {
    !flat() && !anim::reduced() && !super::idle::screen_off()
}

fn make_view() -> View {
    let class = gdi::register_class("HullOverview", Some(proc_));
    let behind = gdi::register_class("HullOverviewStage", Some(stage_proc));
    let hwnd = draw::layered_popup(class, WS_EX_TOPMOST | WS_EX_TOOLWINDOW);
    let stage = gdi::popup(behind, WS_EX_TOPMOST | WS_EX_NOACTIVATE);
    View { hwnd, stage, screen: RECT::default(), scale: 1.0, free: R::default(), surf: Surface::new(hwnd), pics: Stack::default(), hits: Vec::new(), minis: Vec::new(), add: None }
}

impl Overview {
    pub fn create() -> Overview {
        let main = make_view();
        Overview {
            hwnd: main.hwnd,
            open: false,
            views: vec![main],
            screens: 1,
            wins: Vec::new(),
            order: Vec::new(),
            away: Vec::new(),
            sel: None,
            keyed: false,
            hover: None,
            typed: String::new(),
            desktops: (1, 0),
            t: Tween::new(0.0),
            shift: Tween::new(1.0),
            leaving: false,
            launch: None,
            glide: false,
            top: None,
            bare: false,
            unsettled: false,
            sent: Vec::new(),
            drag: None,
            press: None,
            dirty: false,
            before: HWND::default(),
            shell: None,
        }
    }

    /// Where a picture lies when the view is open: in the hand, or on its way to its place.
    fn lies(&self, i: usize) -> R {
        let w = &self.wins[i];
        if let Some(d) = self.drag.as_ref().filter(|d| d.win == i) {
            let k = d.size.value();
            let (pw, ph) = (w.place.w * k, w.place.h * k);
            return R::new(d.at.0 - d.grab.0 * pw, d.at.1 - d.grab.1 * ph, pw, ph);
        }
        mix(w.was, w.place, self.shift.value())
    }

    /// Where it is seen now.
    fn seen(&self, i: usize) -> R {
        mix(self.wins[i].from, self.lies(i), self.t.value())
    }

    /// Every picture goes on from where it is now.
    fn from_here(&mut self) {
        let now: Vec<R> = (0..self.wins.len()).map(|i| self.lies(i)).collect();
        for (w, r) in self.wins.iter_mut().zip(now) {
            w.was = r;
        }
        self.shift.set(0.0);
        self.glide = true;
    }

    fn view_of(&self, hwnd: HWND) -> Option<usize> {
        self.views.iter().take(self.screens).position(|v| v.hwnd == hwnd || v.stage == hwnd)
    }

    /// The pictures fly out or back, or glide to new places.
    fn flies(&self) -> bool {
        self.launch.is_some() || self.glide || !self.t.done() || !self.shift.done()
    }

    fn moving(&self) -> bool {
        self.flies() || self.drag.as_ref().is_some_and(|d| !d.size.done())
    }
}

/// The order the large pictures lie in, the last one on top: as they are, then the window gone to, then the one in the
/// hand. The one gone to is not moved within `order` itself: the small pictures follow that, and would all be made again,
/// and every large one with them (`sys::thumbs::Stack`). Pure.
fn stacked(order: &[usize], top: Option<usize>, held: Option<usize>) -> Vec<usize> {
    let top = top.filter(|t| Some(*t) != held && order.contains(t));
    order.iter().copied().filter(|i| Some(*i) != top && Some(*i) != held).chain(top).chain(held).collect()
}

/// Whether a glide that is under way goes on as it is: every picture there is now was on its way to the place it has now.
/// `under_way`: where each one was going, by its window. Pure.
fn goes_on(under_way: &std::collections::HashMap<isize, R>, now: &[(isize, R)]) -> bool {
    !under_way.is_empty() && now.iter().all(|(h, place)| under_way.get(h) == Some(place))
}

fn mix(a: R, b: R, k: f32) -> R {
    let m = |x: f32, y: f32| x + (y - x) * k;
    R::new(m(a.x, b.x), m(a.y, b.y), m(a.w, b.w), m(a.h, b.h))
}

/// How much is seen of what Hull adds to the windows (their outlines and names, the small desktops), with the windows `t` of
/// the way out. It is where they will lie and does not fly with them: so it comes when they are nearly there and goes as
/// they set off, and no outline stands in a window that has grown past it. Pure.
fn around(t: f32) -> f32 {
    let k = ((t - 0.55) / 0.45).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

// ------------------------------------------------------------------------------------------------------- where things go (pure)

/// Columns and rows for `n` pictures in a `w` x `h` room, near the shape of a screen. Pure.
pub fn grid(n: usize, w: f32, h: f32) -> (usize, usize) {
    if n == 0 {
        return (1, 1);
    }
    let mut best = (1, n, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let cw = (w - GAP * (cols - 1) as f32) / cols as f32;
        let ch = (h - GAP * (rows - 1) as f32) / rows as f32 - NAME;
        // The size a 16:10 picture gets in such a cell.
        let k = (cw / 16.0).min(ch / 10.0);
        if k > best.2 {
            best = (cols, rows, k);
        }
    }
    (best.0, best.1)
}

/// The windows in even rows, in the order they are on the screen: the pictures, and how much of its window the smallest
/// is. Pure.
fn in_rows(wins: &[R], area: R) -> (Vec<R>, f32) {
    let n = wins.len();
    let (cols, rows) = grid(n, area.w, area.h);
    let cw = (area.w - GAP * (cols - 1) as f32) / cols as f32;
    let ch = (area.h - GAP * (rows - 1) as f32) / rows as f32;
    // From the top down, and each row from the left. Windows in one place (each filling the screen) keep their order.
    let mut by: Vec<usize> = (0..n).collect();
    by.sort_by(|a, b| wins[*a].cy().total_cmp(&wins[*b].cy()));
    for row in by.chunks_mut(cols) {
        row.sort_by(|a, b| wins[*a].cx().total_cmp(&wins[*b].cx()));
    }
    let total = rows as f32 * ch + (rows - 1) as f32 * GAP;
    let (mut out, mut least) = (vec![R::default(); n], LARGEST);
    for (at, &i) in by.iter().enumerate() {
        let (row, col) = (at / cols, at % cols);
        let in_row = if row == rows - 1 { n - row * cols } else { cols };
        let row_w = in_row as f32 * cw + (in_row - 1) as f32 * GAP;
        let (x, y) = (area.cx() - row_w / 2.0 + col as f32 * (cw + GAP), area.cy() - total / 2.0 + row as f32 * (ch + GAP));
        let w = wins[i];
        let k = (cw / w.w).min((ch - NAME) / w.h).min(LARGEST);
        least = least.min(k);
        out[i] = R::new(x + (cw - w.w * k) / 2.0, y + (ch - NAME - w.h * k) / 2.0, w.w * k, w.h * k);
    }
    (out, least)
}

/// Each window's picture near where the window is on its screen (`screen`: its size), all as much of their windows as
/// each other: as large as lets them lie apart in `area`, with room for a name under each. They start where the windows
/// are, as seen from the middle of the screen, and push each other apart. None: they do not come apart. Pure.
fn apart(wins: &[R], screen: (f32, f32), area: R) -> Option<(Vec<R>, f32)> {
    let n = wins.len();
    let widest = wins.iter().map(|w| w.w).fold(1.0, f32::max);
    let highest = wins.iter().map(|w| w.h).fold(1.0, f32::max);
    let mut k = LARGEST.min(area.w / widest).min((area.h - NAME) / highest);
    while k >= SMALLEST {
        // (middle, half its size with the name under it)
        let mut b: Vec<(f32, f32, f32, f32)> =
            wins.iter().map(|w| (area.cx() + (w.cx() - screen.0 / 2.0) * area.w / screen.0 * KEPT, area.cy() + (w.cy() - screen.1 / 2.0) * area.h / screen.1 * KEPT, w.w * k / 2.0, (w.h * k + NAME) / 2.0)).collect();
        let mut still = false;
        for _ in 0..400 {
            still = true;
            for i in 0..n {
                for j in i + 1..n {
                    let (dx, dy) = (b[j].0 - b[i].0, b[j].1 - b[i].1);
                    let (ox, oy) = (b[i].2 + b[j].2 + GAP - dx.abs(), b[i].3 + b[j].3 + GAP - dy.abs());
                    if ox > 0.5 && oy > 0.5 {
                        still = false;
                        // The way that takes less of the room there is. Two in one place: the one more in front goes left.
                        if ox / area.w <= oy / area.h {
                            let d = ox / 2.0 * if dx < 0.0 { -1.0 } else { 1.0 };
                            (b[i].0, b[j].0) = (b[i].0 - d, b[j].0 + d);
                        } else {
                            let d = oy / 2.0 * if dy < 0.0 { -1.0 } else { 1.0 };
                            (b[i].1, b[j].1) = (b[i].1 - d, b[j].1 + d);
                        }
                    }
                }
            }
            for p in b.iter_mut() {
                let (x, y) = (p.0.clamp(area.x + p.2, (area.right() - p.2).max(area.x + p.2)), p.1.clamp(area.y + p.3, (area.bottom() - p.3).max(area.y + p.3)));
                if (x - p.0).abs() > 0.5 || (y - p.1).abs() > 0.5 {
                    still = false;
                }
                (p.0, p.1) = (x, y);
            }
            if still {
                break;
            }
        }
        if still {
            return Some((b.iter().map(|p| R::new(p.0 - p.2, p.1 - p.3, p.2 * 2.0, p.3 * 2.0 - NAME)).collect(), k));
        }
        k *= 0.94;
    }
    None
}

/// Where each window's picture goes: near where the window is, unless that makes them much smaller than even rows would
/// (many windows that each fill the screen are all in one place). Pure.
pub fn spread(wins: &[R], screen: (f32, f32), area: R) -> Vec<R> {
    if wins.is_empty() {
        return Vec::new();
    }
    let (rows, least) = in_rows(wins, area);
    match apart(wins, screen, area) {
        Some((near, k)) if k >= least * 0.8 => near,
        _ => rows,
    }
}

/// The small desktops along the top of `free`, `n` of them, each the shape of the screen (`shape`: its width over its
/// height), with a plus after them when `plus`: their pictures, the plus, and where what is under them begins. Pure.
fn strip(n: usize, plus: bool, free: R, shape: f32) -> (Vec<R>, Option<R>, f32) {
    const BETWEEN: f32 = 18.0;
    let between = (n - 1 + plus as usize) as f32 * BETWEEN;
    let width = |h: f32| n as f32 * h * shape + if plus { h * 0.56 } else { 0.0 } + between;
    // All of them fit across, however many there are.
    let room = free.w - 48.0;
    let h = if width(MINI) > room { (MINI * (room - between) / (width(MINI) - between)).max(24.0) } else { MINI };
    let (w, y) = (h * shape, free.y + 18.0);
    let x = free.cx() - width(h) / 2.0;
    let minis = (0..n).map(|i| R::new(x + i as f32 * (w + BETWEEN), y, w, h)).collect();
    let add = plus.then(|| R::new(x + n as f32 * (w + BETWEEN), y, h * 0.56, h));
    (minis, add, y + h + 30.0)
}

/// Where a window at `frame` (pixels on a screen of `size`) lies in a small picture of that screen at `mini`, and the part
/// of it that is on the screen (pixels of the window). None: none of it is. Pure.
fn small(frame: RECT, size: (i32, i32), mini: RECT) -> Option<(RECT, RECT)> {
    let on = RECT { left: frame.left.max(0), top: frame.top.max(0), right: frame.right.min(size.0), bottom: frame.bottom.min(size.1) };
    if on.right <= on.left || on.bottom <= on.top || size.0 <= 0 || size.1 <= 0 {
        return None;
    }
    let x = |v: i32| mini.left + (v as f64 * (mini.right - mini.left) as f64 / size.0 as f64).round() as i32;
    let y = |v: i32| mini.top + (v as f64 * (mini.bottom - mini.top) as f64 / size.1 as f64).round() as i32;
    let at = RECT { left: x(on.left), top: y(on.top), right: x(on.right), bottom: y(on.bottom) };
    let part = RECT { left: on.left - frame.left, top: on.top - frame.top, right: on.right - frame.left, bottom: on.bottom - frame.top };
    (at.right > at.left && at.bottom > at.top).then_some((at, part))
}

/// Whether a window is meant by what was typed: each word is in its title or its program's name. Pure.
fn meant(title: &str, exe: Option<&str>, typed: &str) -> bool {
    let of = format!("{} {}", title, exe.map(util::file_name).unwrap_or("").trim_end_matches(".exe")).to_lowercase();
    typed.to_lowercase().split_whitespace().all(|w| of.contains(w))
}

// ------------------------------------------------------------------------------------------------------------ what there is

/// What is asked of Windows when the view opens, and again when windows or desktops changed.
struct Found {
    /// Each window with where it shows and its screen, front to back.
    tasks: Vec<(Task, RECT, RECT)>,
    away: Vec<(HWND, usize, RECT, RECT)>,
    desktops: (usize, usize),
    shell: Option<(HWND, RECT)>,
}

/// Not while the app is borrowed: a window of Hull's own is asked for its name.
fn find() -> Found {
    let list = tasks::list();
    super::taskbar::want_pictures(&list);
    let desks = desktops::read();
    let film = super::film::on();
    let tasks = list.into_iter().map(|t| (if film { gdi::window_rect(t.hwnd) } else { snap::visible(t.hwnd) }, gdi::monitor_of(t.hwnd), t)).map(|(f, m, t)| (t, f, m)).collect();
    let hidden = tasks::hidden();
    let on = desktops::of(&hidden);
    let away = hidden.into_iter().zip(on).filter_map(|(h, d)| d.filter(|d| *d != desks.1).map(|d| (h, d, snap::visible(h), gdi::monitor_of(h)))).collect();
    let shell = unsafe { GetShellWindow() };
    Found { tasks, away, desktops: desks, shell: (!shell.is_invalid() && !flat()).then(|| (shell, gdi::window_rect(shell))) }
}

/// What is under no bar on screen `s`, in pixels: the bar and the dock stay over the view, as they are over the desktop.
fn free_of(s: RECT, scale: f32) -> RECT {
    let clear = super::screens::Anchor { screen: s, edge: super::config::Edge::Left, ..Default::default() }.clear(scale).screen;
    if flat() {
        return clear;
    }
    let (work, _) = gdi::areas_at((s.left + s.right) / 2, (s.top + s.bottom) / 2);
    RECT { left: clear.left.max(work.left), top: clear.top.max(work.top), right: clear.right.min(work.right), bottom: clear.bottom.min(work.bottom) }
}

/// Puts what was found into the view. `glide`: the pictures that stay go from where they are to their new places.
fn take(o: &mut Overview, f: Found, glide: bool) {
    let seen: std::collections::HashMap<isize, R> = if glide { (0..o.wins.len()).filter(|i| !o.wins[*i].gone).map(|i| (o.wins[i].task.hwnd.0 as isize, o.lies(i))).collect() } else { Default::default() };
    // A glide under way: where each picture came from and where it was going.
    let under_way: std::collections::HashMap<isize, (R, R)> =
        if glide && (o.glide || !o.shift.done()) { o.wins.iter().filter(|w| w.live && !w.gone).map(|w| (w.task.hwnd.0 as isize, (w.was, w.place))).collect() } else { Default::default() };
    let chosen = o.sel.and_then(|i| o.wins.get(i)).map(|w| w.task.hwnd);
    let front = f.tasks.first().map(|t| t.0.hwnd);
    // A picture in the hand stays there while its window is there: the view looks again by itself, a moment after a window
    // was closed, and that is no reason to drop it.
    let held = o.drag.take().and_then(|d| o.wins.get(d.win).map(|w| (w.task.hwnd, d)));
    let sent = o.sent.clone();
    let views: Vec<(RECT, f32)> = o.views.iter().take(o.screens).map(|v| (v.screen, v.scale)).collect();
    let on = |screen: RECT, frame: RECT| {
        let view = views.iter().position(|v| v.0 == screen).unwrap_or(0);
        let s = views[view].0;
        (view, RECT { left: frame.left - s.left, top: frame.top - s.top, right: frame.right - s.left, bottom: frame.bottom - s.top })
    };
    let typed = o.typed.clone();
    o.wins = f
        .tasks
        .into_iter()
        .map(|(task, frame, screen)| {
            let (view, frame) = on(screen, frame);
            let k = views[view].1;
            let from = R::new(frame.left as f32 / k, frame.top as f32 / k, (frame.right - frame.left) as f32 / k, (frame.bottom - frame.top) as f32 / k);
            let live = !task.minimized && from.w >= 1.0 && from.h >= 1.0;
            let fits = meant(&task.title, task.exe.as_deref(), &typed);
            let gone = sent.contains(&task.hwnd);
            Win { task, view, frame, from, place: R::default(), was: R::default(), live, fits, gone }
        })
        .collect();
    o.away = f
        .away
        .into_iter()
        .map(|(hwnd, desk, frame, screen)| {
            let (view, frame) = on(screen, frame);
            Away { hwnd, desk, view, frame }
        })
        .collect();
    o.desktops = f.desktops;
    o.shell = f.shell;
    place(o);
    for w in o.wins.iter_mut() {
        w.was = seen.get(&(w.task.hwnd.0 as isize)).copied().unwrap_or(w.place);
    }
    let going: std::collections::HashMap<isize, R> = under_way.iter().map(|(h, p)| (*h, p.1)).collect();
    let now: Vec<(isize, R)> = o.wins.iter().filter(|w| w.live && !w.gone).map(|w| (w.task.hwnd.0 as isize, w.place)).collect();
    if goes_on(&going, &now) {
        // Looked again while they glide, and nothing is to go elsewhere: the glide is not begun anew half way.
        for w in o.wins.iter_mut() {
            if let Some(p) = under_way.get(&(w.task.hwnd.0 as isize)) {
                w.was = p.0;
            }
        }
    } else if glide && o.wins.iter().any(|w| w.live && !w.gone && w.was != w.place) {
        // It begins with the next frame drawn (`step`).
        o.shift.set(0.0);
        o.glide = true;
    } else {
        o.shift.set(1.0);
        o.glide = false;
    }
    // Front to back as they were found: the one in front is drawn last.
    o.order = (0..o.wins.len()).rev().collect();
    o.top = None;
    let at = |h: Option<HWND>| h.and_then(|h| o.wins.iter().position(|w| w.task.hwnd == h));
    o.sel = at(chosen).or(at(front)).or((!o.wins.is_empty()).then_some(0));
    let desks = o.desktops.0;
    o.drag = held.and_then(|(h, d)| {
        let win = o.wins.iter().position(|w| w.task.hwnd == h && w.live && !w.gone)?;
        Some(Drag { win, over: d.over.filter(|h| !matches!(h, Hit::Desktop(n) if n >= &desks)), ..d })
    });
    choose_what_fits(o);
    // What the pointer is on is asked again once this is drawn and at rest (`step`): the pictures are other ones.
    o.hover = None;
    o.unsettled = true;
    o.dirty = true;
}

/// Where everything goes on each screen: the small desktops, the pictures, the minimized windows' names.
fn place(o: &mut Overview) {
    let (n, _) = o.desktops;
    for vi in 0..o.screens {
        let v = &mut o.views[vi];
        let (sw, sh) = ((v.screen.right - v.screen.left) as f32 / v.scale, (v.screen.bottom - v.screen.top) as f32 / v.scale);
        let (minis, add, under) = strip(n.max(1), n < desktops::MOST && !super::film::on(), v.free, sw / sh.max(1.0));
        (v.minis, v.add) = (minis, add);
        let free = v.free;
        let small: Vec<usize> = (0..o.wins.len()).filter(|i| o.wins[*i].view == vi && !o.wins[*i].live && !o.wins[*i].gone).collect();
        let large: Vec<usize> = (0..o.wins.len()).filter(|i| o.wins[*i].view == vi && o.wins[*i].live && !o.wins[*i].gone).collect();
        let below = if small.is_empty() { 26.0 } else { 78.0 };
        let area = R::new(free.x + 44.0, under + 14.0, free.w - 88.0, free.bottom() - below - under - 14.0);
        let rects = spread(&large.iter().map(|i| o.wins[*i].from).collect::<Vec<_>>(), (sw, sh), area);
        for (i, r) in large.iter().zip(rects) {
            o.wins[*i].place = r;
        }
        // The minimized ones: a row of names, in the middle of the bottom.
        let label = Text::new(12.5, WHITE).w(500);
        let widths: Vec<f32> = small.iter().map(|i| draw::measure(&name_of(&o.wins[*i].task), &label).min(170.0) + 54.0).collect();
        let all = widths.iter().sum::<f32>() + (small.len().max(1) - 1) as f32 * 10.0;
        let mut x = (free.cx() - all / 2.0).max(free.x + 16.0);
        for (i, w) in small.iter().zip(widths) {
            o.wins[*i].place = R::new(x, free.bottom() - 62.0, w, 36.0);
            x += w + 10.0;
        }
    }
}

fn name_of(t: &Task) -> String {
    if t.title.is_empty() { t.exe.as_deref().map(util::file_name).unwrap_or("").trim_end_matches(".exe").to_string() } else { t.title.clone() }
}

/// What was typed changed: which windows it means, and one of them is the chosen one.
fn choose_what_fits(o: &mut Overview) {
    let typed = o.typed.clone();
    for w in o.wins.iter_mut() {
        w.fits = meant(&w.task.title, w.task.exe.as_deref(), &typed);
    }
    if o.sel.is_none_or(|i| o.wins.get(i).is_none_or(|w| !w.fits || w.gone)) {
        o.sel = o.wins.iter().position(|w| w.fits && !w.gone);
    }
}

// --------------------------------------------------------------------------------------------------------- opening, closing

pub fn toggle() {
    let hand = hand();
    if with_app(|a| a.overview.open).unwrap_or(false) {
        leave(None, hand);
    } else {
        open_with(hand);
    }
}

/// Opens it at once.
pub fn open() {
    open_with(false);
}

fn open_with(motion: bool) {
    let Some((main, leaving)) = with_app(|a| (a.overview.hwnd, a.overview.leaving)) else { return };
    let motion = motion && moves();
    // On its way out: it turns back.
    if leaving {
        with_app(|a| {
            let o = &mut a.overview;
            (o.open, o.leaving) = (true, false);
            // Not yet on its way out: it stays.
            if o.launch.take().is_none() {
                o.t.to(1.0, anim::FLIES_OUT, Curve::Flight);
            }
        });
        SHOWING.store(true, Ordering::Relaxed);
        tasks::activate(main);
        gdi::invalidate(main);
        return;
    }
    super::close_popups_except(main);
    super::switcher::cancel();
    let before = tasks::front();
    let screens = if flat() { vec![gdi::screen()] } else { gdi::monitors() };
    // A view for each screen, made once and kept.
    let have = with_app(|a| a.overview.views.len()).unwrap_or(1);
    let more: Vec<View> = (have..screens.len()).map(|_| make_view()).collect();
    let views: Vec<(HWND, HWND)> = with_app(|a| {
        a.overview.views.extend(more);
        a.overview.views.iter().map(|v| (v.hwnd, v.stage)).collect()
    })
    .unwrap_or_default();
    // Each on its screen before anything is measured: a screen has its own scale.
    for ((hwnd, stage), s) in views.iter().zip(&screens) {
        unsafe {
            let _ = SetWindowPos(*hwnd, None, s.left, s.top, s.right - s.left, s.bottom - s.top, SWP_NOACTIVATE | SWP_NOZORDER);
            if !flat() {
                let _ = SetWindowPos(*stage, None, s.left, s.top, s.right - s.left, s.bottom - s.top, SWP_NOACTIVATE | SWP_NOZORDER);
            }
        }
    }
    let scales: Vec<(f32, RECT)> = views.iter().zip(&screens).map(|((h, _), s)| (gdi::dpi(*h) as f32 / 96.0, free_of(*s, gdi::dpi(*h) as f32 / 96.0))).collect();
    let found = find();
    with_app(|a| {
        let o = &mut a.overview;
        o.screens = screens.len().min(o.views.len());
        for ((v, s), (scale, free)) in o.views.iter_mut().zip(&screens).zip(&scales) {
            (v.screen, v.scale) = (*s, *scale);
            v.free = R::new((free.left - s.left) as f32 / scale, (free.top - s.top) as f32 / scale, (free.right - free.left) as f32 / scale, (free.bottom - free.top) as f32 / scale);
        }
        o.wins.clear();
        o.typed.clear();
        o.sent.clear();
        (o.sel, o.keyed, o.press, o.before) = (None, !motion, None, before);
        take(o, found, false);
        (o.open, o.leaving, o.launch) = (true, false, None);
        o.t.set(if motion { 0.0 } else { 1.0 });
        // Drawn before it is shown: with motion, every window where it is on the desktop.
        step(a);
    });
    SHOWING.store(true, Ordering::Relaxed);
    for (i, (hwnd, stage)) in views.iter().enumerate() {
        if i >= screens.len() {
            gdi::hide(*hwnd);
            gdi::hide(*stage);
            continue;
        }
        if !flat() {
            draw::show(*stage, true, false);
        }
        draw::show(*hwnd, true, false);
    }
    tasks::activate(main);
    if !flat() {
        bars_over();
    }
    // Now it flies: the view is on the screen, and nothing more keeps this thread from drawing.
    if motion {
        with_app(|a| a.overview.launch = Some(1.0));
        gdi::invalidate(main);
    }
    crate::log!("task view: {} screens, {} windows here, moving: {motion}", screens.len(), with_app(|a| a.overview.wins.len()).unwrap_or(0));
}

/// The bars, the edges that bring hidden ones back and the screen's corners stay over the view, as over any window.
fn bars_over() {
    let bars: Vec<HWND> = with_app(|a| a.taskbar.views.iter().map(|v| v.hwnd).chain(a.topbar.views.iter().map(|v| v.hwnd)).chain([a.taskbar.hwnd, a.topbar.hwnd, a.island.hwnd]).collect()).unwrap_or_default();
    for h in bars {
        if gdi::visible(h) {
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
    super::autohide::screen_changed();
    super::corners::place();
}

/// Closes it at once.
pub fn close() {
    leave(None, false);
}

/// Closes it and goes to a window (None: to the one that was in front). `motion`: the pictures fly back first.
fn leave(to: Option<HWND>, motion: bool) {
    let Some((open, leaving, main, before)) = with_app(|a| (a.overview.open, a.overview.leaving, a.overview.hwnd, a.overview.before)) else { return };
    if !open {
        // On its way out already: gone at once when something else needs the screen.
        if leaving && !motion {
            hide();
        }
        return;
    }
    SHOWING.store(false, Ordering::Relaxed);
    if !motion || !moves() {
        hide();
        if let Some(h) = to {
            tasks::activate(h);
        }
        return;
    }
    with_app(|a| {
        let o = &mut a.overview;
        (o.open, o.leaving, o.drag, o.press) = (false, true, None, None);
        // The one gone to lands on top.
        o.top = to.and_then(|h| o.wins.iter().position(|w| w.task.hwnd == h));
        o.launch = Some(0.0);
    });
    // It is in front under the view already when the view has gone.
    let to = to.or(Some(before).filter(|h| unsafe { IsWindow(Some(*h)).as_bool() && !IsIconic(*h).as_bool() } && tasks::is_task(*h)));
    if let Some(h) = to {
        tasks::activate(h);
    }
    gdi::invalidate(main);
}

fn hide() {
    // Off the screen first, and only then without its pictures. The other way round Windows shows the view once more with
    // none of them: one frame of nothing but its black ground, where the desktop and its windows have just landed.
    let views = with_app(|a| a.overview.views.iter().map(|v| (v.hwnd, v.stage)).collect::<Vec<_>>()).unwrap_or_default();
    SHOWING.store(false, Ordering::Relaxed);
    for (hwnd, stage) in views {
        gdi::hide(hwnd);
        gdi::hide(stage);
    }
    with_app(|a| {
        let o = &mut a.overview;
        (o.open, o.leaving, o.drag, o.press) = (false, false, None, None);
        (o.launch, o.glide, o.top, o.bare, o.unsettled, o.hover) = (None, false, None, false, false, None);
        o.wins.clear();
        o.away.clear();
        o.order.clear();
        o.sent.clear();
        for v in o.views.iter_mut() {
            v.pics.clear();
            v.hits.clear();
            // A screen-sized picture: not kept while closed.
            v.surf.rest();
        }
        unsafe {
            let _ = KillTimer(Some(o.hwnd), TIMER_REFRESH);
            let _ = KillTimer(Some(o.hwnd), TIMER_AGAIN);
        }
        super::idle::trim_soon();
    });
}

/// Windows or desktops are not what they were: the view shows what there is now.
fn again(glide: bool) {
    again_without(glide, None);
}

/// The same, and `gone` is not among them whatever Windows still says of it.
fn again_without(glide: bool, gone: Option<HWND>) {
    if !with_app(|a| a.overview.open).unwrap_or(false) {
        return;
    }
    let mut found = find();
    found.tasks.retain(|t| Some(t.0.hwnd) != gone);
    let main = with_app(|a| {
        take(&mut a.overview, found, glide);
        a.overview.hwnd
    });
    if let Some(h) = main {
        gdi::invalidate(h);
    }
}

/// A window has gone, the shell says: the others take their new places now, not when the view next looks (a third of a
/// second after its cross was clicked).
pub fn window_gone(h: HWND) {
    if with_app(|a| a.overview.open && a.overview.wins.iter().any(|w| w.task.hwnd == h && !w.gone)).unwrap_or(false) {
        again_without(true, Some(h));
    }
}

/// Windows shows another desktop, or has one more or less.
pub fn desks_changed() {
    let Some(main) = with_app(|a| a.overview.open.then_some(a.overview.hwnd)).flatten() else { return };
    // The pictures that stay glide: a window dropped on the plus makes a desktop first, and this comes a moment before the
    // window is said to be there. Shown at once here, they would be at their new places with no glide left to make.
    again(true);
    // It shows the desktop it is on now, and keeps the keyboard.
    if crate::util::window_pid(unsafe { GetForegroundWindow() }) != std::process::id() {
        tasks::activate(main);
    }
}

// ------------------------------------------------------------------------------------------------------------------ drawing

/// One frame: what Hull draws when that changed, else only how much of it shows, and every live picture where it is now.
/// Returns whether the view has flown shut and is to go.
fn step(a: &mut App) -> bool {
    {
        let o = &mut a.overview;
        if !o.open && !o.leaving {
            return false;
        }
        // What flies is seen at the screen's next refresh: its time is that one, so its steps are even.
        if o.moving() && !flat() {
            anim::to_refresh();
        }
        if let Some(to) = o.launch.take() {
            o.t.fly(to);
        }
        // A glide begins here too, and a step on its way: the frame before this one showed the pictures at rest.
        if std::mem::take(&mut o.glide) {
            o.shift.to(1.0, SHIFTS, Curve::Flight);
            o.shift.ahead(anim::period());
        }
        if o.flies() {
            o.unsettled = true;
        } else {
            // Landed: the names that stepped aside are drawn again, and what the pointer is on is marked, in one drawing.
            if o.bare {
                o.dirty = true;
            }
            if std::mem::take(&mut o.unsettled) && o.open && o.drag.is_none() {
                let h = under_pointer(o);
                if o.hover != h {
                    (o.hover, o.dirty) = (h, true);
                }
            }
        }
    }
    let icons = a.overview.dirty.then(|| a.taskbar.pics.clone());
    let o = &mut a.overview;
    let t = o.t.value();
    // What Hull draws is where things will be: it comes and goes as a whole.
    let alpha = if flat() { 1.0 } else { around(t) };
    // The live pictures first: placing them takes under a millisecond, drawing the names again most of a frame's time, and
    // what moves is not to wait for what stands.
    for vi in 0..o.screens {
        // Pictures of Hull show none of the PC's own.
        if flat() {
            break;
        }
        let want = pictures(o, vi);
        let v = &mut o.views[vi];
        v.pics.sync(v.stage, &want);
    }
    if let Some(icons) = icons {
        o.dirty = false;
        o.bare = false;
        for vi in 0..o.screens {
            let scene = Scene::of(o, vi, &icons);
            o.bare |= scene.cards.iter().any(|k| k.bare);
            let v = &mut o.views[vi];
            let (sw, sh) = ((v.screen.right - v.screen.left) as f32 / v.scale, (v.screen.bottom - v.screen.top) as f32 / v.scale);
            v.surf.draw(sw, sh, |c| scene.draw(c, sw, sh));
            v.surf.present(v.screen.left, v.screen.top, alpha);
            if super::film::on() {
                let px = |r: R| RECT { left: v.surf.px(r.x), top: v.surf.px(r.y), right: v.surf.px(r.right()), bottom: v.surf.px(r.bottom()) };
                super::film::previews(v.hwnd, &scene.cards.iter().filter(|k| k.live).map(|k| (k.hwnd, px(k.at))).collect::<Vec<_>>());
            }
            v.hits = scene.hits;
        }
    } else {
        for v in o.views.iter_mut().take(o.screens) {
            v.surf.fade(alpha);
        }
    }
    if o.moving() {
        anim::frame(o.hwnd);
        return false;
    }
    o.leaving
}

/// The live pictures of one screen, from the one behind all others to the one on top.
fn pictures(o: &Overview, vi: usize) -> Vec<Shown> {
    let v = &o.views[vi];
    let t = o.t.value();
    let px = |r: R| RECT { left: (r.x * v.scale).round() as i32, top: (r.y * v.scale).round() as i32, right: (r.right() * v.scale).round() as i32, bottom: (r.bottom() * v.scale).round() as i32 };
    let size = (v.screen.right - v.screen.left, v.screen.bottom - v.screen.top);
    let strength = |k: f32| (k.clamp(0.0, 1.0) * 255.0).round() as u8;
    let key = |kind: u64, h: HWND| kind << 60 | h.0 as usize as u64;
    let mut out = Vec::new();
    // The desktop, which goes dim as the windows leave it, and the same on each small desktop.
    if let Some((shell, at)) = o.shell {
        let part = Some(RECT { left: v.screen.left - at.left, top: v.screen.top - at.top, right: v.screen.right - at.left, bottom: v.screen.bottom - at.top });
        out.push(Shown { key: 1, of: shell, at: RECT { left: 0, top: 0, right: size.0, bottom: size.1 }, part, strength: strength(1.0 - (1.0 - DIM) * t) });
        for (d, m) in v.minis.iter().enumerate() {
            out.push(Shown { key: 0x100 + d as u64, of: shell, at: px(*m), part, strength: strength(around(t)) });
        }
    }
    // The windows on the small desktops: those of the other ones, and this one's.
    for w in o.away.iter().rev().filter(|w| w.view == vi) {
        if let Some((at, part)) = v.minis.get(w.desk).and_then(|m| small(w.frame, size, px(*m))) {
            out.push(Shown { key: key(2, w.hwnd), of: w.hwnd, at, part: Some(part), strength: strength(around(t)) });
        }
    }
    for w in o.order.iter().map(|i| &o.wins[*i]).filter(|w| w.view == vi && w.live && !w.gone) {
        if let Some((at, part)) = v.minis.get(o.desktops.1).and_then(|m| small(w.frame, size, px(*m))) {
            out.push(Shown { key: key(2, w.task.hwnd), of: w.task.hwnd, at, part: Some(part), strength: strength(around(t)) });
        }
    }
    // The windows themselves, the one in the hand over all.
    let held = o.drag.as_ref().map(|d| d.win);
    for i in stacked(&o.order, o.top, held) {
        let w = &o.wins[i];
        if w.view == vi && w.live && !w.gone {
            let faint = FAINT + ((255 - FAINT) as f32 * (1.0 - t)) as u8;
            out.push(Shown { key: key(3, w.task.hwnd), of: w.task.hwnd, at: px(o.seen(i)), part: None, strength: if w.fits { 255 } else { faint } });
        }
    }
    out
}

/// A window's picture as Hull draws around it.
struct Card {
    hwnd: HWND,
    at: R,
    name: String,
    icon: Option<Picture>,
    own: bool,
    live: bool,
    /// Chosen by a key, or under the pointer.
    ring: bool,
    hot: bool,
    cross: Option<(R, bool)>,
    faint: bool,
    /// Its picture is gliding to this place: nothing is drawn around it until it is there.
    bare: bool,
}

/// What Hull draws on one screen.
struct Scene {
    flat: bool,
    /// Each small desktop: where, whether it is the one shown, under the pointer, under a window in the hand.
    minis: Vec<(R, bool, bool, bool)>,
    add: Option<(R, bool)>,
    cards: Vec<Card>,
    typed: String,
    empty: bool,
    hits: Vec<(R, Hit)>,
}

impl Scene {
    fn of(o: &Overview, vi: usize, icons: &std::collections::HashMap<isize, Option<Picture>>) -> Scene {
        let v = &o.views[vi];
        let over = o.drag.as_ref().and_then(|d| d.over);
        let held = o.drag.as_ref().map(|d| d.win);
        let gliding = o.glide || !o.shift.done();
        let mut hits = Vec::new();
        let mut minis = Vec::new();
        for (d, m) in v.minis.iter().enumerate() {
            hits.push((R::new(m.x - 6.0, m.y - 6.0, m.w + 12.0, m.h + 34.0), Hit::Desktop(d)));
            minis.push((*m, d == o.desktops.1, o.hover == Some(Hit::Desktop(d)) && held.is_none(), over == Some(Hit::Desktop(d)) && d != o.desktops.1));
        }
        let add = v.add.map(|r| {
            hits.push((R::new(r.x - 6.0, r.y - 6.0, r.w + 12.0, r.h + 12.0), Hit::Add));
            (r, over == Some(Hit::Add) || (o.hover == Some(Hit::Add) && held.is_none()))
        });
        let mut cards = Vec::new();
        for (i, w) in o.wins.iter().enumerate().filter(|(i, w)| w.view == vi && !w.gone && Some(*i) != held) {
            let hot = matches!(o.hover, Some(Hit::Win(j)) | Some(Hit::Close(j)) if j == i) && held.is_none();
            let cross = (hot && w.live).then(|| (R::new(w.place.right() - 15.0, w.place.y - 11.0, 26.0, 26.0), o.hover == Some(Hit::Close(i))));
            if let Some((r, _)) = cross {
                hits.push((r, Hit::Close(i)));
            }
            hits.push((if w.live { R::new(w.place.x, w.place.y, w.place.w, w.place.h + NAME) } else { w.place }, Hit::Win(i)));
            cards.push(Card {
                hwnd: w.task.hwnd,
                at: w.place,
                name: name_of(&w.task),
                icon: icons.get(&(w.task.hwnd.0 as isize)).cloned().flatten(),
                own: util::class_name(w.task.hwnd) == "HullSettings",
                live: w.live,
                ring: o.keyed && o.sel == Some(i),
                hot,
                cross,
                faint: !w.fits,
                bare: gliding && w.live && w.was != w.place,
            });
        }
        // The crosses first: each lies on its picture.
        hits.sort_by_key(|(_, h)| !matches!(h, Hit::Close(_)));
        Scene { flat: flat(), minis, add, empty: vi == 0 && o.wins.iter().all(|w| w.gone), cards, typed: if vi == 0 { o.typed.clone() } else { String::new() }, hits }
    }

    fn draw(&self, c: &mut Canvas, sw: f32, sh: f32) {
        // Nearly nothing, everywhere: a click beside the windows is the view's too. In a picture of Hull, the dimmed screen.
        c.rect(0.0, 0.0, sw, sh, theme::BLACK.alpha(if self.flat { 0.62 } else { 0.012 }));
        for (i, (m, shown, hot, taking)) in self.minis.iter().enumerate() {
            if self.flat {
                c.rrect(m.x, m.y, m.w, m.h, 5.0, theme::solid());
            }
            let (line, width) = if *taking { (theme::accent(), 2.5) } else if *shown { (WHITE.alpha(0.92), 2.0) } else if *hot { (WHITE.alpha(0.55), 1.5) } else { (WHITE.alpha(0.2), 1.0) };
            c.rrect_line(m.x - 3.0, m.y - 3.0, m.w + 6.0, m.h + 6.0, 6.0, line, width);
            c.text(&format!("Desktop {}", i + 1), m.x - 20.0, m.bottom() + 8.0, m.w + 40.0, 18.0, &Text::new(12.0, if *shown { WHITE } else { ON_DARK }).w(if *shown { 600 } else { 500 }).center());
        }
        if let Some((r, hot)) = self.add {
            c.rrect(r.x, r.y, r.w, r.h, 6.0, WHITE.alpha(if hot { 0.2 } else { 0.09 }));
            c.icon(icon::PLUS, r.cx(), r.cy(), 18.0, WHITE.alpha(if hot { 1.0 } else { 0.75 }), 1.8);
        }
        if self.empty {
            c.text("No windows on this desktop", 0.0, sh / 2.0 - 12.0, sw, 24.0, &Text::new(16.0, ON_DARK).center());
        }
        let label = Text::new(12.5, WHITE.alpha(0.94)).w(500);
        for k in self.cards.iter().filter(|k| !k.bare) {
            let at = k.at;
            let tone = if k.faint { 0.4 } else { 1.0 };
            let (isz, room) = (18.0, if k.live { at.w.max(190.0) - 34.0 } else { at.w - 54.0 });
            let tw = draw::measure(&k.name, &label).min(room).max(1.0);
            let all = isz + 8.0 + tw;
            // A minimized window: its name alone, in a row at the bottom.
            let (x, y) = if k.live { (at.cx() - all / 2.0, at.bottom() + 8.0) } else { (at.x + 14.0, at.y + 8.0) };
            if k.live {
                if self.flat {
                    c.rrect(at.x, at.y, at.w, at.h, round::CHIP, theme::solid());
                } else {
                    // An edge, for a dark window on a dark desktop. No shadow: what Hull draws lies over the pictures.
                    c.rrect_line(at.x - 0.5, at.y - 0.5, at.w + 1.0, at.h + 1.0, 3.0, WHITE.alpha(0.14 * tone), 1.0);
                }
                if k.ring || k.hot {
                    c.rrect_line(at.x - 2.0, at.y - 2.0, at.w + 4.0, at.h + 4.0, 5.0, if k.ring { theme::accent() } else { WHITE.alpha(0.7) }, if k.ring { 3.0 } else { 2.0 });
                    c.rrect(x - 10.0, y - 2.0, all + 20.0, 24.0, 12.0, WHITE.alpha(0.16));
                }
            } else {
                c.rrect(at.x, at.y, at.w, at.h, 18.0, WHITE.alpha(if k.ring || k.hot { 0.24 } else { 0.11 } * tone));
                if k.ring {
                    c.rrect_line(at.x, at.y, at.w, at.h, 18.0, theme::accent(), 2.0);
                }
            }
            let ir = R::new(x, y + 1.0, isz, isz);
            match &k.icon {
                _ if k.own => c.keel(ir, WHITE),
                Some(p) => c.picture(p, ir.x, ir.y, ir.w, tone),
                None => c.letter_tile(&k.name, ir, 5.0),
            }
            c.text(&k.name, ir.right() + 8.0, y, tw + 2.0, 20.0, &label.color(WHITE.alpha(0.94 * tone)));
            if let Some((r, hot)) = k.cross {
                c.circle(r.cx(), r.cy(), 12.0, if hot { theme::DANGER } else { draw::hex(0x1c1c21, 0.96) });
                c.circle_line(r.cx(), r.cy(), 12.0, WHITE.alpha(0.28), 1.0);
                c.icon(icon::CLOSE, r.cx(), r.cy(), 13.0, WHITE, 1.9);
            }
        }
        if !self.typed.is_empty() {
            let t = Text::new(14.0, WHITE).w(600);
            let w = draw::measure(&self.typed, &t) + 36.0;
            let (x, y) = ((sw - w) / 2.0, self.minis.first().map_or(120.0, |m| m.0.bottom() + 34.0));
            c.rrect(x, y, w, 30.0, 15.0, draw::hex(0x1c1c21, 0.94));
            c.rrect_line(x, y, w, 30.0, 15.0, WHITE.alpha(0.22), 1.0);
            c.text(&self.typed, x, y + 5.0, w, 20.0, &t.center());
        }
    }
}

// -------------------------------------------------------------------------------------------------------------- what is done

/// What the pointer is on, wherever it is now: asked when the pictures have landed, since it is not followed while they
/// move. Nothing when something else is under it (a bar lies over the view), and in pictures of Hull.
fn under_pointer(o: &Overview) -> Option<Hit> {
    if flat() {
        return None;
    }
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.ok()?;
    let under = unsafe { WindowFromPoint(p) };
    let vi = o.views.iter().take(o.screens).position(|v| v.hwnd == under)?;
    let v = &o.views[vi];
    let (x, y) = ((p.x - v.screen.left) as f32 / v.scale, (p.y - v.screen.top) as f32 / v.scale);
    // Where things are now, not where they were last drawn.
    Scene::of(o, vi, &Default::default()).hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
}

fn hit_at(vi: usize, x: i32, y: i32) -> Option<Hit> {
    with_app(|a| {
        let v = a.overview.views.get(vi)?;
        let (dx, dy) = (x as f32 / v.scale, y as f32 / v.scale);
        v.hits.iter().find(|(r, _)| r.contains(dx, dy)).map(|(_, h)| *h)
    })
    .flatten()
}

/// Goes to a window. `motion`: the pictures fly back, and it is the one on top.
fn pick(i: usize, motion: bool) {
    match with_app(|a| a.overview.wins.get(i).map(|w| (w.task.hwnd, w.live))).flatten() {
        Some((h, live)) => leave(Some(h), motion && live),
        None => leave(None, false),
    }
}

fn close_window(i: usize) {
    let Some((target, hwnd)) = with_app(|a| a.overview.wins.get(i).map(|w| (w.task.hwnd, a.overview.hwnd))).flatten() else { return };
    tasks::close(target);
    // What there is again once the window had time to go, and once more for one that asked something first.
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_REFRESH, 350, None);
        let _ = SetTimer(Some(hwnd), TIMER_AGAIN, 1500, None);
    }
}

/// A window was dropped on a desktop (`None`: on the plus, a new one). It is there when Windows has put it there.
fn send(i: usize, to: Option<usize>) {
    let Some((target, main, n)) = with_app(|a| {
        let o = &mut a.overview;
        let w = o.wins.get_mut(i)?;
        w.gone = true;
        let h = w.task.hwnd;
        o.sent.push(h);
        o.dirty = true;
        Some((h.0 as isize, o.hwnd, o.desktops.0))
    })
    .flatten() else {
        return;
    };
    gdi::invalidate(main);
    let to = to.unwrap_or(n);
    super::spawn("hull-send", move || {
        let done = desktops::send(HWND(target as *mut _), to, true);
        crate::log!("task view: a window to desktop {}: {:?}", to + 1, done);
        super::ui_call(move || {
            if let Err(e) = &done {
                super::island::hint(icon::DESKTOP, e.clone());
            }
            // There, or not moved after all: as Windows says from here on.
            with_app(|a| a.overview.sent.retain(|h| h.0 as isize != target));
            again(true);
        });
    });
}

fn add_desktop() {
    super::spawn("hull-desktop", || {
        if let Err(e) = desktops::add() {
            crate::log!("task view: no new desktop: {e}");
            super::ui_call(move || super::island::hint(icon::DESKTOP, e));
        }
    });
}

/// An arrow: the window that lies that way, on any screen. Tab: the next one, Shift+Tab the one before.
fn move_sel(vk: usize) {
    use snap::Arrow;
    with_app(|a| {
        let o = &mut a.overview;
        let can: Vec<usize> = (0..o.wins.len()).filter(|i| o.wins[*i].fits && !o.wins[*i].gone).collect();
        if can.is_empty() {
            return;
        }
        let at = |i: usize| {
            let (w, v) = (&o.wins[i], &o.views[o.wins[i].view]);
            let px = |d: f32| (d * v.scale).round() as i32;
            RECT { left: v.screen.left + px(w.place.x), top: v.screen.top + px(w.place.y), right: v.screen.left + px(w.place.right()), bottom: v.screen.top + px(w.place.bottom()) }
        };
        let now = o.sel.filter(|s| can.contains(s));
        // The first key only shows which one is chosen.
        let next = match (now, vk) {
            (Some(s), _) if !o.keyed => s,
            (None, _) => can[0],
            (Some(s), 0x09) => {
                let back = unsafe { GetKeyState(0x10) } < 0;
                let p = can.iter().position(|c| *c == s).unwrap_or(0);
                can[(p + if back { can.len() - 1 } else { 1 }) % can.len()]
            }
            (Some(s), k) => {
                let dir = match k {
                    0x25 => Arrow::Left,
                    0x26 => Arrow::Up,
                    0x27 => Arrow::Right,
                    _ => Arrow::Down,
                };
                let others: Vec<usize> = can.iter().copied().filter(|c| *c != s).collect();
                crate::sys::arrange::toward(at(s), &others.iter().map(|i| at(*i)).collect::<Vec<_>>(), dir).map_or(s, |j| others[j])
            }
        };
        (o.sel, o.keyed, o.dirty) = (Some(next), true, true);
    });
}

fn typed(ch: Option<char>) {
    with_app(|a| {
        let o = &mut a.overview;
        match ch {
            Some(c) => o.typed.push(c),
            None => {
                o.typed.pop();
            }
        }
        o.typed = o.typed.trim_start().to_string();
        o.keyed = true;
        choose_what_fits(o);
        o.dirty = true;
    });
}

/// The pointer moved over a view. Returns whether anything is to be drawn again.
fn on_mouse_move(vi: usize, x: i32, y: i32) -> bool {
    let h = hit_at(vi, x, y);
    with_app(|a| {
        let o = &mut a.overview;
        let scale = o.views[vi].scale;
        let at = (x as f32 / scale, y as f32 / scale);
        if let Some(d) = o.drag.as_mut() {
            let over = h.filter(|h| matches!(h, Hit::Desktop(_) | Hit::Add));
            d.at = at;
            if d.over != over {
                d.over = over;
                o.dirty = true;
            }
            return true;
        }
        // Held and moved: the picture comes along.
        if let Some((px, py, Some(Hit::Win(i)), pv)) = o.press {
            let far = (x - px).abs().max((y - py).abs()) as f32 > 6.0 * scale;
            if far && pv == vi && o.wins.get(i).is_some_and(|w| w.live && !w.gone) && o.t.done() {
                o.from_here();
                let r = o.wins[i].place;
                let mut size = Tween::new(1.0);
                size.to(0.55, 160, Curve::Out);
                let grab = (((px as f32 / scale - r.x) / r.w.max(1.0)).clamp(0.0, 1.0), ((py as f32 / scale - r.y) / r.h.max(1.0)).clamp(0.0, 1.0));
                o.drag = Some(Drag { win: i, at, grab, size, over: None });
                (o.hover, o.dirty) = (None, true);
                return true;
            }
        }
        // While the pictures fly or glide nothing is marked: that would draw every name again, which takes most of a
        // frame's time, in the middle of the motion. It is marked when they land (`step`).
        if o.flies() {
            o.unsettled = true;
            return false;
        }
        if o.hover != h {
            (o.hover, o.dirty) = (h, true);
            return true;
        }
        false
    })
    .unwrap_or(false)
}

fn on_button_up(vi: usize, x: i32, y: i32, middle: bool) {
    let h = hit_at(vi, x, y);
    let Some((press, drag)) = with_app(|a| {
        let o = &mut a.overview;
        let drag = o.drag.as_ref().map(|d| (d.win, d.over));
        if drag.is_some() {
            // Let go beside every desktop: back to its place.
            o.from_here();
            (o.drag, o.dirty) = (None, true);
        }
        (if middle { o.press } else { o.press.take() }, drag)
    }) else {
        return;
    };
    if let Some((i, over)) = drag {
        match over {
            Some(Hit::Desktop(d)) if with_app(|a| a.overview.desktops.1 != d).unwrap_or(false) => send(i, Some(d)),
            Some(Hit::Add) => send(i, None),
            _ => {}
        }
        return;
    }
    // A click is on what the button went down on.
    if !middle && press.is_none_or(|p| p.2 != h || p.3 != vi) {
        return;
    }
    match (h, middle) {
        (Some(Hit::Close(i)), _) | (Some(Hit::Win(i)), true) => close_window(i),
        (Some(Hit::Win(i)), false) => pick(i, true),
        (Some(Hit::Desktop(d)), false) => {
            if with_app(|a| a.overview.desktops.1).unwrap_or(0) == d {
                leave(None, true);
            } else {
                // The keyboard goes to the desktop itself before the view does. Hidden with it, the view would leave it to
                // the window it was opened over, and Windows goes back to the desktop of a window that gets the keyboard:
                // an empty desktop has none of its own to take it instead.
                SHOWING.store(false, Ordering::Relaxed);
                desktops::to_the_desktop();
                close();
                desktops::go(d);
            }
        }
        (Some(Hit::Add), false) => add_desktop(),
        (None, false) => leave(None, true),
        _ => {}
    }
}

unsafe extern "system" fn stage_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, FillRect, GetStockObject, HBRUSH, HDC};
    match msg {
        WM_ERASEBKGND => unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(wparam.0 as *mut _), &r, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            LRESULT(1)
        },
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => {
            super::request_quit();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let view = || with_app(|a| a.overview.view_of(hwnd)).flatten();
    // The main view draws them all.
    let again = || gdi::invalidate(with_app(|a| a.overview.hwnd).unwrap_or(hwnd));
    match msg {
        super::WM_HULL_REDRAW => {
            gdi::redraw_taken(hwnd);
            if with_app(step) == Some(true) {
                hide();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_REFRESH || wparam.0 == TIMER_AGAIN => {
            unsafe {
                let _ = KillTimer(Some(hwnd), wparam.0);
            }
            self::again(true);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = util::lparam_point(lparam);
            if view().is_some_and(|vi| on_mouse_move(vi, x, y)) {
                again();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = util::lparam_point(lparam);
            if let Some(vi) = view() {
                let h = hit_at(vi, x, y);
                with_app(|a| a.overview.press = Some((x, y, h, vi)));
                unsafe {
                    SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = util::lparam_point(lparam);
            if msg == WM_LBUTTONUP {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if let Some(vi) = view() {
                on_button_up(vi, x, y, msg == WM_MBUTTONUP);
                again();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match wparam.0 {
                0x1B => {
                    // What was typed goes first.
                    if with_app(|a| !a.overview.typed.is_empty()) == Some(true) {
                        with_app(|a| a.overview.typed.clear());
                        typed(None);
                    } else {
                        close();
                    }
                }
                0x0D => match with_app(|a| a.overview.sel).flatten() {
                    Some(i) => pick(i, false),
                    None => close(),
                },
                k @ (0x25..=0x28 | 0x09) => move_sel(k),
                0x2E => {
                    if let Some(i) = with_app(|a| a.overview.sel).flatten() {
                        close_window(i);
                    }
                }
                0x08 => typed(None),
                _ => {}
            }
            again();
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wparam.0 as u32).filter(|c| !c.is_control()) {
                typed(Some(c));
                again();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if util::loword(wparam.0) as u32 == WA_INACTIVE {
                // To another screen's view, or to the window it flies shut over: not away.
                let to = HWND(lparam.0 as *mut _);
                let ours = with_app(|a| a.overview.leaving || a.overview.view_of(to).is_some()).unwrap_or(true);
                if !ours {
                    close();
                }
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            close();
            LRESULT(0)
        }
        WM_CLOSE => {
            super::request_quit();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32) = (1920.0, 1080.0);
    const AREA: R = R { x: 44.0, y: 190.0, w: 1832.0, h: 820.0 };

    #[test]
    fn what_hull_adds_goes_first_and_comes_last() {
        assert_eq!((around(0.0), around(0.55), around(1.0)), (0.0, 0.0, 1.0));
        // Three frames into the flight back (0.85, 0.69, 0.53 of the way) nothing of it is left.
        assert!(around(0.85) > 0.6 && around(0.69) < 0.3 && around(0.53) == 0.0);
        assert!((1..=100).all(|i| around(i as f32 / 100.0) >= around((i - 1) as f32 / 100.0)), "it never goes back");
    }

    #[test]
    fn a_glide_has_no_large_step() {
        // The most of the way one frame carries on a screen that shows 60 a second.
        let most = |c: Curve, ms: f64| {
            let n = (ms * 0.06).ceil() as usize;
            (0..n).map(|i| c.ease((i + 1) as f64 / 0.06 / ms) - c.ease(i as f64 / 0.06 / ms)).fold(0.0, f64::max)
        };
        assert!(most(Curve::Flight, SHIFTS as f64) < 0.155, "{}", most(Curve::Flight, SHIFTS as f64));
        // What it was: a third of the way in one frame.
        assert!(most(Curve::InOut, 220.0) > 0.3);
    }

    #[test]
    fn the_window_gone_to_lies_on_top_and_the_others_stay() {
        // Front to back 0, 1, 2: drawn 2, 1, 0.
        assert_eq!(stacked(&[2, 1, 0], None, None), [2, 1, 0]);
        assert_eq!(stacked(&[2, 1, 0], Some(1), None), [2, 0, 1], "the one gone to is drawn last");
        assert_eq!(stacked(&[2, 1, 0], Some(0), None), [2, 1, 0], "the one in front already: nothing changes");
        assert_eq!(stacked(&[2, 1, 0], Some(1), Some(2)), [0, 1, 2], "the one in the hand over that");
        assert_eq!(stacked(&[2, 1, 0], Some(2), Some(2)), [1, 0, 2], "once, when it is both");
        assert_eq!(stacked(&[2, 1, 0], Some(7), None), [2, 1, 0], "one that is not there");
    }

    #[test]
    fn a_glide_under_way_goes_on_when_nothing_goes_elsewhere() {
        let at = |x: f32| R::new(x, 0.0, 100.0, 80.0);
        let going: std::collections::HashMap<isize, R> = [(1, at(0.0)), (2, at(200.0)), (3, at(400.0))].into_iter().collect();
        assert!(goes_on(&going, &[(1, at(0.0)), (2, at(200.0)), (3, at(400.0))]));
        assert!(goes_on(&going, &[(1, at(0.0)), (3, at(400.0))]), "one fewer, the others where they were going");
        assert!(!goes_on(&going, &[(1, at(0.0)), (2, at(210.0)), (3, at(400.0))]), "one goes elsewhere now");
        assert!(!goes_on(&going, &[(1, at(0.0)), (4, at(200.0))]), "a new one");
        assert!(!goes_on(&Default::default(), &[(1, at(0.0))]), "no glide under way");
    }

    /// No two over each other, each with room for its name, all in their room.
    fn lie_apart(v: &[R], area: R) {
        for (i, a) in v.iter().enumerate() {
            assert!(a.x >= area.x - 1.0 && a.y >= area.y - 1.0 && a.right() <= area.right() + 1.0 && a.bottom() + NAME <= area.bottom() + 1.0, "{i} is in its room: {a:?}");
            for (j, b) in v.iter().enumerate().skip(i + 1) {
                let beside = a.right() <= b.x + 1.0 || b.right() <= a.x + 1.0;
                let above = a.bottom() + NAME <= b.y + 1.0 || b.bottom() + NAME <= a.y + 1.0;
                assert!(beside || above, "{i} and {j} lie over each other: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn grid_is_near_square_on_a_wide_screen() {
        assert_eq!(grid(1, 1300.0, 700.0), (1, 1));
        assert_eq!(grid(4, 1300.0, 700.0), (2, 2));
        let (c, r) = grid(7, 1300.0, 700.0);
        assert!(c * r >= 7 && c >= r);
    }

    #[test]
    fn a_window_s_picture_stays_on_its_side() {
        // Two halves of the screen.
        let wins = [R::new(0.0, 40.0, 960.0, 1000.0), R::new(960.0, 40.0, 960.0, 1000.0)];
        let v = spread(&wins, SCREEN, AREA);
        lie_apart(&v, AREA);
        assert!(v[0].cx() < AREA.cx() && v[1].cx() > AREA.cx(), "left stays left: {v:?}");
        assert!((v[0].w / wins[0].w - v[1].w / wins[1].w).abs() < 0.001, "both as much of their windows");
        // One alone is large, and still a picture of it.
        let one = spread(&[R::new(0.0, 40.0, 1920.0, 1000.0)], SCREEN, AREA);
        lie_apart(&one, AREA);
        assert!(one[0].w > 1100.0 && one[0].w < 1920.0 * 0.7, "{one:?}");
        assert!((one[0].cx() - AREA.cx()).abs() < 2.0);
        // Four in the corners keep their corners.
        let four = [R::new(0.0, 0.0, 900.0, 500.0), R::new(1000.0, 0.0, 900.0, 500.0), R::new(0.0, 560.0, 900.0, 500.0), R::new(1000.0, 560.0, 900.0, 500.0)];
        let v = spread(&four, SCREEN, AREA);
        lie_apart(&v, AREA);
        assert!(v[0].cx() < v[1].cx() && v[2].cx() < v[3].cx() && v[0].cy() < v[2].cy() && v[1].cy() < v[3].cy(), "{v:?}");
        assert!(spread(&[], SCREEN, AREA).is_empty());
    }

    #[test]
    fn windows_in_one_place_are_not_made_tiny() {
        // Each fills the screen: all are in the same place.
        let full = R::new(0.0, 0.0, 1920.0, 1040.0);
        for n in 1..=14 {
            let wins = vec![full; n];
            let v = spread(&wins, SCREEN, AREA);
            assert_eq!(v.len(), n);
            lie_apart(&v, AREA);
            let (_, rows) = in_rows(&wins, AREA);
            assert!(v.iter().all(|r| r.w / full.w >= rows * 0.8 - 0.001), "{n}: no smaller than in even rows");
        }
        let two = spread(&[full, full], SCREEN, AREA);
        assert!((two[0].cy() - two[1].cy()).abs() < 2.0 && two[0].cx() < two[1].cx(), "beside each other, the one in front first: {two:?}");
        // Windows of every size, many of them.
        let mixed: Vec<R> = (0..18).map(|i| R::new((i * 97 % 1300) as f32, (i * 53 % 600) as f32, 300.0 + (i * 71 % 500) as f32, 240.0 + (i * 37 % 400) as f32)).collect();
        lie_apart(&spread(&mixed, SCREEN, AREA), AREA);
    }

    #[test]
    fn the_small_desktops_fit_across() {
        let free = R::new(0.0, 32.0, 1920.0, 1000.0);
        let (minis, add, under) = strip(3, true, free, 16.0 / 9.0);
        assert_eq!(minis.len(), 3);
        assert!((minis[0].h - MINI).abs() < 0.01 && (minis[0].w / minis[0].h - 16.0 / 9.0).abs() < 0.01);
        let add = add.unwrap();
        assert!(((minis[0].x - free.x) - (free.right() - add.right())).abs() < 1.0, "in the middle");
        assert!(under > minis[0].bottom() && minis[0].y > free.y);
        // Ten on a narrow screen: smaller, and still on it.
        let narrow = R::new(0.0, 0.0, 1000.0, 700.0);
        let (minis, add, _) = strip(10, false, narrow, 16.0 / 9.0);
        assert!(add.is_none() && minis[0].x >= 0.0 && minis[9].right() <= 1000.0 && minis[0].h < MINI);
        assert!(minis.windows(2).all(|p| p[1].x > p[0].right()));
    }

    #[test]
    fn a_window_on_a_small_desktop_is_cut_at_the_screen_s_edge() {
        let mini = RECT { left: 100, top: 10, right: 292, bottom: 118 };
        let size = (1920, 1080);
        // The whole screen: the whole small one.
        assert_eq!(small(RECT { left: 0, top: 0, right: 1920, bottom: 1080 }, size, mini), Some((mini, RECT { left: 0, top: 0, right: 1920, bottom: 1080 })));
        // Half off the right edge: only what is on the screen.
        let (at, part) = small(RECT { left: 1440, top: 540, right: 2400, bottom: 1080 }, size, mini).unwrap();
        assert_eq!((at.left, at.right, at.top, at.bottom), (244, 292, 64, 118));
        assert_eq!(part, RECT { left: 0, top: 0, right: 480, bottom: 540 });
        // On another screen altogether.
        assert_eq!(small(RECT { left: 2000, top: 0, right: 2600, bottom: 400 }, size, mini), None);
    }

    #[test]
    fn typing_means_the_windows_with_that_in_their_name() {
        assert!(meant("main.rs - hull - Code", Some(r"C:\Apps\Code.exe"), ""));
        assert!(meant("main.rs - hull - Code", Some(r"C:\Apps\Code.exe"), "hull"));
        assert!(meant("Inbox", Some(r"C:\Apps\Thunderbird.exe"), "thun in"));
        assert!(!meant("Inbox", Some(r"C:\Apps\Thunderbird.exe"), "hull"));
    }
}
