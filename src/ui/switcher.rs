//! The Alt+Tab switcher, driven by the keyboard layer: Alt+Tab opens it on the second window and moves on, Shift goes back,
//! arrows move, releasing Alt (or Enter) switches, Esc cancels. Order: most recently activated first (Hull keeps that list
//! from the shell hook), then the rest in z-order. A click on a card switches too. A grid of cards, each with a live preview of
//! its window (a DWM thumbnail; a minimized window shows its icon, or its last picture when the settings say so) under its
//! icon and title; it opens instantly (a key opens it).
//!
//! While it is open: letters narrow it to the windows with that in their title or program, 1 to 9 go to that card at once,
//! Delete closes the chosen window.
//!
//! The app switcher is the same window with other cards (`apps`, a shortcut of its own that is held as Alt is): one large
//! icon for each app that has a window, on whatever desktop, the app used last first, with the name of the chosen one.
//! Picking an app goes to its window on the desktop shown, and where it has none there, to the one used last, on its
//! desktop. 1 to 9 pick, Q or Delete closes the app's windows, and the pointer chooses what it moves over.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::draw::{self, R, Surface, Text, round, theme};
use super::{App, gdi, with_app};
use crate::sys::tasks::{self, Task};
use crate::sys::thumbs::{self, Thumbs};
use crate::util;

const CARD_W: f32 = 232.0;
const CARD_H: f32 = 178.0;
/// The header row of a card: icon and title.
const HEAD: f32 = 34.0;
const GAP: f32 = 10.0;
const PAD: f32 = 14.0;
const M: f32 = 28.0;
const COLS: usize = 6;
const MAX_ROWS: usize = 3;
/// The app switcher: a tile, the icon in it, the room between tiles, the line with the chosen app's name, and the most
/// tiles in a row.
const TILE: f32 = 96.0;
const ICON: f32 = 64.0;
const TILE_GAP: f32 = 4.0;
const NAME: f32 = 30.0;
const TILES: usize = 14;

/// One app in the app switcher.
#[derive(Clone)]
struct Group {
    name: String,
    /// Its windows, the one used last first, each with its desktop (counted from 0) when that is not the one shown.
    windows: Vec<(HWND, Option<usize>)>,
}

impl Group {
    /// The window to go to, and the desktop to go to for it.
    fn to(&self) -> Option<(HWND, Option<usize>)> {
        self.windows.get(target(&self.windows.iter().map(|w| w.1).collect::<Vec<_>>())).copied()
    }
}

/// The window of an app to go to, of its windows in order of use (each: the desktop it is on, when that is not the one
/// shown): the one used last on the desktop shown, so that one stays where one is, else the one used last. Pure.
pub fn target(away: &[Option<usize>]) -> usize {
    away.iter().position(|d| d.is_none()).unwrap_or(0)
}

/// The apps of these windows, which come in order of use, each with its app (None: not known, so an app of its own). An
/// app stands where the one of its windows used last does. Pure.
pub fn gather(apps: &[Option<&str>]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, app) in apps.iter().enumerate() {
        match out.iter_mut().find(|g| app.is_some() && apps[g[0]] == *app) {
            Some(g) => g.push(i),
            None => out.push(vec![i]),
        }
    }
    out
}

/// Which app is chosen as the switcher opens: the one before the app in front, so that a tap goes back to it. With no app
/// in front (a desktop without windows) that is the first one. `back`: the last one. Pure.
pub fn first_choice(n: usize, front_first: bool, back: bool) -> usize {
    if back { n.saturating_sub(1) } else if front_first { 1.min(n.saturating_sub(1)) } else { 0 }
}

pub struct Switcher {
    pub hwnd: HWND,
    /// The cards: all the windows, or those that fit what was typed.
    pub items: Vec<Task>,
    all: Vec<Task>,
    typed: String,
    pub sel: usize,
    cards: Vec<(R, usize)>,
    surf: Surface,
    thumbs: Thumbs,
    /// The app switcher: what each card stands for (none: the cards are windows).
    apps: Vec<Group>,
    /// Where the pointer was last seen, on the screen: it chooses only once it moves.
    pointer: (i32, i32),
}

impl Switcher {
    pub fn create() -> Switcher {
        let class = gdi::register_class("HullSwitcher", Some(proc_));
        let hwnd = draw::layered_popup(class, WS_EX_TOPMOST | WS_EX_NOACTIVATE);
        Switcher { hwnd, items: Vec::new(), all: Vec::new(), typed: String::new(), sel: 0, cards: Vec::new(), surf: Surface::new(hwnd), thumbs: Thumbs::default(), apps: Vec::new(), pointer: (0, 0) }
    }
}

/// Whether two windows are the same app's: the same program, or for Store apps in Windows' shared frame the same app. Pure.
pub fn same_app(a: (Option<&str>, Option<&str>), b: (Option<&str>, Option<&str>)) -> bool {
    let (Some(x), Some(y)) = (a.0, b.0) else { return false };
    x.eq_ignore_ascii_case(y) && (!util::file_name(x).eq_ignore_ascii_case("ApplicationFrameHost.exe") || (a.1.is_some() && a.1 == b.1))
}

/// The windows in switch order: MRU first, then the others as `EnumWindows` gives them (front to back). Pure.
pub fn order(tasks: Vec<Task>, mru: &[HWND]) -> Vec<Task> {
    let mut out: Vec<Task> = mru.iter().filter_map(|h| tasks.iter().find(|t| t.hwnd == *h).cloned()).collect();
    for t in tasks {
        if !out.iter().any(|o| o.hwnd == t.hwnd) {
            out.push(t);
        }
    }
    out
}

/// Opens it, or moves on in it. `app`: only the windows of the app in front (Alt+`).
pub fn next(back: bool, app: bool) {
    let open = with_app(|a| gdi::visible(a.switcher.hwnd)).unwrap_or(false);
    if !open {
        let mru = with_app(|a| a.mru.clone()).unwrap_or_default();
        let mut items = order(tasks::list(), &mru);
        // The window in front is first even when the shell hook missed its activation.
        let fg = tasks::front();
        if let Some(i) = items.iter().position(|t| t.hwnd == fg) {
            let t = items.remove(i);
            items.insert(0, t);
        }
        if app {
            if let Some(first) = items.first().cloned() {
                let first_id = tasks::app_id(first.hwnd);
                items.retain(|t| same_app((first.exe.as_deref(), first_id.as_deref()), (t.exe.as_deref(), tasks::app_id(t.hwnd).as_deref())));
            }
        }
        if items.is_empty() {
            return;
        }
        // One that opened a moment ago is not on the dock yet, and has no picture.
        super::taskbar::want_pictures(&items);
        let n = items.len();
        let sel = if back { n - 1 } else { 1.min(n - 1) };
        let hwnd = with_app(|a| {
            a.switcher.all = items.clone();
            a.switcher.items = items;
            a.switcher.apps.clear();
            a.switcher.typed.clear();
            a.switcher.sel = sel;
            a.switcher.hwnd
        });
        if let Some(h) = hwnd {
            show(h, n);
        }
    } else {
        with_app(|a| {
            let n = a.switcher.items.len().max(1);
            a.switcher.sel = if back { (a.switcher.sel + n - 1) % n } else { (a.switcher.sel + 1) % n };
            render(a);
        });
    }
}

fn show(hwnd: HWND, _n: usize) {
    with_app(render);
    draw::show(hwnd, true, false);
}

fn pointer() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// The app switcher: opens it, or moves on in it. One card for each app that has a window, on whatever desktop.
pub fn apps(back: bool) {
    if with_app(|a| gdi::visible(a.switcher.hwnd)).unwrap_or(false) {
        return next(back, false);
    }
    // Not while the app is borrowed: a window of Hull's own is asked for its name.
    let here = tasks::list();
    let away = tasks::elsewhere();
    let fg = tasks::front();
    let own = util::window_pid(fg) == std::process::id();
    let found = with_app(|a| {
        let desk: std::collections::HashMap<isize, usize> = away.iter().map(|(t, d)| (t.hwnd.0 as isize, *d)).collect();
        let mut windows = order(here.into_iter().chain(away.into_iter().map(|w| w.0)).collect(), &a.mru);
        // The window in front is first even when the shell hook missed its activation.
        if let Some(i) = windows.iter().position(|t| t.hwnd == fg) {
            let t = windows.remove(i);
            windows.insert(0, t);
        }
        let ids: Vec<Option<String>> = windows.iter().map(|t| a.taskbar.app_ids.entry(t.hwnd.0 as isize).or_insert_with(|| tasks::app_id(t.hwnd)).clone()).collect();
        let of: Vec<Option<String>> = windows.iter().zip(&ids).map(|(t, id)| super::pins::app_of(t.exe.as_deref(), id.as_deref())).collect();
        let me = super::pins::own_exe();
        let mut cards = Vec::new();
        let mut groups = Vec::new();
        for g in gather(&of.iter().map(|o| o.as_deref()).collect::<Vec<_>>()) {
            let group = Group { name: String::new(), windows: g.iter().map(|i| (windows[*i].hwnd, desk.get(&(windows[*i].hwnd.0 as isize)).copied())).collect() };
            let i = g[target(&group.windows.iter().map(|w| w.1).collect::<Vec<_>>())];
            let t = &windows[i];
            let name = match super::pins::key_of(t.exe.as_deref(), ids[i].as_deref(), &me) {
                Some(k) => super::pins::name(&k, &a.index),
                None if !t.title.is_empty() => t.title.clone(),
                None => t.exe.as_deref().map(util::file_name).unwrap_or("").trim_end_matches(".exe").to_string(),
            };
            cards.push(t.clone());
            groups.push(Group { name, ..group });
        }
        // In front: the app of the window that is, or the one a panel of Hull's own lies over.
        let front_first = groups.first().is_some_and(|g| g.windows.iter().any(|w| w.0 == fg) || own && g.to().is_some_and(|t| t.1.is_none()));
        (cards, groups, front_first)
    });
    let Some((cards, groups, front_first)) = found.filter(|f| !f.0.is_empty()) else { return };
    super::taskbar::want_pictures(&cards);
    let n = cards.len();
    let at = pointer();
    let hwnd = with_app(|a| {
        let s = &mut a.switcher;
        s.all = cards.clone();
        s.items = cards;
        s.apps = groups;
        s.typed.clear();
        s.sel = first_choice(n, front_first, back);
        s.pointer = at;
        s.hwnd
    });
    if let Some(h) = hwnd {
        show(h, n);
    }
}

/// Whether a window is meant by what was typed: each word is in its title or its program's name. Pure.
fn fits(title: &str, exe: Option<&str>, typed: &str) -> bool {
    let of = format!("{} {}", title, exe.map(util::file_name).unwrap_or("").trim_end_matches(".exe")).to_lowercase();
    typed.to_lowercase().split_whitespace().all(|w| of.contains(w))
}

/// What a key stands for on the keyboard of the window in front (None: a key that writes nothing).
fn letter(vk: u32) -> Option<char> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, MAPVK_VK_TO_CHAR, MapVirtualKeyExW};
    let c = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        MapVirtualKeyExW(vk, MAPVK_VK_TO_CHAR, Some(GetKeyboardLayout(thread)))
    };
    // The top bit marks an accent that waits for its letter.
    char::from_u32(c & 0xffff).filter(|c| !c.is_control()).and_then(|c| c.to_lowercase().next())
}

/// A key while it is open (see `keys::Out::SwitchType`).
pub fn typed(vk: u32) {
    if vk == 0x2E {
        return close_chosen();
    }
    let digit = match vk {
        0x31..=0x39 => Some((vk - 0x31) as usize),
        0x61..=0x69 => Some((vk - 0x61) as usize),
        _ => None,
    };
    // The app switcher: Q closes the chosen app as Delete does, and no name is typed.
    if vk == 0x51 && with_app(|a| !a.switcher.apps.is_empty()).unwrap_or(false) {
        return close_chosen();
    }
    let picked = with_app(|a| {
        let s = &mut a.switcher;
        if !gdi::visible(s.hwnd) {
            return false;
        }
        // A number goes to its card, unless it is part of a name being typed.
        if let Some(i) = digit.filter(|_| s.typed.is_empty()) {
            if i < s.items.len() {
                s.sel = i;
                return true;
            }
            return false;
        }
        if !s.apps.is_empty() {
            return false;
        }
        if vk == 0x08 {
            s.typed.pop();
        } else if let Some(c) = letter(vk).filter(|c| *c != ' ' || !s.typed.is_empty()) {
            s.typed.push(c);
        }
        let chosen = s.items.get(s.sel).map(|t| t.hwnd);
        s.items = s.all.iter().filter(|t| fits(&t.title, t.exe.as_deref(), &s.typed)).cloned().collect();
        // The one chosen stays chosen while it fits; else the first that does.
        s.sel = s.items.iter().position(|t| Some(t.hwnd) == chosen).unwrap_or(0);
        render(a);
        false
    });
    if picked == Some(true) {
        commit();
    }
}

/// Asks the chosen window to close, or every window of the chosen app. Its card goes once it has.
fn close_chosen() {
    let all = with_app(|a| {
        let s = &a.switcher;
        if !gdi::visible(s.hwnd) {
            return Vec::new();
        }
        match s.apps.get(s.sel) {
            Some(g) => g.windows.iter().map(|w| w.0).collect(),
            None => s.items.get(s.sel).map(|t| t.hwnd).into_iter().collect(),
        }
    });
    for h in all.unwrap_or_default() {
        tasks::close(h);
    }
}

/// The same for the app switcher, whose windows may be on any desktop: an app without a window left loses its card.
fn apps_changed(a: &mut App) {
    let s = &mut a.switcher;
    let chosen = s.items.get(s.sel).map(|t| t.hwnd);
    let before: usize = s.apps.iter().map(|g| g.windows.len()).sum();
    for g in &mut s.apps {
        g.windows.retain(|w| unsafe { IsWindow(Some(w.0)).as_bool() });
    }
    if s.apps.iter().map(|g| g.windows.len()).sum::<usize>() == before {
        return;
    }
    let left: Vec<bool> = s.apps.iter().map(|g| !g.windows.is_empty()).collect();
    let mut keep = left.iter();
    s.items.retain(|_| *keep.next().unwrap_or(&true));
    s.apps.retain(|g| !g.windows.is_empty());
    // The card of an app whose window to go to closed stands for the next of its windows.
    for (t, g) in s.items.iter_mut().zip(&s.apps) {
        if let Some((h, _)) = g.to() {
            t.hwnd = h;
        }
    }
    s.all = s.items.clone();
    s.sel = s.items.iter().position(|t| Some(t.hwnd) == chosen).unwrap_or(s.sel.min(s.items.len().saturating_sub(1)));
    render(a);
}

/// Windows came or went: those that are gone lose their cards.
pub fn windows_changed(a: &mut App) {
    if !gdi::visible(a.switcher.hwnd) {
        return;
    }
    if !a.switcher.apps.is_empty() {
        return apps_changed(a);
    }
    let alive: Vec<HWND> = a.taskbar.tasks.iter().map(|t| t.hwnd).collect();
    let s = &mut a.switcher;
    let n = s.all.len();
    s.all.retain(|t| alive.contains(&t.hwnd));
    if s.all.len() == n {
        return;
    }
    s.items.retain(|t| alive.contains(&t.hwnd));
    s.sel = s.sel.min(s.items.len().saturating_sub(1));
    render(a);
}

/// How many cards fit across the screen (`width` DIPs). Pure.
fn max_cols(width: f32) -> usize {
    (((width * 0.92 - PAD * 2.0 - M * 2.0 + GAP) / (CARD_W + GAP)) as usize).clamp(2, COLS)
}

/// The grid's layout: columns, rows shown, first row shown (so the selection is always visible). Pure.
fn layout(n: usize, sel: usize, max: usize) -> (usize, usize, usize) {
    let cols = n.clamp(1, max);
    let rows = n.div_ceil(cols).max(1);
    let shown = rows.min(MAX_ROWS);
    let row = sel / cols;
    let first = row.saturating_sub(shown - 1).min(rows - shown);
    (cols, shown, first)
}

/// How many tiles of the app switcher fit across the screen (`width` DIPs). Pure.
fn max_tiles(width: f32) -> usize {
    (((width * 0.92 - PAD * 2.0 - M * 2.0 + TILE_GAP) / (TILE + TILE_GAP)) as usize).clamp(2, TILES)
}

/// The app switcher: a row of large icons, and under them the name of the chosen app, with its desktop when picking it
/// goes to another one.
fn render_apps(a: &mut App) {
    let pics = a.taskbar.pics.clone();
    let sw = &mut a.switcher;
    let n = sw.items.len();
    sw.thumbs.clear();
    if n == 0 {
        // The last app was closed from here.
        gdi::hide(sw.hwnd);
        return;
    }
    let s = gdi::screen();
    let (cols, rows, first_row) = layout(n, sw.sel, max_tiles((s.right - s.left) as f32 / sw.surf.scale));
    let (name, place) = (Text::new(13.0, theme::text()).w(500), Text::new(12.0, theme::muted()));
    let said = |g: &Group| g.to().and_then(|t| t.1).map(|d| format!("Desktop {}", d + 1));
    // (the name's width, the desktop's with the room before it)
    let widths = |g: &Group| (draw::measure(&g.name, &name).min(320.0), said(g).map_or(0.0, |d| 8.0 + draw::measure(&d, &place)));
    let row = cols as f32 * TILE + (cols - 1) as f32 * TILE_GAP;
    // As wide as the longest name asks for: it does not change as the choice moves.
    let w = PAD * 2.0 + sw.apps.iter().map(|g| widths(g).0 + widths(g).1).fold(row, f32::max);
    let h = PAD + rows as f32 * TILE + (rows - 1) as f32 * TILE_GAP + NAME + 6.0;
    let left = M + (w - row) / 2.0;
    let sel = sw.sel;
    let (items, apps) = (sw.items.clone(), sw.apps.clone());
    let mut cards = Vec::new();
    sw.surf.draw(w + M * 2.0, h + M * 2.0, |c| {
        c.panel(M, M, w, h, round::PANEL);
        for (i, (t, g)) in items.iter().zip(&apps).enumerate().skip(first_row * cols).take(rows * cols) {
            let rel = i - first_row * cols;
            let r = R::new(left + (rel % cols) as f32 * (TILE + TILE_GAP), M + PAD + (rel / cols) as f32 * (TILE + TILE_GAP), TILE, TILE);
            if i == sel {
                c.rrect(r.x, r.y, r.w, r.h, round::CARD, theme::fill_sel());
                c.rrect_line(r.x, r.y, r.w, r.h, round::CARD, theme::accent(), 1.5);
            }
            let ir = R::new(r.x + (TILE - ICON) / 2.0, r.y + (TILE - ICON) / 2.0, ICON, ICON);
            // The picture of the window to go to, or of another window of the app.
            let own = pics.get(&(t.hwnd.0 as isize));
            let any = || g.windows.iter().find_map(|w| pics.get(&(w.0.0 as isize)).and_then(|p| p.as_ref()));
            match own.and_then(|p| p.as_ref()).or_else(any) {
                _ if crate::util::class_name(t.hwnd) == "HullSettings" => c.keel(ir, theme::icon()),
                Some(p) => c.picture(p, ir.x, ir.y, ir.w, 1.0),
                None if own.is_some() => c.letter_tile(&g.name, ir, ir.w * 0.25),
                // On its way: nothing yet, rather than a letter that turns into a picture.
                None => {}
            }
            if i == sel {
                let (nw, pw) = widths(g);
                let x = (r.cx() - (nw + pw) / 2.0).clamp(M + PAD, (M + w - PAD - nw - pw).max(M + PAD));
                let y = M + PAD + rows as f32 * TILE + (rows - 1) as f32 * TILE_GAP + 6.0;
                c.text(&g.name, x, y, nw + 2.0, 20.0, &name);
                if let Some(d) = said(g) {
                    c.text(&d, x + nw + 8.0, y + 1.0, pw, 20.0, &place);
                }
            }
            cards.push((r, i));
        }
    });
    sw.cards = cards;
    let (pw, ph) = (sw.surf.px(w + M * 2.0), sw.surf.px(h + M * 2.0));
    sw.surf.present((s.right - pw) / 2, (s.bottom - ph) / 2, 1.0);
}

fn render(a: &mut App) {
    if !a.switcher.apps.is_empty() {
        return render_apps(a);
    }
    let pics = a.taskbar.pics.clone();
    let sw = &mut a.switcher;
    let n = sw.items.len();
    if n == 0 && sw.typed.is_empty() {
        // The last window was closed from here.
        gdi::hide(sw.hwnd);
        sw.thumbs.clear();
        return;
    }
    let typed = sw.typed.clone();
    let top = if typed.is_empty() { 0.0 } else { 38.0 };
    let s = gdi::screen();
    let (cols, rows, first_row) = layout(n, sw.sel, max_cols((s.right - s.left) as f32 / sw.surf.scale));
    // As wide as the fullest it has been: it does not jump about while a name is typed.
    let wide = sw.all.len().clamp(1, max_cols((s.right - s.left) as f32 / sw.surf.scale)).min(if typed.is_empty() { COLS } else { 4 }).max(cols);
    let w = PAD * 2.0 + wide as f32 * CARD_W + (wide - 1) as f32 * GAP;
    let h = top + PAD * 2.0 + rows as f32 * CARD_H + (rows - 1) as f32 * GAP;
    let sel = sw.sel;
    let items = sw.items.clone();
    let mut cards = Vec::new();
    let mut previews: Vec<(HWND, R)> = Vec::new();
    let dest = sw.hwnd;
    // Each window's shape, for its preview. Windows keeps a minimized window's last picture, at its full size.
    let last = super::config::get().dock_preview_minimized;
    let shapes: Vec<Option<(i32, i32)>> = items
        .iter()
        .enumerate()
        .map(|(i, t)| if i >= first_row * cols && i < (first_row + rows) * cols && (last || !t.minimized) { sw.thumbs.source_size(dest, t.hwnd) } else { None })
        .collect();
    sw.surf.draw(w + M * 2.0, h + M * 2.0, |c| {
        c.panel(M, M, w, h, round::PANEL);
        if !typed.is_empty() {
            c.icon(draw::icon::SEARCH, M + PAD + 16.0, M + 28.0, 16.0, theme::accent(), 1.8);
            c.text(&typed, M + PAD + 34.0, M + 10.0, w - 80.0, 36.0, &Text::new(15.0, theme::text()).w(500));
            if n == 0 {
                c.text("No window has that in its name", M, M + top + PAD, w, CARD_H, &Text::new(13.0, theme::muted()).center());
            }
        }
        for (i, t) in items.iter().enumerate().skip(first_row * cols).take(rows * cols) {
            let rel = i - first_row * cols;
            let r = R::new(M + PAD + (rel % cols) as f32 * (CARD_W + GAP), M + top + PAD + (rel / cols) as f32 * (CARD_H + GAP), CARD_W, CARD_H);
            let on = i == sel;
            if on {
                c.rrect(r.x, r.y, r.w, r.h, round::CARD, theme::fill_sel());
                c.rrect_line(r.x, r.y, r.w, r.h, round::CARD, theme::accent(), 1.5);
            }
            let known = pics.get(&(t.hwnd.0 as isize));
            // Header: the program's icon and the window's title.
            let ir = R::new(r.x + 12.0, r.y + 9.0, 18.0, 18.0);
            let draw_icon = |c: &mut draw::Canvas, ir: R, op: f32| match known {
                _ if crate::util::class_name(t.hwnd) == "HullSettings" => c.keel(ir, theme::icon()),
                Some(Some(p)) => c.picture(p, ir.x, ir.y, ir.w, op),
                // On its way: nothing yet, rather than a letter that turns into a picture.
                None => {}
                Some(None) => c.letter_tile(&t.title, ir, ir.w * 0.25),
            };
            draw_icon(c, ir, 1.0);
            let exe = t.exe.as_deref().map(util::file_name).unwrap_or("");
            let label = if t.title.is_empty() { exe.to_string() } else { t.title.clone() };
            c.text(&label, ir.right() + 8.0, r.y + 8.0, r.w - 46.0 - if i < 9 { 20.0 } else { 0.0 }, 20.0, &Text::new(12.0, if on { theme::text() } else { theme::text_2() }).w(if on { 500 } else { 400 }));
            // The key that goes there.
            if i < 9 && typed.is_empty() {
                c.text(&(i + 1).to_string(), r.right() - 30.0, r.y + 8.0, 18.0, 20.0, &Text::new(11.0, theme::muted()).mono().right());
            }
            // The preview, in the window's own shape.
            let area = R::new(r.x + 10.0, r.y + HEAD, r.w - 20.0, r.h - HEAD - 10.0);
            match shapes.get(i).copied().flatten() {
                Some((w, h)) => {
                    let (x, y, pw, ph) = thumbs::fit(w as f32, h as f32, area.x, area.y, area.w, area.h);
                    c.rrect(x, y, pw, ph, round::CHIP, theme::fill());
                    previews.push((t.hwnd, R::new(x, y, pw, ph)));
                }
                None => {
                    c.rrect(area.x, area.y, area.w, area.h, round::CHIP, theme::fill());
                    let isz = 48.0;
                    draw_icon(c, R::new(area.cx() - isz / 2.0, area.cy() - isz / 2.0 - (if t.minimized { 8.0 } else { 0.0 }), isz, isz), if t.minimized { 0.7 } else { 1.0 });
                    if t.minimized {
                        c.text("Minimized", area.x, area.cy() + 20.0, area.w, 18.0, &Text::new(11.0, theme::muted()).center());
                    }
                }
            }
            cards.push((r, i));
        }
    });
    sw.cards = cards;
    let (pw, ph) = (sw.surf.px(w + M * 2.0), sw.surf.px(h + M * 2.0));
    sw.surf.present((s.right - pw) / 2, (s.bottom - ph) / 2, 1.0);
    let want: Vec<(HWND, RECT)> = previews
        .iter()
        .map(|(h, r)| (*h, RECT { left: sw.surf.px(r.x), top: sw.surf.px(r.y), right: sw.surf.px(r.right()), bottom: sw.surf.px(r.bottom()) }))
        .collect();
    sw.thumbs.sync(dest, &want);
}

pub fn arrow(vk: u32) {
    match vk {
        0x25 | 0x26 => next(true, false),
        _ => next(false, false),
    }
}

pub fn commit() {
    let picked = with_app(|a| {
        if !gdi::visible(a.switcher.hwnd) {
            return None;
        }
        gdi::hide(a.switcher.hwnd);
        a.switcher.thumbs.clear();
        a.switcher.surf.rest();
        let s = &a.switcher;
        // The window, and for an app on another desktop the desktop to go to.
        if s.apps.is_empty() { s.items.get(s.sel).map(|t| (t.hwnd, None)) } else { s.apps.get(s.sel).and_then(|g| g.to()) }
    })
    .flatten();
    match picked {
        Some((h, Some(_))) => {
            // Task View would keep the keyboard, and show the desktop arrived at.
            super::overview::close();
            crate::sys::desktops::follow(h);
        }
        Some((h, None)) => tasks::activate(h),
        None => {}
    }
}

pub fn cancel() {
    with_app(|a| {
        gdi::hide(a.switcher.hwnd);
        a.switcher.thumbs.clear();
        a.switcher.surf.rest();
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        super::WM_HULL_REDRAW => {
            gdi::redraw_taken(hwnd);
            with_app(render);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = util::lparam_point(lparam);
            let hit = with_app(|a| {
                let (dx, dy) = a.switcher.surf.dip(x, y);
                a.switcher.cards.iter().find(|(r, _)| r.contains(dx, dy)).map(|(_, i)| *i)
            })
            .flatten();
            if let Some(i) = hit {
                with_app(|a| a.switcher.sel = i);
                commit();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = util::lparam_point(lparam);
            let at = pointer();
            with_app(|a| {
                let s = &mut a.switcher;
                // The app switcher's choice follows the pointer, once it moves: opening under it chooses nothing.
                if s.apps.is_empty() || std::mem::replace(&mut s.pointer, at) == at {
                    return;
                }
                let (dx, dy) = s.surf.dip(x, y);
                let over = s.cards.iter().find(|(r, _)| r.contains(dx, dy)).map(|(_, i)| *i);
                if let Some(i) = over.filter(|i| *i != s.sel) {
                    s.sel = i;
                    render(a);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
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

    fn t(n: usize) -> Task {
        Task { hwnd: HWND(n as *mut _), title: n.to_string(), pid: 0, exe: None, minimized: false }
    }

    #[test]
    fn mru_first_then_zorder() {
        let tasks = vec![t(1), t(2), t(3), t(4)];
        let mru = [HWND(3 as *mut _), HWND(9 as *mut _), HWND(1 as *mut _)];
        let o: Vec<usize> = order(tasks, &mru).iter().map(|t| t.hwnd.0 as usize).collect();
        assert_eq!(o, vec![3, 1, 2, 4]);
    }

    #[test]
    fn windows_of_one_app() {
        let (chrome, files, frame) = (Some("C:\\a\\Chrome.exe"), Some("C:\\a\\files.exe"), Some("C:\\Windows\\System32\\ApplicationFrameHost.exe"));
        assert!(same_app((chrome, None), (Some("c:\\a\\chrome.exe"), Some("profile 2"))));
        assert!(!same_app((chrome, None), (files, None)));
        assert!(!same_app((None, None), (None, None)));
        assert!(same_app((frame, Some("calc")), (frame, Some("calc"))));
        assert!(!same_app((frame, Some("calc")), (frame, Some("photos"))));
    }

    #[test]
    fn windows_are_gathered_into_apps_in_order_of_use() {
        // In order of use: a browser window, the editor, a second browser window, two windows nothing is known of.
        let apps = gather(&[Some("brave"), Some("code"), Some("brave"), None, None]);
        assert_eq!(apps, vec![vec![0, 2], vec![1], vec![3], vec![4]]);
        assert!(gather(&[]).is_empty());
    }

    #[test]
    fn an_app_is_gone_to_on_the_desktop_shown_first() {
        // Used last on desktop 2, with an older window here: one stays here.
        assert_eq!(target(&[Some(1), None, None]), 1);
        // All of its windows are elsewhere: to the one used last.
        assert_eq!(target(&[Some(3), Some(1)]), 0);
        assert_eq!(target(&[None]), 0);
    }

    #[test]
    fn a_tap_goes_to_the_app_before() {
        assert_eq!(first_choice(3, true, false), 1);
        assert_eq!(first_choice(1, true, false), 0, "the only app");
        assert_eq!(first_choice(3, false, false), 0, "a desktop without windows: the app used last");
        assert_eq!(first_choice(3, true, true), 2, "going back");
        assert_eq!(first_choice(0, true, true), 0);
        assert_eq!(max_tiles(1440.0), 12);
        assert_eq!(max_tiles(2560.0), TILES);
    }

    #[test]
    fn a_few_letters_find_a_window() {
        let exe = Some("C:\\a\\Code.exe");
        assert!(fits("main.rs - hull", exe, "hull"));
        assert!(fits("main.rs - hull", exe, "code MAIN"));
        assert!(fits("anything", None, ""));
        assert!(!fits("main.rs - hull", exe, "hull excel"));
    }

    #[test]
    fn grid_keeps_selection_visible() {
        assert_eq!(layout(3, 1, 6), (3, 1, 0));
        assert_eq!(layout(30, 0, 6), (6, 3, 0));
        assert_eq!(layout(30, 29, 6), (6, 3, 2));
        assert_eq!(max_cols(1440.0), 5);
    }
}
