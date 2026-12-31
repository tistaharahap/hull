//! Snap layouts: placing the foreground window in a zone of its monitor's work area.
//!
//! Windows 10/11 windows have an invisible resize border around their visible frame. `SetWindowPos` places the outer rectangle,
//! so the difference between `GetWindowRect` and `DWMWA_EXTENDED_FRAME_BOUNDS` is added back, or snapped windows would show gaps.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;

/// A zone as fractions of the work area: (left, top, width, height), each 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone(pub f32, pub f32, pub f32, pub f32);

pub struct Layout {
    /// For whoever reads the list below.
    #[allow(dead_code)]
    pub name: &'static str,
    pub zones: &'static [Zone],
}

/// The layouts the picker offers (Windows 11's six, for a landscape screen).
pub const LAYOUTS: &[Layout] = &[
    Layout { name: "Halves", zones: &[Zone(0.0, 0.0, 0.5, 1.0), Zone(0.5, 0.0, 0.5, 1.0)] },
    Layout { name: "Two thirds, one third", zones: &[Zone(0.0, 0.0, 0.667, 1.0), Zone(0.667, 0.0, 0.333, 1.0)] },
    Layout { name: "Thirds", zones: &[Zone(0.0, 0.0, 0.333, 1.0), Zone(0.333, 0.0, 0.334, 1.0), Zone(0.667, 0.0, 0.333, 1.0)] },
    Layout { name: "Half and two quarters", zones: &[Zone(0.0, 0.0, 0.5, 1.0), Zone(0.5, 0.0, 0.5, 0.5), Zone(0.5, 0.5, 0.5, 0.5)] },
    Layout {
        name: "Quarters",
        zones: &[Zone(0.0, 0.0, 0.5, 0.5), Zone(0.5, 0.0, 0.5, 0.5), Zone(0.0, 0.5, 0.5, 0.5), Zone(0.5, 0.5, 0.5, 0.5)],
    },
    Layout { name: "Wide middle", zones: &[Zone(0.0, 0.0, 0.25, 1.0), Zone(0.25, 0.0, 0.5, 1.0), Zone(0.75, 0.0, 0.25, 1.0)] },
];

/// The rectangle of `zone` inside `work`. Pure.
pub fn zone_rect(work: RECT, zone: Zone) -> RECT {
    let w = (work.right - work.left) as f32;
    let h = (work.bottom - work.top) as f32;
    let left = work.left + (zone.0 * w).round() as i32;
    let top = work.top + (zone.1 * h).round() as i32;
    let right = if zone.0 + zone.2 >= 0.999 { work.right } else { work.left + ((zone.0 + zone.2) * w).round() as i32 };
    let bottom = if zone.1 + zone.3 >= 0.999 { work.bottom } else { work.top + ((zone.1 + zone.3) * h).round() as i32 };
    RECT { left, top, right, bottom }
}

/// The outer rectangle that makes the visible frame fill `target`, given the window's outer and visible rectangles. Pure.
pub fn outer_for(target: RECT, outer: RECT, visible: RECT) -> RECT {
    RECT {
        left: target.left - (visible.left - outer.left),
        top: target.top - (visible.top - outer.top),
        right: target.right + (outer.right - visible.right),
        bottom: target.bottom + (outer.bottom - visible.bottom),
    }
}

pub fn work_area(hwnd: HWND) -> RECT {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        mi.rcWork
    }
}

/// `r` with the gap taken off: all of it at a side that is at the edge of `work`, half of it at a side that meets another
/// zone, so that windows are as far from each other as from the screen's edge. Pure.
pub fn with_gap(r: RECT, work: RECT, gap: i32) -> RECT {
    let (near, far) = (gap / 2, gap - gap / 2);
    let g = RECT {
        left: r.left + if r.left <= work.left { gap } else { far },
        top: r.top + if r.top <= work.top { gap } else { far },
        right: r.right - if r.right >= work.right { gap } else { near },
        bottom: r.bottom - if r.bottom >= work.bottom { gap } else { near },
    };
    // A gap that leaves next to nothing of the zone is not taken off.
    if g.right - g.left < 40 || g.bottom - g.top < 40 { r } else { g }
}

/// The gap around snapped windows, in pixels at 100% (0: none).
static GAP: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
/// The windows Hull snapped: which zone, and where that put them. One that was moved since is no longer snapped.
static SNAPPED: std::sync::Mutex<Vec<(isize, Zone, RECT)>> = std::sync::Mutex::new(Vec::new());

/// Sets the gap around snapped windows (pixels at 100%). The windows that are still where Hull snapped them are placed
/// again at once.
pub fn set_gap(gap: i32) {
    if GAP.swap(gap, std::sync::atomic::Ordering::Relaxed) == gap {
        return;
    }
    let all: Vec<(isize, Zone, RECT)> = SNAPPED.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
    for (h, zone, was) in all {
        let h = HWND(h as *mut _);
        if unsafe { IsWindow(Some(h)).as_bool() && !IsIconic(h).as_bool() && !IsZoomed(h).as_bool() } && near(visible(h), was) {
            snap(h, zone);
        }
    }
}

/// The gap around a window on the screen it is on, in pixels.
pub fn gap_of(hwnd: HWND) -> i32 {
    GAP.load(std::sync::atomic::Ordering::Relaxed) * crate::ui::gdi::dpi(hwnd) / 96
}

/// A window is no longer where it was snapped (it was joined to another: `ui::tiling` places it).
pub fn forget(hwnd: HWND) {
    if let Ok(mut s) = SNAPPED.lock() {
        s.retain(|x| x.0 != hwnd.0 as isize);
    }
}

/// Two windows traded places (`arrange::swap`): what is known of where each was snapped goes with the place.
pub fn traded(a: HWND, b: HWND) {
    if let Ok(mut s) = SNAPPED.lock() {
        for x in s.iter_mut() {
            x.0 = if x.0 == a.0 as isize {
                b.0 as isize
            } else if x.0 == b.0 as isize {
                a.0 as isize
            } else {
                x.0
            };
        }
    }
}

fn near(a: RECT, b: RECT) -> bool {
    [(a.left, b.left), (a.top, b.top), (a.right, b.right), (a.bottom, b.bottom)].iter().all(|(x, y)| (x - y).abs() <= 2)
}

/// Where a window shows: its frame without the invisible border around it.
pub fn visible(hwnd: HWND) -> RECT {
    let mut outer = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut outer);
        let mut visible = outer;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut visible as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32);
        visible
    }
}

/// Makes a window show at `target`. One that fills its screen or is minimized is restored first (such a window ignores its
/// position).
pub fn place(hwnd: HWND, target: RECT) {
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let mut outer = RECT::default();
        let _ = GetWindowRect(hwnd, &mut outer);
        let r = outer_for(target, outer, visible(hwnd));
        let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
}

/// The same without waiting for its program: while a drag goes on, for the windows that come along.
pub fn place_soon(hwnd: HWND, target: RECT) {
    unsafe {
        let mut outer = RECT::default();
        let _ = GetWindowRect(hwnd, &mut outer);
        let r = outer_for(target, outer, visible(hwnd));
        let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

/// Places `hwnd` in `zone` of its monitor, with the gap around it when there is one.
pub fn snap(hwnd: HWND, zone: Zone) {
    let work = work_area(hwnd);
    let gap = gap_of(hwnd);
    let target = with_gap(zone_rect(work, zone), work, gap);
    place(hwnd, target);
    if let Ok(mut s) = SNAPPED.lock() {
        s.retain(|x| x.0 != hwnd.0 as isize && unsafe { IsWindow(Some(HWND(x.0 as *mut _))).as_bool() });
        s.push((hwnd.0 as isize, zone, target));
    }
}

/// Where a window dropped at a screen edge goes (drag-to-edge snapping, which Explorer does and Hull must do in Shell mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
}

/// The edge the pointer is at, `margin` pixels in from the monitor's edges. Pure. Corners count as the side edge.
pub fn edge_at(x: i32, y: i32, monitor: RECT, margin: i32) -> Option<Edge> {
    if x <= monitor.left + margin {
        Some(Edge::Left)
    } else if x >= monitor.right - 1 - margin {
        Some(Edge::Right)
    } else if y <= monitor.top + margin {
        Some(Edge::Top)
    } else {
        None
    }
}

/// Counts the windows Hull snapped at an edge (the self-test reads it).
pub static EDGE_SNAPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A window was dropped after a move: snap it when the pointer is at an edge of its monitor.
pub fn on_move_end(hwnd: HWND, x: i32, y: i32) -> Option<Edge> {
    let mon = unsafe {
        let m = windows::Win32::Graphics::Gdi::MonitorFromPoint(windows::Win32::Foundation::POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut mi);
        mi.rcMonitor
    };
    let edge = edge_at(x, y, mon, 2)?;
    match edge {
        Edge::Left => snap(hwnd, Zone(0.0, 0.0, 0.5, 1.0)),
        Edge::Right => snap(hwnd, Zone(0.5, 0.0, 0.5, 1.0)),
        Edge::Top => unsafe {
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        },
    }
    EDGE_SNAPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Some(edge)
}

/// Win+arrow: the next place for a window, as Windows does it for halves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

pub fn arrow(hwnd: HWND, dir: Arrow) {
    unsafe {
        match dir {
            Arrow::Left => snap(hwnd, Zone(0.0, 0.0, 0.5, 1.0)),
            Arrow::Right => snap(hwnd, Zone(0.5, 0.0, 0.5, 1.0)),
            Arrow::Up => {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
            Arrow::Down => {
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
            }
        }
    }
}

/// Where a window of this size goes when it is let go of at `pt`, held by the middle of its top: whole on the screen. Pure.
pub fn dropped(size: (i32, i32), pt: (i32, i32), work: RECT) -> RECT {
    let (w, h) = (size.0.min(work.right - work.left), size.1.min(work.bottom - work.top));
    let x = (pt.0 - w / 2).clamp(work.left, work.right - w);
    let y = (pt.1 - 14).clamp(work.top, work.bottom - h);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Moves a window to a point of any screen. One that fills its screen fills the other; a minimized one comes back there.
pub fn move_to(hwnd: HWND, pt: (i32, i32)) {
    let (work, screen) = crate::ui::gdi::areas_at(pt.0, pt.1);
    unsafe {
        let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(hwnd, &mut p).is_err() {
            return;
        }
        let filled = IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() && p.flags.contains(WPF_RESTORETOMAXIMIZED);
        let here = crate::ui::gdi::monitor_of(hwnd);
        if filled && !IsIconic(hwnd).as_bool() && here == screen {
            return;
        }
        let n = p.rcNormalPosition;
        let r = dropped((n.right - n.left, n.bottom - n.top), pt, work);
        // Kept from the corner of the work area. Asynchronous: a program that hangs does not hold Hull up.
        let (dx, dy) = (work.left - screen.left, work.top - screen.top);
        p.rcNormalPosition = RECT { left: r.left - dx, top: r.top - dy, right: r.right - dx, bottom: r.bottom - dy };
        p.flags = WPF_ASYNCWINDOWPLACEMENT;
        p.showCmd = SW_SHOWNORMAL.0 as u32;
        let _ = SetWindowPlacement(hwnd, &p);
        if filled {
            let _ = ShowWindowAsync(hwnd, SW_SHOWMAXIMIZED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_window_is_whole_on_its_screen() {
        let work = RECT { left: 1920, top: 0, right: 3840, bottom: 1040 };
        assert_eq!(dropped((800, 600), (2500, 300), work), RECT { left: 2100, top: 286, right: 2900, bottom: 886 });
        assert_eq!(dropped((800, 600), (1930, 1030), work), RECT { left: 1920, top: 440, right: 2720, bottom: 1040 });
        assert_eq!(dropped((5000, 600), (2500, 300), work).right, 3840, "no larger than the screen");
    }

    #[test]
    fn edges() {
        let m = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert_eq!(edge_at(0, 500, m, 2), Some(Edge::Left));
        assert_eq!(edge_at(1919, 500, m, 2), Some(Edge::Right));
        assert_eq!(edge_at(900, 1, m, 2), Some(Edge::Top));
        assert_eq!(edge_at(900, 500, m, 2), None);
        assert_eq!(edge_at(1, 0, m, 2), Some(Edge::Left));
        // A second monitor to the right.
        let m2 = RECT { left: 1920, top: 0, right: 3840, bottom: 1080 };
        assert_eq!(edge_at(1920, 500, m2, 2), Some(Edge::Left));
        assert_eq!(edge_at(2500, 500, m2, 2), None);
    }

    #[test]
    fn zones_fill_the_work_area() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        assert_eq!(zone_rect(work, Zone(0.0, 0.0, 0.5, 1.0)), RECT { left: 0, top: 0, right: 960, bottom: 1032 });
        assert_eq!(zone_rect(work, Zone(0.5, 0.5, 0.5, 0.5)), RECT { left: 960, top: 516, right: 1920, bottom: 1032 });
        // Thirds meet exactly and the last one reaches the edge.
        let a = zone_rect(work, LAYOUTS[2].zones[0]);
        let b = zone_rect(work, LAYOUTS[2].zones[1]);
        let c = zone_rect(work, LAYOUTS[2].zones[2]);
        assert_eq!(a.right, b.left);
        assert_eq!(b.right, c.left);
        assert_eq!(c.right, 1920);
    }

    #[test]
    fn a_gap_is_as_wide_between_windows_as_at_the_edge() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let left = with_gap(zone_rect(work, Zone(0.0, 0.0, 0.5, 1.0)), work, 10);
        let right = with_gap(zone_rect(work, Zone(0.5, 0.0, 0.5, 1.0)), work, 10);
        assert_eq!(left, RECT { left: 10, top: 10, right: 955, bottom: 1030 });
        assert_eq!(right, RECT { left: 965, top: 10, right: 1910, bottom: 1030 });
        assert_eq!(right.left - left.right, 10);
        // An odd one too.
        let (a, b) = (with_gap(zone_rect(work, Zone(0.0, 0.0, 0.5, 0.5)), work, 7), with_gap(zone_rect(work, Zone(0.0, 0.5, 0.5, 0.5)), work, 7));
        assert_eq!((a.top, b.top - a.bottom, work.bottom - b.bottom), (7, 7, 7));
        // None: the zone as it is.
        assert_eq!(with_gap(zone_rect(work, Zone(0.5, 0.0, 0.5, 1.0)), work, 0), RECT { left: 960, top: 0, right: 1920, bottom: 1040 });
    }

    #[test]
    fn invisible_border_is_added_back() {
        let outer = RECT { left: 100, top: 100, right: 916, bottom: 708 };
        let visible = RECT { left: 107, top: 100, right: 909, bottom: 701 };
        let target = RECT { left: 0, top: 0, right: 960, bottom: 1032 };
        assert_eq!(outer_for(target, outer, visible), RECT { left: -7, top: 0, right: 967, bottom: 1039 });
    }
}
