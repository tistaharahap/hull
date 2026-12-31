//! Motion: easing curves, values that move between two states over time, and the frame clock.
//!
//! The rules (Studio): strong ease-out for things that appear or respond, ease-in-out for things that move on screen, the
//! drawer curve for the island's morph; under 300 ms; leaving is faster than arriving; nothing grows from nothing; nothing a
//! key opens animates at all. With Windows' "Animation effects" off, every duration is zero. One motion is longer and
//! softer: what flies far across the screen ([`Tween::fly`]), where a strong ease-out is three large jumps and then nothing.
//! The windows of Task View fly, and the dock flies out from its edge in the same time.
//!
//! What is moving and gets a new target keeps its speed: it slows down, turns and settles as a spring with no bounce
//! ([`Spring`]). Only what starts from rest follows its curve. So the island, a panel or a page changing its mind half way
//! never jerks, and a page let go of goes on as fast as the fingers moved it ([`Tween::fling`]).
//!
//! Frames: a window that is still moving calls [`frame`] at the end of drawing; a thread waits for the screen's next refresh
//! and tells the main window, which asks each of those windows to draw again. With none asking, the thread sleeps. (A
//! Windows timer comes at best 64 times a second, unevenly, and only after everything else: motion stuttered.)
//!
//! A frame is drawn at some moment between two refreshes and seen at the next one. What moves far takes its time from
//! that refresh ([`to_refresh`]), not from the moment of drawing: then its steps are as even as the screen shows them.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// cubic-bezier(.23, 1, .32, 1): entering, responding.
    Out,
    /// cubic-bezier(.77, 0, .175, 1): moving on screen.
    InOut,
    /// cubic-bezier(.32, .72, 0, 1): the island's morph.
    Drawer,
    /// cubic-bezier(.25, .5, .3, 1): flying far across the screen. It starts at its speed and keeps it for a while, so no
    /// frame carries much more than an eighth of the way.
    Flight,
    Linear,
}

impl Curve {
    fn points(self) -> (f64, f64, f64, f64) {
        match self {
            Curve::Out => (0.23, 1.0, 0.32, 1.0),
            Curve::InOut => (0.77, 0.0, 0.175, 1.0),
            Curve::Drawer => (0.32, 0.72, 0.0, 1.0),
            Curve::Flight => (0.25, 0.5, 0.3, 1.0),
            Curve::Linear => (0.0, 0.0, 1.0, 1.0),
        }
    }

    /// Progress `t` (0..=1 of the time) to progress of the value.
    pub fn ease(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        if self == Curve::Linear || t == 0.0 || t == 1.0 {
            return t;
        }
        let (x1, y1, x2, y2) = self.points();
        bezier(x1, y1, x2, y2, t)
    }
}

/// The y of a CSS-style cubic Bézier at x = `x` (Newton's method, then bisection when that stalls).
fn bezier(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;
    let sx = |t: f64| ((ax * t + bx) * t + cx) * t;
    let dx = |t: f64| (3.0 * ax * t + 2.0 * bx) * t + cx;
    let mut t = x;
    for _ in 0..8 {
        let err = sx(t) - x;
        if err.abs() < 1e-6 {
            return ((ay * t + by) * t + cy) * t;
        }
        let d = dx(t);
        if d.abs() < 1e-6 {
            break;
        }
        t -= err / d;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    t = x;
    for _ in 0..40 {
        let v = sx(t);
        if (v - x).abs() < 1e-6 {
            break;
        }
        if v < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    ((ay * t + by) * t + cy) * t
}

/// A flight out and back, in ms. Longer than Hull's other motions, and on a softer curve: a window crosses half a screen, and
/// what is under 300 ms on a strong ease-out is seen as three large jumps.
pub const FLIES_OUT: u32 = 320;
pub const FLIES_BACK: u32 = 240;

thread_local! {
    static FROZEN: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

/// The clock stands still from here until `thaw`: everything in one drawing sees the same moment. Without it a motion can
/// end half way through a frame: drawn as still moving, then not asked to be drawn again, it would stay like that.
pub fn freeze() {
    FROZEN.with(|f| f.set(None));
    let now = clock();
    FROZEN.with(|f| f.set(Some(now)));
}

pub fn thaw() {
    FROZEN.with(|f| f.set(None));
}

/// Seconds since some moment, standing still while a drawing is made.
pub fn clock() -> f64 {
    thread_local! {
        static START: Instant = Instant::now();
    }
    FROZEN.with(|f| f.get()).or_else(super::film::clock).unwrap_or_else(|| START.with(|s| s.elapsed().as_secs_f64()))
}

// The counter DWM tells its times in. Declared here: the `windows` crate has it behind a feature Hull does not build.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}

/// How long until the screen's next refresh, and how long one lasts, in seconds. None when Windows does not say, or says
/// what no screen does.
fn refresh() -> Option<(f64, f64)> {
    use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
    let mut i = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
    let (mut now, mut each) = (0i64, 0i64);
    unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &mut i).ok()?;
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut each);
    }
    // The fields are packed: each is copied out.
    let (at, period) = ({ i.qpcVBlank } as i64, { i.qpcRefreshPeriod } as i64);
    until(at, period, now, each)
}

/// The same from what was read: a refresh at `at` and one every `period` after and before it, the time `now`, all in counts
/// of which there are `each` a second. The refresh Windows names can be the next one or one that has been.
fn until(at: i64, period: i64, now: i64, each: i64) -> Option<(f64, f64)> {
    // From 20 to 1000 times a second.
    if each <= 0 || period < each / 1000 || period > each / 20 {
        return None;
    }
    Some(((at - now).rem_euclid(period) as f64 / each as f64, period as f64 / each as f64))
}

/// How long the screen shows one frame, in seconds (a 60th when Windows does not say).
pub fn period() -> f64 {
    refresh().map_or(1.0 / 60.0, |r| r.1)
}

/// The clock stands at the screen's next refresh, until `thaw`: for a drawing of what moves far. It is seen then, whenever
/// between two refreshes it was drawn, so its steps are even though the drawings are not.
pub fn to_refresh() {
    if super::film::clock().is_some() {
        return;
    }
    FROZEN.with(|f| f.set(None));
    let now = clock();
    FROZEN.with(|f| f.set(Some(now + refresh().map_or(0.0, |r| r.0))));
}

/// Whether Windows' "Animation effects" setting is off (then nothing moves).
pub fn reduced() -> bool {
    if super::config::reduce_motion() {
        return true;
    }
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    !on.as_bool()
}

/// A spring that settles without swinging past its target (critically damped), from any distance and speed.
#[derive(Clone, Copy, Debug)]
struct Spring {
    /// How stiff: it is there, to a thousandth, after `SETTLED / w` seconds.
    w: f64,
    /// Where it starts, seen from the target, and how fast it goes there (per second).
    d: f64,
    v: f64,
}

const SETTLED: f64 = 9.0;

impl Spring {
    fn new(d: f64, v: f64, dur: f64) -> Spring {
        let w = SETTLED / dur;
        // Faster than this towards the target it would go past it.
        let v = if v * d < 0.0 && v.abs() > w * d.abs() { -w * d } else { v };
        Spring { w, d, v }
    }

    /// How far from the target it is after `t` seconds, and its speed.
    fn at(&self, t: f64) -> (f64, f64) {
        let (e, b) = ((-self.w * t).exp(), self.v + self.w * self.d);
        ((self.d + b * t) * e, (b - self.w * (self.d + b * t)) * e)
    }
}

/// A value that moves to a new target over time, from wherever it is now and at the speed it has (so a change mid-way neither
/// jumps nor jerks).
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: f64,
    dur: f64,
    curve: Curve,
    /// It was moving when it got this target.
    spring: Option<Spring>,
}

impl Tween {
    pub fn new(v: f32) -> Tween {
        Tween { from: v, to: v, start: 0.0, dur: 0.0, curve: Curve::Out, spring: None }
    }

    /// Moves to `to` over `ms` milliseconds (none with reduced motion).
    pub fn to(&mut self, to: f32, ms: u32, curve: Curve) {
        if (to - self.to).abs() < f32::EPSILON && !self.done() {
            return;
        }
        let v = if self.done() { 0.0 } else { self.speed() };
        self.go(to, ms, curve, v);
    }

    /// The same for what a hand let go of while it moved, `v` a second.
    pub fn fling(&mut self, to: f32, ms: u32, curve: Curve, v: f32) {
        self.go(to, ms, curve, v as f64);
    }

    fn go(&mut self, to: f32, ms: u32, curve: Curve, v: f64) {
        let now = self.value();
        self.from = now;
        self.to = to;
        self.start = clock();
        self.dur = if reduced() { 0.0 } else { ms as f64 / 1000.0 };
        self.curve = curve;
        self.spring = (self.dur > 0.0 && v != 0.0).then(|| Spring::new((now - to) as f64, v, self.dur));
    }

    /// How fast it goes now, a second.
    fn speed(&self) -> f64 {
        if self.done() {
            return 0.0;
        }
        let t = clock() - self.start;
        match &self.spring {
            Some(s) => s.at(t).1,
            None => {
                const D: f64 = 0.004;
                let (a, b) = ((t / self.dur - D).max(0.0), (t / self.dur + D).min(1.0));
                (self.to - self.from) as f64 * (self.curve.ease(b) - self.curve.ease(a)) / ((b - a) * self.dur)
            }
        }
    }

    /// Its place changed by `d` the other way: it is seen where it was, and goes on at the speed it has.
    pub fn shift(&mut self, seen: f32) {
        let v = self.speed();
        *self = Tween::new(seen);
        if v != 0.0 {
            // Said again at once by `to`, which asks for the speed.
            self.go(seen, 1000, Curve::Out, v);
        }
    }

    /// Jumps to `v` (no motion: keyboard-opened surfaces, first values).
    pub fn set(&mut self, v: f32) {
        *self = Tween::new(v);
    }

    /// It began `secs` earlier than it did: what is drawn first is already that far on its way.
    pub fn ahead(&mut self, secs: f64) {
        self.start -= secs;
    }

    /// Flies out (to 1) or back (to 0), in the frame that is being drawn: said there and not where it was asked for, since what
    /// is done until the first frame is on the screen would be time lost from the flight. The clock is to be at the screen's
    /// next refresh ([`to_refresh`]).
    pub fn fly(&mut self, to: f32) {
        if (self.value() - to).abs() <= f32::EPSILON {
            return;
        }
        let rests = self.done();
        self.to(to, if to > 0.5 { FLIES_OUT } else { FLIES_BACK }, Curve::Flight);
        // The frame before this one showed it at rest, so this is the first step. Turned round half way, it goes on from
        // where it is.
        if rests {
            self.ahead(period());
        }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn value(&self) -> f32 {
        if self.dur <= 0.0 {
            return self.to;
        }
        let t = (clock() - self.start) / self.dur;
        if t >= 1.0 {
            return self.to;
        }
        match &self.spring {
            Some(s) => self.to + s.at(t * self.dur).0 as f32,
            None => self.from + (self.to - self.from) * self.curve.ease(t) as f32,
        }
    }

    pub fn done(&self) -> bool {
        self.dur <= 0.0 || clock() - self.start >= self.dur
    }
}

/// The light under what the pointer is on in a list. It glides from one to the next, and comes and goes in its place; to what
/// a key chose it goes at once.
#[derive(Clone, Copy, Debug)]
pub struct Glow {
    y: Tween,
    lit: Tween,
}

impl Glow {
    pub fn new() -> Glow {
        Glow { y: Tween::new(0.0), lit: Tween::new(0.0) }
    }

    /// Where it belongs now: at `y`, or nowhere.
    pub fn to(&mut self, y: Option<f32>, by_key: bool) {
        let on = y.is_some();
        if let Some(y) = y {
            // From nowhere it does not come flying in.
            if by_key || self.lit.value() <= 0.01 {
                self.y.set(y);
            } else if self.y.target() != y {
                self.y.to(y, 130, Curve::Out);
            }
        }
        let k = if on { 1.0 } else { 0.0 };
        if by_key {
            self.lit.set(k);
        } else if self.lit.target() != k {
            self.lit.to(k, if on { 70 } else { 110 }, Curve::Out);
        }
    }

    /// Where it is, and how bright, 0 to 1.
    pub fn seen(&self) -> (f32, f32) {
        (self.y.value(), self.lit.value())
    }

    pub fn moving(&self) -> bool {
        !self.y.done() || !self.lit.done()
    }
}

/// What a title that is running does next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Run {
    /// Stands for so many more seconds.
    Waits(f64),
    Moves,
    /// It has been shown to its end and is back.
    Over,
}

/// A title `over` DIPs longer than its room, `t` seconds after it came up: how far it has run, and what it does next. It
/// stands, runs to its end at reading speed, stands and comes back, once: nothing goes on moving in the corner of the eye.
pub fn run(over: f32, t: f64) -> (f32, Run) {
    const STANDS: f64 = 1.2;
    const BACK: f64 = 0.6;
    let soft = |k: f64| k * k * (3.0 - 2.0 * k);
    let going = over as f64 / 45.0 + 0.4;
    if over <= 0.0 || t >= STANDS * 2.0 + going + BACK {
        (0.0, Run::Over)
    } else if t < STANDS {
        (0.0, Run::Waits(STANDS - t))
    } else if t < STANDS + going {
        ((over as f64 * soft((t - STANDS) / going)) as f32, Run::Moves)
    } else if t < STANDS * 2.0 + going {
        (over, Run::Waits(STANDS * 2.0 + going - t))
    } else {
        ((over as f64 * (1.0 - soft((t - STANDS * 2.0 - going) / BACK))) as f32, Run::Moves)
    }
}

thread_local! {
    static WANT: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    static MAIN: RefCell<isize> = const { RefCell::new(0) };
}

/// The window that is told of frames (Hull's main window).
pub fn init(main: HWND) {
    MAIN.with(|m| *m.borrow_mut() = main.0 as isize);
}

/// The thread that waits for the screen: sent a window, it posts `WM_HULL_FRAME` to it at the next refresh.
fn pacer() -> &'static Sender<isize> {
    static PACER: OnceLock<Sender<isize>> = OnceLock::new();
    PACER.get_or_init(|| {
        let (tx, rx) = channel::<isize>();
        let _ = std::thread::Builder::new().name("hull-frames".into()).spawn(move || {
            while let Ok(main) = rx.recv() {
                let asked = Instant::now();
                let ok = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok();
                // It can return at once (no screen to wait for): never a busy loop.
                if !ok || asked.elapsed() < Duration::from_millis(1) {
                    std::thread::sleep(Duration::from_millis(4));
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(main as *mut _)), super::WM_HULL_FRAME, WPARAM(0), LPARAM(0));
                }
            }
        });
        tx
    })
}

/// Asks for `hwnd` to be drawn again on the next frame.
pub fn frame(hwnd: HWND) {
    // Nothing is seen while the screen is off: the last picture stands until it comes back.
    if super::idle::screen_off() {
        return;
    }
    let first = WANT.with(|w| {
        let mut w = w.borrow_mut();
        let was_empty = w.is_empty();
        w.insert(hwnd.0 as isize);
        was_empty
    });
    if first {
        let _ = pacer().send(MAIN.with(|m| *m.borrow()));
    }
}

/// The next frame: every window that asked draws again.
pub fn tick() {
    let want: Vec<isize> = WANT.with(|w| w.borrow_mut().drain().collect());
    for h in want {
        super::gdi::invalidate(HWND(h as *mut _));
    }
}

/// A pop-up's presence: 0 closed, 1 open, with the close running to the end before the window is hidden.
#[derive(Clone, Copy, Debug)]
pub struct Presence {
    pub open: bool,
    pub t: Tween,
}

impl Presence {
    pub fn new() -> Presence {
        Presence { open: false, t: Tween::new(0.0) }
    }

    pub fn show(&mut self, animate: bool) {
        self.open = true;
        if animate {
            self.t.to(1.0, 200, Curve::Out);
        } else {
            self.t.set(1.0);
        }
    }

    pub fn hide(&mut self, animate: bool) {
        self.open = false;
        if animate {
            self.t.to(0.0, 130, Curve::Out);
        } else {
            self.t.set(0.0);
        }
    }

    /// Whether the window can be hidden now (closed and done moving).
    pub fn gone(&self) -> bool {
        !self.open && self.t.done()
    }

    pub fn moving(&self) -> bool {
        !self.t.done()
    }
}

impl Default for Presence {
    fn default() -> Self {
        Presence::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_title_runs_once_and_comes_back() {
        assert_eq!(run(0.0, 0.0), (0.0, Run::Over), "it fits");
        assert_eq!(run(90.0, 0.0), (0.0, Run::Waits(1.2)));
        assert_eq!(run(90.0, 1.2 + 2.4 + 0.1).0, 90.0, "its end stands too");
        assert_eq!(run(90.0, 60.0), (0.0, Run::Over));
        let (mut last, mut t) = (0.0f32, 0.0);
        while t < 6.0 {
            let (x, _) = run(90.0, t);
            assert!((0.0..=90.0).contains(&x) && (x - last).abs() < 7.0, "no jump at {t}: {last} to {x}");
            (last, t) = (x, t + 0.008);
        }
    }

    #[test]
    fn the_light_glides_only_between_things() {
        let mut g = Glow::new();
        g.to(Some(40.0), false);
        assert_eq!(g.seen().0, 40.0, "it comes up in its place");
        g.to(Some(80.0), true);
        assert_eq!(g.seen(), (80.0, 1.0), "a key: at once");
        g.to(None, false);
        assert_eq!(g.y.target(), 80.0, "it goes out where it is");
    }

    #[test]
    fn curve_ends() {
        for c in [Curve::Out, Curve::InOut, Curve::Drawer, Curve::Flight, Curve::Linear] {
            assert!((c.ease(0.0)).abs() < 1e-6);
            assert!((c.ease(1.0) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn ease_out_is_fast_first() {
        // Strong ease-out: well past half way at a quarter of the time.
        assert!(Curve::Out.ease(0.25) > 0.6);
        // Ease-in-out: slow start; this curve is slightly ahead at half time (0.596, as CSS computes it).
        assert!(Curve::InOut.ease(0.2) < 0.1);
        assert!((Curve::InOut.ease(0.5) - 0.596).abs() < 0.01);
    }

    #[test]
    fn a_flight_has_no_large_step() {
        // The most of the way one frame carries, of a motion `ms` long on a screen that shows `hz` frames a second.
        let most = |c: Curve, ms: f64, hz: f64| {
            let n = (ms / 1000.0 * hz).ceil() as usize;
            (0..n).map(|i| c.ease((i + 1) as f64 * 1000.0 / hz / ms) - c.ease(i as f64 * 1000.0 / hz / ms)).fold(0.0, f64::max)
        };
        assert!(most(Curve::Flight, FLIES_OUT as f64, 60.0) < 0.13, "{}", most(Curve::Flight, FLIES_OUT as f64, 60.0));
        assert!(most(Curve::Flight, FLIES_BACK as f64, 60.0) < 0.17, "{}", most(Curve::Flight, FLIES_BACK as f64, 60.0));
        // What it replaced there: more than a quarter in one frame.
        assert!(most(Curve::Out, 260.0, 60.0) > 0.25);
        // It is fast first all the same, and has all but landed well before its end.
        assert!(Curve::Flight.ease(0.25) > 0.4 && Curve::Flight.ease(0.7) > 0.95);
    }

    #[test]
    fn the_next_refresh_is_found_from_one_before_or_after() {
        // 10 000 counts a second, a refresh every 160 (62.5 a second).
        let s = |n: i64| n as f64 / 10_000.0;
        assert_eq!(until(1_000, 160, 900, 10_000), Some((s(100), s(160))), "the one named is the next");
        assert_eq!(until(1_000, 160, 1_000, 10_000), Some((0.0, s(160))));
        assert_eq!(until(1_000, 160, 1_010, 10_000), Some((s(150), s(160))), "the one named has been");
        assert_eq!(until(1_000, 160, 1_500, 10_000), Some((s(140), s(160))), "long ago");
        assert_eq!(until(1_000, 160, 500, 10_000), Some((s(20), s(160))), "far ahead");
        assert_eq!(until(1_000, 0, 900, 10_000), None);
        assert_eq!(until(1_000, 5, 900, 10_000), None, "no screen is that fast");
        assert_eq!(until(1_000, 160, 900, 0), None);
    }

    #[test]
    fn a_motion_set_ahead_is_that_far_at_once() {
        if reduced() {
            return;
        }
        FROZEN.set(Some(10.0));
        let mut t = Tween::new(0.0);
        t.to(1.0, 320, Curve::Flight);
        assert_eq!(t.value(), 0.0);
        t.ahead(0.016);
        assert!((t.value() as f64 - Curve::Flight.ease(0.05)).abs() < 1e-6 && !t.done());
        FROZEN.set(Some(10.0 + 0.304));
        assert!(t.done() && t.value() == 1.0, "and it ends that much sooner");
        FROZEN.set(None);
    }

    #[test]
    fn a_motion_does_not_end_inside_a_frame() {
        let mut t = Tween::new(0.0);
        t.to(1.0, 30, Curve::Linear);
        freeze();
        let (was, v) = (t.done(), t.value());
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert_eq!((t.done(), t.value()), (was, v));
        thaw();
        assert!(t.done());
    }

    #[test]
    fn a_spring_starts_as_it_was_and_settles_without_going_past() {
        for (d, v) in [(100.0, 0.0), (100.0, 900.0), (-40.0, -300.0), (100.0, -400.0), (100.0, -90_000.0)] {
            let s = Spring::new(d, v, 0.2);
            assert!((s.at(0.0).0 - d).abs() < 1e-9 && (s.at(0.0).1 - s.v).abs() < 1e-9);
            assert!((0..=200).all(|i| s.at(i as f64 / 1000.0).0 * d >= 0.0), "{d} {v} went past");
            let most = d.abs() + v.abs() * 0.2;
            assert!(s.at(0.2).0.abs() < most * 0.003, "{d} {v}: {} left", s.at(0.2).0);
        }
    }

    #[test]
    fn turning_back_half_way_keeps_the_speed() {
        // As a panel that is closed while it still opens: no jump, and no jerk either.
        let mut t = Tween { from: 0.0, to: 1.0, start: 0.0, dur: 0.2, curve: Curve::Out, spring: None };
        FROZEN.set(Some(0.05));
        let (at, v) = (t.value(), t.speed());
        assert!(v > 1.0);
        t.go(0.0, 130, Curve::Out, v);
        if reduced() {
            return FROZEN.set(None);
        }
        assert!((t.value() - at).abs() < 1e-5 && (t.speed() - v).abs() < 1e-3);
        FROZEN.set(Some(0.0501));
        assert!(t.value() > at, "it goes on a moment before it turns");
        FROZEN.set(Some(0.05 + 0.13));
        assert!(t.done() && t.value() == 0.0);
        FROZEN.set(None);
    }

    #[test]
    fn tween_jumps_when_set() {
        let mut t = Tween::new(0.0);
        t.set(1.0);
        assert_eq!(t.value(), 1.0);
        assert!(t.done());
    }
}
