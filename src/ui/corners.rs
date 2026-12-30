//! Screen corners: the pointer pushed into a corner of a screen does what the settings say for that corner (Task View at
//! the top left, as it comes; anything a swipe of the trackpad can do).
//!
//! It does it at once, with no wait: only the very corner counts, two pixels of it, and only a corner the pointer can go no
//! farther from (not one that another screen lies beside, where it only passes). Once it has done it, the pointer has to
//! leave the corner before the corner does anything again. A corner is quiet while a mouse button is held (something is
//! being dragged there), and on a screen a full-screen app covers.
//!
//! An unseen window lies in each corner that does something, over every other window. The bars lie in corners too and may
//! come to lie over it, so they tell of the pointer as well.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::gdi;

/// How much of a corner counts, in pixels each way.
const SIZE: i32 = 2;
/// How far from it the pointer has to go before it counts again.
const AWAY: i32 = 12;
const TIMER_LEFT: usize = 1;

thread_local! {
    /// Only the Hull that is the shell has corners: not one that takes pictures of itself.
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The corner windows, made as needed and kept.
    static WINDOWS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
    /// The corners that do something now: where, and which of the settings' corners.
    static LIVE: RefCell<Vec<(RECT, usize)>> = const { RefCell::new(Vec::new()) };
    /// The corner the pointer is in and has not left since it did something.
    static SPENT: Cell<Option<RECT>> = const { Cell::new(None) };
    /// The screen a full-screen app covers: no corners there.
    static FULL: Cell<Option<RECT>> = const { Cell::new(None) };
}

pub fn start(on: bool) {
    ON.with(|o| o.set(on));
    place();
}

/// A full-screen app came to the front of a screen (or went).
pub fn set_fullscreen(on: Option<RECT>) {
    FULL.with(|f| f.set(on));
}

/// The corner of screen `s`, `d` pixels each way. Pure.
fn spot(s: RECT, right: bool, bottom: bool, d: i32) -> RECT {
    let (left, top) = (if right { s.right - d } else { s.left }, if bottom { s.bottom - d } else { s.top });
    RECT { left, top, right: left + d, bottom: top + d }
}

/// Whether the pointer can go no farther from that corner of `s`: no screen of `all` lies beside it, above or below it.
/// Pure.
fn closed(s: RECT, right: bool, bottom: bool, all: &[RECT]) -> bool {
    let (x, y) = (if right { s.right - 1 } else { s.left }, if bottom { s.bottom - 1 } else { s.top });
    let (dx, dy) = (if right { 1 } else { -1 }, if bottom { 1 } else { -1 });
    let on = |x: i32, y: i32| all.iter().any(|m| x >= m.left && x < m.right && y >= m.top && y < m.bottom);
    !on(x + dx, y) && !on(x, y + dy)
}

/// Whether `pt` is in `r`, or within `by` pixels of it. Pure.
fn near(r: RECT, pt: POINT, by: i32) -> bool {
    pt.x >= r.left - by && pt.x < r.right + by && pt.y >= r.top - by && pt.y < r.bottom + by
}

fn same(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// The corners of `screens` that do something by `does` (what each of the settings' corners does), none on `full`: where,
/// and which corner. Pure.
fn wanted(screens: &[RECT], does: &[String], full: Option<RECT>) -> Vec<(RECT, usize)> {
    let mut out = Vec::new();
    for s in screens.iter().filter(|s| !full.is_some_and(|f| same(&f, s))) {
        for (i, k) in super::config::SCREEN_CORNERS.iter().enumerate() {
            if does.get(i).is_some_and(|d| d != "none") && closed(*s, k.right, k.bottom, screens) {
                out.push((spot(*s, k.right, k.bottom, SIZE), i));
            }
        }
    }
    out
}

fn window() -> HWND {
    let class = gdi::register_class("HullCorner", Some(proc_));
    let h = super::draw::layered_popup(class, WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW);
    // Nearly clear: unseen, but the pointer still finds it.
    unsafe {
        let _ = SetLayeredWindowAttributes(h, windows::Win32::Foundation::COLORREF(0), 1, LWA_ALPHA);
    }
    h
}

/// Puts a window in each corner that does something, over everything else: when the settings or the screens changed, and
/// when something came to lie over them.
pub fn place() {
    if !ON.with(|o| o.get()) {
        return;
    }
    let c = super::config::get();
    let want = wanted(&gdi::monitors(), &c.screen_corners, FULL.with(|f| f.get()));
    WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        while w.len() < want.len() {
            w.push(window());
        }
        for (i, h) in w.iter().enumerate() {
            unsafe {
                match want.get(i) {
                    Some((r, _)) => {
                        let _ = SetWindowPos(*h, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW);
                    }
                    None => {
                        let _ = ShowWindow(*h, SW_HIDE);
                    }
                }
            }
        }
    });
    LIVE.with(|l| *l.borrow_mut() = want);
}

fn pointer() -> POINT {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

/// The pointer moved over a corner window, or over a bar that may lie over one.
pub fn moved() {
    let pt = pointer();
    let Some((at, which)) = LIVE.with(|l| l.borrow().iter().find(|(r, _)| near(*r, pt, 0)).copied()) else { return };
    if SPENT.with(|s| s.get()).is_some() {
        return;
    }
    // Not again before the pointer has left.
    SPENT.with(|s| s.set(Some(at)));
    if let Some(h) = WINDOWS.with(|w| w.borrow().first().copied()) {
        unsafe {
            let _ = SetTimer(Some(h), TIMER_LEFT, 60, None);
        }
    }
    // Something is being dragged into the corner: that is not asking for it.
    let held = [0x01, 0x02, 0x04].into_iter().any(|k| unsafe { GetAsyncKeyState(k) } < 0);
    let id = super::config::get().screen_corners[which].clone();
    crate::log!("corner: {}: {id}{}", super::config::SCREEN_CORNERS[which].toml, if held { " (a button is held: nothing)" } else { "" });
    if held {
        return;
    }
    // Not from in the middle of whatever told of the pointer.
    super::ui_call(move || {
        super::overview::by_hand();
        super::commands::run(&id);
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            moved();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_LEFT => {
            if SPENT.with(|s| s.get()).is_none_or(|at| !near(at, pointer(), AWAY)) {
                SPENT.with(|s| s.set(None));
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_LEFT);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
    const BESIDE: RECT = RECT { left: 1920, top: 0, right: 3840, bottom: 1080 };

    #[test]
    fn a_corner_is_the_last_pixels_of_its_screen() {
        assert_eq!(spot(MAIN, false, false, 2), RECT { left: 0, top: 0, right: 2, bottom: 2 });
        assert_eq!(spot(MAIN, true, true, 2), RECT { left: 1918, top: 1078, right: 1920, bottom: 1080 });
        assert_eq!(spot(BESIDE, false, true, 2), RECT { left: 1920, top: 1078, right: 1922, bottom: 1080 });
        // The pointer stops on the last pixel, which is in it.
        assert!(near(spot(MAIN, true, true, 2), POINT { x: 1919, y: 1079 }, 0));
        assert!(!near(spot(MAIN, true, true, 2), POINT { x: 1917, y: 1079 }, 0));
        assert!(near(spot(MAIN, true, true, 2), POINT { x: 1910, y: 1070 }, 12) && !near(spot(MAIN, true, true, 2), POINT { x: 1900, y: 1079 }, 12));
    }

    #[test]
    fn a_corner_the_pointer_passes_through_is_none() {
        let both = [MAIN, BESIDE];
        assert!(closed(MAIN, false, false, &both) && closed(MAIN, false, true, &both));
        assert!(!closed(MAIN, true, false, &both) && !closed(MAIN, true, true, &both), "the other screen is beside it");
        assert!(!closed(BESIDE, false, false, &both) && closed(BESIDE, true, false, &both));
        // A screen above, set to the right: its right bottom corner is one, its left bottom corner and the corner under it
        // are not.
        let above = RECT { left: 960, top: -1080, right: 2880, bottom: 0 };
        assert!(closed(above, true, true, &[MAIN, above]) && !closed(above, false, true, &[MAIN, above]));
        assert!(!closed(MAIN, true, false, &[MAIN, above]));
        assert!(closed(MAIN, false, false, &[MAIN, above]));
    }

    #[test]
    fn only_corners_that_do_something_are_there() {
        let does = |v: [&str; 4]| v.map(String::from).to_vec();
        assert!(wanted(&[MAIN], &does(["none"; 4]), None).is_empty());
        assert_eq!(wanted(&[MAIN], &does(["overview", "none", "none", "none"]), None), vec![(spot(MAIN, false, false, SIZE), 0)]);
        // Each screen has its own, but for the corners between them, and none where a game covers the screen.
        let all = wanted(&[MAIN, BESIDE], &does(["overview", "notifications", "none", "desktop"]), None);
        assert_eq!(all, vec![(spot(MAIN, false, false, SIZE), 0), (spot(BESIDE, true, false, SIZE), 1), (spot(BESIDE, true, true, SIZE), 3)]);
        assert_eq!(wanted(&[MAIN, BESIDE], &does(["overview", "notifications", "none", "desktop"]), Some(BESIDE)), vec![(spot(MAIN, false, false, SIZE), 0)]);
    }
}
