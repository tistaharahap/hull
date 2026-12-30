//! Virtual desktops: how many there are and which one is shown (read from Explorer's registry key), moving between
//! them (the same Ctrl+Win+Left/Right Windows answers; Hull's keyboard layer lets injected keys through), and taking a
//! window along to another one.
//!
//! The documented interface (`IVirtualDesktopManager`) only says which desktop a window is on; the count and the current one
//! are kept by Explorer under `HKCU\...\Explorer\VirtualDesktops` as GUID lists, which every Windows 10 and 11 build writes.
//! Without Explorer (Shell mode) there are no virtual desktops: the switcher then shows one.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
use windows::core::w;

const KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops");

fn binary(name: windows::core::PCWSTR) -> Vec<u8> {
    let mut len: u32 = 0;
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_BINARY, None, None, Some(&mut len)).is_err() || len == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; len as usize];
        if RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).is_err() {
            return Vec::new();
        }
        buf.truncate(len as usize);
        buf
    }
}

/// Where Windows keeps the desktops, in the user's registry: it says when that changes.
pub const WHERE: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";

/// (count, current index). At least one desktop.
pub fn read() -> (usize, usize) {
    if let Some(d) = crate::ui::film::desks() {
        return d;
    }
    let ids = binary(w!("VirtualDesktopIDs"));
    let cur = binary(w!("CurrentVirtualDesktop"));
    position(&ids, &cur)
}

/// Where `cur` (16 bytes) is in `ids` (16 bytes each). Pure.
pub fn position(ids: &[u8], cur: &[u8]) -> (usize, usize) {
    let n = (ids.len() / 16).max(1);
    let i = if cur.len() == 16 { ids.chunks(16).position(|c| c == cur).unwrap_or(0) } else { 0 };
    (n, i)
}

/// Moves `delta` desktops to the right (negative: left), on a worker.
pub fn switch(delta: i32) {
    if delta != 0 {
        std::thread::spawn(move || steps(delta));
    }
}

/// The most desktops a key can ask for (Win+1 to Win+0).
pub const MOST: usize = 10;

/// Goes to desktop `to` (counted from 0), on a worker. One that is not there yet is made, with the ones before it.
pub fn go(to: usize) {
    std::thread::spawn(move || reach(to, true));
}

/// Goes back to the desktop that was shown before this one, on a worker. Returns false when there was none.
pub fn back() -> bool {
    let (n, at) = read();
    match last(n, at) {
        Some(to) => {
            std::thread::spawn(move || reach(to, false));
            true
        }
        None => false,
    }
}

/// The desktop shown now and the one before it, as they were last seen (`usize::MAX`: not yet).
static AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
static WAS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

/// Windows' desktops changed, or Hull starts: which one is shown is noted, so that the one before it is known.
pub fn seen() {
    use std::sync::atomic::Ordering::Relaxed;
    let now = read().1;
    let at = AT.swap(now, Relaxed);
    if at != now && at != usize::MAX {
        WAS.store(at, Relaxed);
    }
}

/// The desktop to go back to, of `n` with `at` shown (None: there was none, or it is gone).
fn last(n: usize, at: usize) -> Option<usize> {
    use std::sync::atomic::Ordering::Relaxed;
    // What was shown when Hull last looked is the one before, while the change has yet to be told of.
    let seen = AT.load(Relaxed);
    before(n, at, if seen != at && seen != usize::MAX { seen } else { WAS.load(Relaxed) })
}

/// Pure.
fn before(n: usize, at: usize, was: usize) -> Option<usize> {
    (was < n && was != at).then_some(was)
}

/// How many desktops to make and how many steps to take (right: positive) to be on `to`, from `at` of `n`. A new desktop
/// is made after the last one and shown at once, so after making any no step is left. Pure.
pub fn route(n: usize, at: usize, to: usize) -> (usize, i32) {
    let to = to.min(MOST - 1);
    if to >= n { (to + 1 - n, 0) } else { (0, to as i32 - at as i32) }
}

/// Goes to desktop `to`. `make`: the ones missing are made first. Returns whether it is shown. Waits: not for the UI thread.
fn reach(to: usize, make: bool) -> bool {
    use crate::sys::keys::{CTRL, WIN, send};
    let (n, at) = read();
    let (new, by) = route(n, at, to);
    if new > 0 && !make {
        return false;
    }
    for i in 0..new {
        // Ctrl+Win+D: Windows makes a desktop after the last one and goes to it.
        send(CTRL | WIN, 0x44);
        if !wait_until(1500, || read().0 > n + i) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    steps(by);
    let to = to.min(MOST - 1);
    wait_until(1500, || read().1 == to)
}

/// Each step is Ctrl+Win+Arrow, then a short pause. Whatever else is held (the Shift of the shortcut that asked) is no
/// part of it. Waits: not for the UI thread.
fn steps(delta: i32) {
    use crate::sys::keys::{CTRL, WIN, send};
    for _ in 0..delta.unsigned_abs() {
        send(CTRL | WIN, if delta > 0 { 0x27 } else { 0x25 });
        std::thread::sleep(std::time::Duration::from_millis(180));
    }
}

/// Asks `f` until it says yes, for at most `ms`.
fn wait_until(ms: u64, f: impl Fn() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    f()
}

/// Takes a window along to desktop `to` (counted from 0), and goes there with it. Waits: not for the UI thread.
///
/// The documented `IVirtualDesktopManager::MoveWindowToDesktop` only moves the caller's own windows, and the interface
/// that moves any window is undocumented and changes with each Windows release. What holds everywhere: a window belongs
/// to the desktop it is shown on. So it is hidden, the desktop is changed, and it is shown again (tried on Windows 11
/// 26300, over one and two desktops).
pub fn carry(hwnd: HWND, to: usize) -> Result<(), String> {
    carry_to(hwnd, to, false)
}

/// The same. `make`: a desktop that is not there yet is made, with the ones before it.
pub fn carry_to(hwnd: HWND, to: usize, make: bool) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, SW_SHOW, ShowWindowAsync};
    let (n, at) = read();
    if to >= n && !(make && to < MOST) {
        return Err(format!("There is no desktop {}", to + 1));
    }
    if to == at {
        return Ok(());
    }
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
        let hidden = wait_until(500, || !IsWindowVisible(hwnd).as_bool());
        if hidden {
            reach(to, make);
        }
        // Whatever happened, it comes back. Behind a hide its app has yet to answer too, which is then undone.
        let _ = ShowWindowAsync(hwnd, SW_SHOW);
        if !hidden {
            return Err("That window does not answer".into());
        }
    }
    if read().1 == to { Ok(()) } else { Err(format!("Windows did not go to desktop {}", to + 1)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_current() {
        let mut ids = vec![1u8; 16];
        ids.extend([2u8; 16]);
        ids.extend([3u8; 16]);
        assert_eq!(position(&ids, &[3u8; 16]), (3, 2));
        assert_eq!(position(&ids, &[9u8; 16]), (3, 0));
        assert_eq!(position(&[], &[]), (1, 0));
    }

    #[test]
    fn a_jump_makes_what_is_missing() {
        // Three desktops.
        assert_eq!(route(3, 0, 2), (0, 2));
        assert_eq!(route(3, 2, 0), (0, -2));
        assert_eq!(route(3, 1, 1), (0, 0));
        // Desktop 5 of three: two are made, and the last one made is the one shown.
        assert_eq!(route(3, 0, 4), (2, 0));
        // Never more than the keys can name.
        assert_eq!(route(1, 0, 40), (MOST - 1, 0));
    }

    #[test]
    fn back_goes_to_the_one_before() {
        assert_eq!(before(3, 2, 0), Some(0));
        assert_eq!(before(3, 2, 2), None, "the same one");
        assert_eq!(before(2, 0, 2), None, "it was removed");
        assert_eq!(before(3, 0, usize::MAX), None, "none yet");
    }
}
