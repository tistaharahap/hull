//! The quick look: Space on a file in File Explorer shows it large, over the window, and Space or Esc puts it away.
//!
//! A picture shows whole. A video, a document or whatever else Windows has a picture of shows by that picture, and the
//! rest by its icon. The keyboard stays with File Explorer: the arrows go on to another file, and what shows follows.
//! Nothing waits or looks every so often: the keyboard hook tells of a key (`sys::keys::Out::Look` and the like), and
//! the file is read on a worker. Nothing a key opens moves on its way in, so it only appears.

use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::draw::{self, R, Surface, Text, round, theme};
use super::{App, gdi, with_app};
use crate::sys::image::{self, Image};
use crate::sys::keys::Out;
use crate::util;

/// The shadow's room around the panel, and the panel's own around what is on it.
const M: f32 = 28.0;
const PAD: f32 = 14.0;
/// The name and the line under it.
const FOOT: f32 = 50.0;
/// How narrow the panel gets around a small picture, and how large an icon is on it.
const NARROW: f32 = 300.0;
const ICON: f32 = 128.0;
/// How much of the screen a picture may take.
const OF_SCREEN: (f32, f32) = (0.74, 0.80);
/// The longest edge a picture is read at, and one Windows makes of a file.
const EDGE: u32 = 2560;
const SMALL: u32 = 1024;
/// A picture file larger than this is not read whole: Windows' own picture of it shows.
const MOST: u64 = 96 << 20;
/// After a key went to File Explorer, how long until what is selected is asked for (ms): it has to hear the key first.
const SOON: u32 = 60;
const TIMER_MOVED: usize = 1;

/// What is read whole and shown as it is.
const PICTURES: [&str; 12] = ["png", "jpg", "jpeg", "jfif", "gif", "bmp", "webp", "tif", "tiff", "ico", "heic", "avif"];

struct Shown {
    path: String,
    img: Option<Arc<Image>>,
    /// The file's own picture, not its program's icon.
    own: bool,
    /// "PNG · 2.4 MB · 1920 × 1080".
    about: String,
}

pub struct QuickLook {
    pub hwnd: HWND,
    pub open: bool,
    surf: Surface,
    /// The File Explorer window whose file shows.
    of: HWND,
    shown: Option<Shown>,
    /// Counts what was asked for: an answer to an older question is dropped.
    asked: u32,
    /// A key went to File Explorer and the timer for it runs.
    waiting: bool,
}

impl QuickLook {
    pub fn create() -> QuickLook {
        let class = gdi::register_class("HullQuickLook", Some(proc_));
        // It never takes the keyboard: the files keep it.
        let hwnd = draw::layered_popup(class, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE);
        QuickLook { hwnd, open: false, surf: Surface::new(hwnd), of: HWND::default(), shown: None, asked: 0, waiting: false }
    }
}

/// What the keyboard hook heard.
pub fn key(out: Out) {
    let open = with_app(|a| a.quicklook.open).unwrap_or(false);
    match out {
        Out::Look if !open => ask(unsafe { GetForegroundWindow() }, true),
        Out::Look | Out::LookAway => close(),
        Out::LookMoved if open => {
            with_app(|a| {
                let q = &mut a.quicklook;
                if !q.waiting {
                    q.waiting = true;
                    unsafe { SetTimer(Some(q.hwnd), TIMER_MOVED, SOON, None) };
                }
            });
        }
        _ => {}
    }
}

/// Another window came in front: what shows was of the one before.
pub fn front_changed() {
    let stays = with_app(|a| !a.quicklook.open || unsafe { GetForegroundWindow() } == a.quicklook.of).unwrap_or(true);
    if !stays {
        close();
    }
}

/// Reads what is selected in `top` and shows it. `fresh`: Space was pressed for it, and nothing shows yet.
fn ask(top: HWND, fresh: bool) {
    let Some((n, now)) = with_app(|a| {
        let q = &mut a.quicklook;
        q.asked += 1;
        (q.asked, q.shown.as_ref().map(|s| s.path.clone()))
    }) else {
        return;
    };
    let top = top.0 as isize;
    super::spawn("hull-quick-look", move || {
        let files = crate::sys::selected::files(HWND(top as *mut _));
        let Some(path) = files.first() else {
            super::ui_call(move || {
                if !fresh {
                    close();
                } else if with_app(|a| a.quicklook.asked == n).unwrap_or(false) {
                    // Nothing to show: Space is File Explorer's after all.
                    crate::sys::keys::send(0, crate::sys::keys::VK_SPACE_ as u16);
                }
            });
            return;
        };
        if now.as_deref() == Some(path.as_str()) {
            return;
        }
        let shown = load(path, files.len());
        super::ui_call(move || show(n, HWND(top as *mut _), shown));
    });
}

fn show(n: u32, top: HWND, shown: Shown) {
    let hwnd = with_app(|a| {
        let q = &mut a.quicklook;
        // Asked again since, put away since, or another window is in front by now.
        if q.asked != n || unsafe { GetForegroundWindow() } != top {
            return None;
        }
        if let Some(old) = q.shown.take().and_then(|s| s.img) {
            q.surf.forget_image(&old);
        }
        (q.shown, q.of, q.open) = (Some(shown), top, true);
        render(a);
        Some(a.quicklook.hwnd)
    })
    .flatten();
    if let Some(h) = hwnd {
        crate::sys::keys::set_looking(true);
        draw::show(h, true, false);
    }
}

/// For pictures of it (`--shots`): shows `path` as if Space had been pressed on it.
pub fn shot(path: &str) {
    let shown = load(path, 1);
    let hwnd = with_app(|a| {
        let q = &mut a.quicklook;
        if let Some(old) = q.shown.take().and_then(|s| s.img) {
            q.surf.forget_image(&old);
        }
        (q.shown, q.of, q.open) = (Some(shown), a.taskbar.hwnd, true);
        render(a);
        a.quicklook.hwnd
    });
    if let Some(h) = hwnd {
        draw::show(h, true, false);
    }
}

pub fn close() {
    crate::sys::keys::set_looking(false);
    with_app(|a| {
        let q = &mut a.quicklook;
        // Whatever is still being read is not shown.
        q.asked += 1;
        if !q.open {
            return;
        }
        (q.open, q.waiting) = (false, false);
        unsafe {
            let _ = KillTimer(Some(q.hwnd), TIMER_MOVED);
        }
        gdi::hide(q.hwnd);
        if let Some(old) = q.shown.take().and_then(|s| s.img) {
            q.surf.forget_image(&old);
        }
        q.surf.rest();
    });
}

/// A file's ending, in small letters ("" when it has none).
fn ending(path: &str) -> String {
    let name = util::file_name(path);
    name.rfind('.').filter(|i| *i > 0).map(|i| name[i + 1..].to_lowercase()).unwrap_or_default()
}

/// The line under the name: what it is, how large, how many pixels, and how many more are selected. Pure.
fn about(ending: &str, folder: bool, bytes: Option<u64>, pixels: Option<(u32, u32)>, selected: usize) -> String {
    let mut v = Vec::new();
    v.push(if folder { "Folder".to_string() } else if ending.is_empty() { "File".to_string() } else { ending.to_uppercase() });
    if let Some(b) = bytes.filter(|_| !folder) {
        v.push(crate::sys::load::size(b));
    }
    if let Some((w, h)) = pixels {
        v.push(format!("{w} × {h}"));
    }
    if selected > 1 {
        v.push(format!("the first of {selected} selected"));
    }
    v.join("  ·  ")
}

/// Reads a file to show it. On a worker: a large picture takes a moment.
fn load(path: &str, selected: usize) -> Shown {
    let meta = std::fs::metadata(path).ok();
    let folder = meta.as_ref().is_some_and(|m| m.is_dir());
    let bytes = meta.as_ref().map(|m| m.len());
    let end = ending(path);
    let whole = (!folder && PICTURES.contains(&end.as_str()) && bytes.is_some_and(|b| b <= MOST))
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|b| Some((image::decode(&b, EDGE)?, image::size(&b))));
    let (img, own, pixels) = match whole {
        Some((i, px)) => (Some(i), true, px),
        None => match image::thumbnail(path, SMALL) {
            Some((i, own)) => (Some(i), own, None),
            None => (None, false, None),
        },
    };
    Shown { path: path.to_string(), img, own, about: about(&end, folder, bytes, pixels, selected), }
}

/// How large a picture of `w` by `h` pixels shows where there is room for `room`, in DIPs: never larger than it is, and
/// whole. An icon has one size. Pure.
fn fit(w: u32, h: u32, own: bool, room: (f32, f32)) -> (f32, f32) {
    if !own || w == 0 || h == 0 {
        return (ICON, ICON);
    }
    let (w, h) = (w as f32, h as f32);
    let k = (room.0 / w).min(room.1 / h).min(1.0);
    ((w * k).round().max(1.0), (h * k).round().max(1.0))
}

fn render(a: &mut App) {
    let q = &mut a.quicklook;
    let Some(s) = q.shown.as_ref().filter(|_| q.open) else { return };
    let screen = gdi::monitor_of(q.of);
    let scale = q.surf.px(1000.0).max(1) as f32 / 1000.0;
    let (sw, sh) = ((screen.right - screen.left) as f32 / scale, (screen.bottom - screen.top) as f32 / scale);
    let room = (sw * OF_SCREEN.0 - PAD * 2.0, sh * OF_SCREEN.1 - PAD * 2.0 - FOOT);
    let (pw, ph) = s.img.as_ref().map_or((ICON, ICON), |i| fit(i.w, i.h, s.own, room));
    // An icon has air around it; a picture fills the panel.
    let top = if s.own { PAD } else { PAD + 22.0 };
    let (w, h) = (pw.max(NARROW) + PAD * 2.0, top + ph + if s.own { 0.0 } else { 10.0 } + FOOT + PAD - 6.0);
    let name = util::file_name(&s.path);
    q.surf.draw(w + M * 2.0, h + M * 2.0, |c| {
        c.panel(M, M, w, h, round::PANEL);
        let at = R::new(M + (w - pw) / 2.0, M + top, pw, ph);
        match &s.img {
            Some(i) => c.image(i, at, if s.own { round::CARD } else { 0.0 }, 1.0),
            None => c.rrect(at.x, at.y, at.w, at.h, round::CARD, theme::fill()),
        }
        let y = M + h - PAD - FOOT + 10.0;
        c.text(name, M + PAD, y, w - PAD * 2.0, 22.0, &Text::new(13.5, theme::text()).w(600).center());
        c.text(&s.about, M + PAD, y + 22.0, w - PAD * 2.0, 18.0, &Text::new(12.0, theme::muted()).center());
    });
    let (x, y) = (q.surf.px(w + M * 2.0), q.surf.px(h + M * 2.0));
    q.surf.present((screen.left + screen.right - x) / 2, (screen.top + screen.bottom - y) / 2, 1.0);
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        super::WM_HULL_REDRAW => {
            gdi::redraw_taken(hwnd);
            with_app(render);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_MOVED => {
            let of = with_app(|a| {
                let q = &mut a.quicklook;
                q.waiting = false;
                unsafe {
                    let _ = KillTimer(Some(q.hwnd), TIMER_MOVED);
                }
                q.open.then_some(q.of)
            })
            .flatten();
            if let Some(top) = of {
                ask(top, false);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => draw::panel_hit(hwnd, lparam, M),
        // A click on it puts it away, and takes the keyboard from nobody.
        WM_MOUSEACTIVATE => LRESULT(3),
        WM_LBUTTONUP | WM_RBUTTONUP => {
            close();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_shows_whole_and_no_larger_than_it_is() {
        // Larger than the room: as large as fits, in its own shape.
        assert_eq!(fit(4000, 3000, true, (1000.0, 600.0)), (800.0, 600.0));
        assert_eq!(fit(3000, 4000, true, (1000.0, 600.0)), (450.0, 600.0));
        // Smaller: as it is.
        assert_eq!(fit(320, 200, true, (1000.0, 600.0)), (320.0, 200.0));
        // An icon, or nothing to show.
        assert_eq!(fit(256, 256, false, (1000.0, 600.0)), (ICON, ICON));
        assert_eq!(fit(0, 0, true, (1000.0, 600.0)), (ICON, ICON));
    }

    #[test]
    fn the_line_under_the_name_says_what_it_is() {
        assert_eq!(about("png", false, Some(2 << 20), Some((1920, 1080)), 1), "PNG  ·  2.0 MB  ·  1920 × 1080");
        assert_eq!(about("", false, Some(12), None, 1), "File  ·  12 B");
        assert_eq!(about("", true, Some(4096), None, 3), "Folder  ·  the first of 3 selected");
        assert_eq!((ending(r"C:\a\Photo.JPG"), ending(r"C:\a\.gitignore"), ending(r"C:\a.b\notes")), ("jpg".into(), "".into(), "".into()));
    }
}
