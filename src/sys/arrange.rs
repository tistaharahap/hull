//! Arranging windows from the keyboard: going to the window that lies a given way, trading places with it, making the
//! window in front larger or smaller, and taking it to the screen that way.
//!
//! A window that is joined to no other is placed, not tiled: each of these changes the window in front (and the one it
//! trades places with) and leaves every other window where it is. For joined windows, `ui::tiling` comes first. What decides (which window lies that way, where a window ends up) is pure and
//! tested; the rest asks Windows where the windows are and places them through `snap`.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::snap::{self, Arrow};
use super::tasks;

/// A window is never made smaller than this by a key (pixels).
const LEAST: (i32, i32) = (240, 160);
/// How near a screen's edge a window's side is to count as being at it (pixels).
const NEAR: i32 = 12;

fn mid(r: &RECT) -> (i32, i32) {
    ((r.left + r.right) / 2, (r.top + r.bottom) / 2)
}

/// Which of `all` lies `dir` of `from`: the nearest whose middle is further that way than it is off to the side. Of two as
/// near, the first (the one more in front) is it. None: nothing lies that way. Pure.
pub fn toward(from: RECT, all: &[RECT], dir: Arrow) -> Option<usize> {
    // How far apart two stretches are (0: they overlap).
    let apart = |a: (i32, i32), b: (i32, i32)| (b.0 - a.1).max(a.0 - b.1).max(0);
    let (fx, fy) = mid(&from);
    all.iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let (x, y) = mid(r);
            let rows = apart((from.top, from.bottom), (r.top, r.bottom));
            let columns = apart((from.left, from.right), (r.left, r.right));
            let (along, across, beside) = match dir {
                Arrow::Left => (fx - x, (y - fy).abs(), rows),
                Arrow::Right => (x - fx, (y - fy).abs(), rows),
                Arrow::Up => (fy - y, (x - fx).abs(), columns),
                Arrow::Down => (y - fy, (x - fx).abs(), columns),
            };
            // One that shares no row (or column) with this one is further away than one that does.
            (along > 8 && along * 2 > across).then_some((along + across / 2 + beside * 3, i))
        })
        .min_by_key(|x| x.0)
        .map(|x| x.1)
}

/// A window `now` made wider by `dw` and taller by `dh` (negative: smaller), on a screen whose work area is `work`. Its left
/// and top stay where they are, unless its right (or bottom) is at the screen's edge and the other side is not: then that
/// side stays, so a window on the right half grows to the left. Never larger than the screen, nor off it. Pure.
pub fn resized(now: RECT, work: RECT, dw: i32, dh: i32) -> RECT {
    let side = |a: i32, b: i32, lo: i32, hi: i32, d: i32, least: i32| {
        let room = hi - lo;
        let size = (b - a + d).clamp(least.min(room), room);
        let from_end = b >= hi - NEAR && a > lo + NEAR;
        let start = if from_end { b - size } else { a };
        let start = start.min(hi - size).max(lo);
        (start, start + size)
    };
    let (left, right) = side(now.left, now.right, work.left, work.right, dw, LEAST.0);
    let (top, bottom) = side(now.top, now.bottom, work.top, work.bottom, dh, LEAST.1);
    RECT { left, top, right, bottom }
}

/// Where a window at `now` on a screen with work area `from` goes on one with work area `to`: as far along it as it was
/// along the first, no larger than it. Pure.
pub fn moved(now: RECT, from: RECT, to: RECT) -> RECT {
    let side = |a: i32, b: i32, f: (i32, i32), t: (i32, i32)| {
        let size = (b - a).min(t.1 - t.0);
        let free = (f.1 - f.0 - (b - a)).max(1) as f32;
        let along = ((a - f.0) as f32 / free).clamp(0.0, 1.0);
        let start = t.0 + (along * (t.1 - t.0 - size) as f32).round() as i32;
        (start, start + size)
    };
    let (left, right) = side(now.left, now.right, (from.left, from.right), (to.left, to.right));
    let (top, bottom) = side(now.top, now.bottom, (from.top, from.bottom), (to.top, to.bottom));
    RECT { left, top, right, bottom }
}

/// The windows that can be gone to: every task window that is not minimized, front first, with where each shows.
fn shown() -> Vec<(HWND, RECT)> {
    tasks::list().into_iter().filter(|t| !t.minimized).map(|t| (t.hwnd, snap::visible(t.hwnd))).collect()
}

/// The window that lies `dir` of `hwnd` (None: none does).
pub fn neighbour(hwnd: HWND, dir: Arrow) -> Option<HWND> {
    let all: Vec<(HWND, RECT)> = shown().into_iter().filter(|w| w.0 != hwnd).collect();
    let rects: Vec<RECT> = all.iter().map(|w| w.1).collect();
    toward(snap::visible(hwnd), &rects, dir).map(|i| all[i].0)
}

/// Brings the window that lies `dir` of `hwnd` to the front. With no window in front, the one most in front is it. Returns
/// whether there was one.
pub fn focus(hwnd: HWND, dir: Arrow) -> bool {
    let to = if tasks::is_task(hwnd) { neighbour(hwnd, dir) } else { shown().first().map(|w| w.0) };
    if let Some(h) = to {
        tasks::activate(h);
    }
    to.is_some()
}

/// Where a window is: filling a screen (its work area), or at a place.
#[derive(Clone, Copy)]
pub enum Place {
    Filled(RECT),
    At(RECT),
}

pub fn place_of(h: HWND) -> Place {
    if unsafe { IsZoomed(h).as_bool() } { Place::Filled(snap::work_area(h)) } else { Place::At(snap::visible(h)) }
}

pub fn put(h: HWND, p: Place) {
    match p {
        Place::Filled(work) => {
            snap::move_to(h, mid(&work));
            unsafe {
                if !IsZoomed(h).as_bool() {
                    let _ = ShowWindowAsync(h, SW_SHOWMAXIMIZED);
                }
            }
        }
        Place::At(r) => snap::place(h, r),
    }
}

/// Why Hull cannot move a window (None: it can).
pub fn held_back(hwnd: HWND) -> Option<&'static str> {
    if !tasks::is_task(hwnd) {
        Some("No window is in front")
    } else if tasks::out_of_reach(hwnd) {
        Some("Windows does not let Hull move a window of an administrator's app")
    } else {
        None
    }
}

/// The window in front and the one that lies `dir` of it trade places and sizes; the one in front stays in front. `Ok(false)`:
/// no window lies that way.
pub fn swap(hwnd: HWND, dir: Arrow) -> Result<bool, &'static str> {
    if let Some(why) = held_back(hwnd) {
        return Err(why);
    }
    let Some(other) = neighbour(hwnd, dir) else { return Ok(false) };
    if tasks::out_of_reach(other) {
        return Err("Windows does not let Hull move a window of an administrator's app");
    }
    let (a, b) = (place_of(hwnd), place_of(other));
    put(other, a);
    put(hwnd, b);
    snap::traded(hwnd, other);
    Ok(true)
}

/// Makes the window in front wider by `dw` and taller by `dh` (in pixels at 100%; negative: smaller). One that fills its
/// screen is let out of that first when it is to be smaller.
pub fn resize(hwnd: HWND, dw: i32, dh: i32) -> Result<(), &'static str> {
    if let Some(why) = held_back(hwnd) {
        return Err(why);
    }
    let dpi = crate::ui::gdi::dpi(hwnd);
    let (dw, dh) = (dw * dpi / 96, dh * dpi / 96);
    let work = snap::work_area(hwnd);
    let now = if unsafe { IsZoomed(hwnd).as_bool() } {
        if dw >= 0 && dh >= 0 {
            return Ok(());
        }
        work
    } else {
        snap::visible(hwnd)
    };
    snap::place(hwnd, resized(now, work, dw, dh));
    Ok(())
}

/// Takes the window in front to the screen that lies `dir` of its own, to the same place there. `Ok(false)`: no screen
/// lies that way.
pub fn to_screen(hwnd: HWND, dir: Arrow) -> Result<bool, &'static str> {
    if let Some(why) = held_back(hwnd) {
        return Err(why);
    }
    let here = crate::ui::gdi::monitor_of(hwnd);
    let all: Vec<RECT> = crate::ui::gdi::monitors().into_iter().filter(|m| *m != here).collect();
    let Some(i) = toward(here, &all, dir) else { return Ok(false) };
    let (to, _) = crate::ui::gdi::areas_at(mid(&all[i]).0, mid(&all[i]).1);
    if unsafe { IsZoomed(hwnd).as_bool() } {
        snap::move_to(hwnd, mid(&to));
    } else {
        snap::place(hwnd, moved(snap::visible(hwnd), snap::work_area(hwnd), to));
    }
    Ok(true)
}

/// For `hull probe arrange`: every window that can be gone to, where it shows, and which window lies each way of it.
/// Names of programs only, never titles.
pub fn describe() -> Vec<String> {
    let all = tasks::list().into_iter().filter(|t| !t.minimized).map(|t| (t.exe.as_deref().map(crate::util::file_name).unwrap_or("?").to_string(), snap::visible(t.hwnd))).collect::<Vec<_>>();
    let rects: Vec<RECT> = all.iter().map(|w| w.1).collect();
    all.iter()
        .enumerate()
        .map(|(i, (name, r))| {
            let others: Vec<RECT> = rects.iter().enumerate().filter(|x| x.0 != i).map(|x| *x.1).collect();
            let at = |j: usize| if j >= i { j + 1 } else { j };
            let ways: Vec<String> = [("left", Arrow::Left), ("right", Arrow::Right), ("up", Arrow::Up), ("down", Arrow::Down)]
                .iter()
                .filter_map(|(n, d)| toward(*r, &others, *d).map(|j| format!("{n}: {} {}", at(j) + 1, all[at(j)].0)))
                .collect();
            format!("{:>2} {:<26} {:>5},{:<5} {:>4}x{:<4}  {}", i + 1, name, r.left, r.top, r.right - r.left, r.bottom - r.top, if ways.is_empty() { "nothing lies any way".into() } else { ways.join(", ") })
        })
        .collect()
}

/// Fills the screen with the window in front, or lets it out of that.
pub fn toggle_filled(hwnd: HWND) {
    unsafe {
        let _ = ShowWindowAsync(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_SHOWMAXIMIZED });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn the_nearest_that_way() {
        // A left half, and on the right a quarter above a quarter; a small window over the middle.
        let (left, top, bottom, small) = (r(0, 0, 960, 1040), r(960, 0, 1920, 520), r(960, 520, 1920, 1040), r(700, 300, 1100, 600));
        let all = [top, bottom, small];
        assert_eq!(toward(left, &all, Arrow::Right), Some(2), "the one over the middle is nearest");
        assert_eq!(toward(left, &[top, bottom], Arrow::Right), Some(0), "of two as near, the one more in front");
        assert_eq!(toward(left, &all, Arrow::Left), None);
        assert_eq!(toward(left, &all, Arrow::Up), None, "one off to the side is not above");
        assert_eq!(toward(top, &[left, bottom], Arrow::Down), Some(1));
        assert_eq!(toward(top, &[left, bottom], Arrow::Left), Some(0));
        assert_eq!(toward(bottom, &[left, top], Arrow::Up), Some(1));
        // Two that fill the screen lie no way of each other.
        assert_eq!(toward(r(0, 0, 1920, 1040), &[r(0, 0, 1920, 1040)], Arrow::Right), None);
        // A second screen to the right: what is on it is further than what is here, and still to the right.
        let far = r(1920, 0, 3840, 1040);
        assert_eq!(toward(left, &[far, top], Arrow::Right), Some(1));
        assert_eq!(toward(top, &[far], Arrow::Right), Some(0));
    }

    #[test]
    fn a_window_grows_from_the_side_that_is_free() {
        let work = r(0, 0, 1920, 1040);
        // In the middle: the left and top stay.
        assert_eq!(resized(r(400, 200, 1200, 800), work, 100, 0), r(400, 200, 1300, 800));
        assert_eq!(resized(r(400, 200, 1200, 800), work, 0, -100), r(400, 200, 1200, 700));
        // The right half: its right stays at the edge.
        assert_eq!(resized(r(960, 0, 1920, 1040), work, 100, 0), r(860, 0, 1920, 1040));
        assert_eq!(resized(r(960, 0, 1920, 1040), work, -100, 0), r(1060, 0, 1920, 1040));
        // The left half grows to the right, and a window that is as tall as the screen stays so.
        assert_eq!(resized(r(0, 0, 960, 1040), work, 100, 100), r(0, 0, 1060, 1040));
        // Never smaller than can be used, larger than the screen, or off it.
        assert_eq!(resized(r(400, 200, 700, 400), work, -300, -300), r(400, 200, 400 + LEAST.0, 200 + LEAST.1));
        assert_eq!(resized(r(100, 0, 1900, 1040), work, 300, 0), r(0, 0, 1920, 1040));
        assert_eq!(resized(r(1000, 200, 1800, 800), work, 300, 0), r(820, 200, 1920, 800));
    }

    #[test]
    fn a_window_is_as_far_along_the_other_screen() {
        let (from, to) = (r(0, 0, 1920, 1040), r(1920, 0, 3200, 984));
        // At the left edge here, at the left edge there.
        assert_eq!(moved(r(0, 0, 960, 1040), from, to), r(1920, 0, 2880, 984));
        // At the right edge here, at the right edge there.
        assert_eq!(moved(r(960, 100, 1920, 700), from, to).right, 3200);
        // Wider than the other screen: as wide as it.
        assert_eq!(moved(r(100, 100, 1700, 500), from, to), r(1920, 91, 3200, 491));
    }
}
