//! Windows and other programs take Hull's theme (`[follow]` in the settings).
//!
//! - **Windows**: light or dark as the theme is, its accent the theme's, and every window's title bar and border in the
//!   theme's colours. The accent is set the way Settings sets it (`SetUserColorPreference`, by number in uxtheme.dll, with
//!   the registry as the way round it); title bars and borders are asked of the window manager one window at a time
//!   (`DwmSetWindowAttribute`, Windows 11), so nothing of Windows is patched.
//! - **Windows Terminal** (`terminal`) and **Brave, Chrome** (`browser`).
//! - **Anything else**: `colours.toml` beside the settings has the theme's colours and the sixteen a terminal wants, and
//!   `run` is a command started when they change, with the same colours in its environment.
//!
//! What was there before is remembered in `%LOCALAPPDATA%\Hull\follow` and put back when a switch goes off, and all of it by
//! `hull --restore`. Each part is done again only when what it is given changed: a mode or an accent the user sets in
//! Windows afterwards stays until the theme is another one.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_BINARY, REG_DWORD};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HRESULT, PCSTR, PCWSTR, w};

use super::palette::{self, Palette};
use super::{browser, terminal};

/// The registry, as little of it as this needs.
pub mod reg {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::*;
    use windows::core::HSTRING;

    /// A value: its kind and its bytes.
    pub fn get(root: HKEY, key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
        let (key, name) = (HSTRING::from(key), HSTRING::from(name));
        let mut kind = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        unsafe {
            if RegGetValueW(root, &key, &name, RRF_RT_ANY | RRF_NOEXPAND, Some(&mut kind), None, Some(&mut size)) != ERROR_SUCCESS {
                return None;
            }
            let mut data = vec![0u8; size as usize];
            if RegGetValueW(root, &key, &name, RRF_RT_ANY | RRF_NOEXPAND, Some(&mut kind), Some(data.as_mut_ptr() as *mut _), Some(&mut size)) != ERROR_SUCCESS {
                return None;
            }
            data.truncate(size as usize);
            Some((kind.0, data))
        }
    }

    pub fn number(key: &str, name: &str) -> Option<u32> {
        get(HKEY_CURRENT_USER, key, name).filter(|v| v.0 == REG_DWORD.0 && v.1.len() == 4).map(|v| u32::from_le_bytes([v.1[0], v.1[1], v.1[2], v.1[3]]))
    }

    pub fn text(root: HKEY, key: &str, name: &str) -> Option<String> {
        let (kind, data) = get(root, key, name)?;
        (kind == REG_SZ.0 || kind == REG_EXPAND_SZ.0).then(|| {
            let wide: Vec<u16> = data.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            crate::util::from_wide(&wide)
        })
    }

    /// Writes a value of the user's own part, making its key.
    pub fn set(key: &str, name: &str, kind: u32, data: &[u8]) -> bool {
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), kind, Some(data.as_ptr() as *const _), data.len() as u32) == ERROR_SUCCESS }
    }

    pub fn set_number(key: &str, name: &str, v: u32) -> bool {
        set(key, name, REG_DWORD.0, &v.to_le_bytes())
    }

    pub fn delete(key: &str, name: &str) {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name));
        }
    }

    /// Removes a key with nothing in it.
    pub fn drop_if_empty(key: &str) {
        unsafe {
            let mut h = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_READ, &mut h) != ERROR_SUCCESS {
                return;
            }
            let (mut keys, mut values) = (1u32, 1u32);
            let read = RegQueryInfoKeyW(h, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None);
            let _ = RegCloseKey(h);
            if read == ERROR_SUCCESS && keys == 0 && values == 0 {
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key));
            }
        }
    }
}

/// What the settings ask for, with the colours as Hull draws them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub windows: bool,
    pub terminal: bool,
    pub browser: bool,
    /// A command for when the colours change.
    pub run: String,
    /// The theme's name; "" for a mix of the user's own.
    pub theme: String,
    /// Whether Windows is to be light. None: as it is (colours taken from the wallpaper go by Windows already).
    pub light: Option<bool>,
    pub background: u32,
    pub foreground: u32,
    pub accent: u32,
}

// ---- What is remembered ----

fn data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Hull")
}

/// Names and what they stand for, a line each. Pure but for `load` and `save`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State(BTreeMap<String, String>);

impl State {
    pub fn parse(text: &str) -> State {
        let mut s = State::default();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(" = ") {
                let mut out = String::new();
                let mut it = v.chars();
                while let Some(c) = it.next() {
                    match c {
                        '\\' => match it.next() {
                            Some('n') => out.push('\n'),
                            Some('r') => out.push('\r'),
                            Some(c) => out.push(c),
                            None => {}
                        },
                        c => out.push(c),
                    }
                }
                s.0.insert(k.trim().to_string(), out);
            }
        }
        s
    }

    pub fn written(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k} = {}\n", v.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r"))).collect()
    }

    fn load() -> State {
        std::fs::read_to_string(data().join("follow")).map(|t| State::parse(&t)).unwrap_or_default()
    }

    fn save(&self) {
        let path = data().join("follow");
        if self.0.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let _ = std::fs::create_dir_all(data());
        if let Err(e) = crate::ui::config::write_whole(&path, &self.written()) {
            crate::log!("follow: could not remember in {}: {e}", path.display());
        }
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }

    fn has(&self, k: &str) -> bool {
        self.0.contains_key(k)
    }

    fn set(&mut self, k: &str, v: &str) {
        self.0.insert(k.to_string(), v.to_string());
    }

    fn remove(&mut self, k: &str) {
        self.0.remove(k);
    }

    /// A part was done for `sign`; nothing is kept for a part that is off.
    fn done(&mut self, part: &str, sign: &str) {
        match sign {
            "" => self.remove(&format!("applied.{part}")),
            s => self.set(&format!("applied.{part}"), s),
        }
    }

    fn due(&self, part: &str, sign: &str) -> bool {
        self.get(&format!("applied.{part}")).unwrap_or("") != sign
    }
}

// ---- Title bars and borders ----

const BORDER: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(34);
const CAPTION: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(35);
const TEXT: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(36);
/// "As Windows would have it".
const AS_IT_WAS: u32 = 0xFFFF_FFFF;

static FRAMES: AtomicBool = AtomicBool::new(false);
/// Title bar, its text, the border of the window in front and of the others, as Windows counts colours.
static COLOURS: [AtomicU32; 4] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
static FRONT: AtomicIsize = AtomicIsize::new(0);

/// 0xRRGGBB as Windows counts a colour (0x00BBGGRR). Pure.
pub fn colorref(c: u32) -> u32 {
    (c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff)
}

/// A window with a frame of its own, on the desktop, and not one of Hull's.
fn framed(hwnd: HWND) -> bool {
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    has_frame(style) && crate::util::window_pid(hwnd) != std::process::id()
}

/// A title bar or a border to size it by, and no window inside another. Pure.
pub fn has_frame(style: u32) -> bool {
    style & WS_CHILD.0 == 0 && (style & WS_CAPTION.0 == WS_CAPTION.0 || style & WS_THICKFRAME.0 != 0)
}

fn attribute(hwnd: HWND, which: DWMWINDOWATTRIBUTE, colour: u32) {
    // A window of a program run as administrator refuses: it stays as it is.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, which, &colour as *const _ as *const _, 4);
    }
}

fn paint(hwnd: HWND, front: bool) {
    if !framed(hwnd) {
        return;
    }
    let c = |i: usize| COLOURS[i].load(Ordering::Relaxed);
    attribute(hwnd, BORDER, if front { c(2) } else { c(3) });
    attribute(hwnd, CAPTION, c(0));
    attribute(hwnd, TEXT, c(1));
}

fn every_window() -> Vec<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let v = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
        v.push(hwnd);
        BOOL(1)
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    all
}

fn paint_all() -> usize {
    let front = unsafe { GetForegroundWindow() };
    FRONT.store(front.0 as isize, Ordering::Relaxed);
    let all: Vec<HWND> = every_window().into_iter().filter(|h| framed(*h)).collect();
    for h in &all {
        paint(*h, *h == front);
    }
    all.len()
}

/// Every window's title bar and border as Windows would have them.
pub fn clear_frames() -> usize {
    let all: Vec<HWND> = every_window().into_iter().filter(|h| framed(*h)).collect();
    for h in &all {
        for a in [BORDER, CAPTION, TEXT] {
            attribute(*h, a, AS_IT_WAS);
        }
    }
    all.len()
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid() || !FRAMES.load(Ordering::Relaxed) {
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND {
        // The one that was in front gets the quiet border, this one the accent.
        let was = HWND(FRONT.swap(hwnd.0 as isize, Ordering::Relaxed) as *mut _);
        if was != hwnd && !was.is_invalid() && unsafe { IsWindow(Some(was)) }.as_bool() {
            paint(was, false);
        }
        paint(hwnd, true);
    } else {
        paint(hwnd, unsafe { GetForegroundWindow() } == hwnd);
    }
}

thread_local! {
    static HOOKS: std::cell::Cell<[isize; 2]> = const { std::cell::Cell::new([0; 2]) };
    static LAST: std::cell::RefCell<Option<Wanted>> = const { std::cell::RefCell::new(None) };
}

/// Title bars and borders on or off, on the thread that has the windows' messages (it hears of new windows there).
fn frames(w: &Wanted) {
    if w.windows {
        let p = Palette::of(w.background, w.foreground, w.accent);
        for (i, c) in [p.background, p.foreground, p.accent, p.border].into_iter().enumerate() {
            COLOURS[i].store(colorref(c), Ordering::Relaxed);
        }
        if !FRAMES.swap(true, Ordering::Relaxed) {
            // A window that shows, and the one that comes to the front. Hull's own are heard of too: the window that was in
            // front before one of them loses its accent.
            let hook = |event: u32| unsafe { SetWinEventHook(event, event, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT) }.0 as isize;
            HOOKS.set([hook(EVENT_OBJECT_SHOW), hook(EVENT_SYSTEM_FOREGROUND)]);
        }
        let n = paint_all();
        crate::log!("follow: title bars and borders of {n} windows in the theme's colours");
    } else if FRAMES.swap(false, Ordering::Relaxed) {
        unhook();
        let n = clear_frames();
        crate::log!("follow: title bars and borders of {n} windows as Windows has them");
    }
}

fn unhook() {
    for h in HOOKS.replace([0; 2]) {
        if h != 0 {
            unsafe {
                let _ = UnhookWinEvent(HWINEVENTHOOK(h as *mut _));
            }
        }
    }
}

// ---- Windows' own colours ----

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ACCENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent";
const DWM: &str = r"Software\Microsoft\Windows\DWM";
const DESKTOP: &str = r"Control Panel\Desktop";

/// What Hull changes of Windows' colours: remembered before the first change, written back after the last.
const KEPT: [(&str, &str); 9] = [
    (PERSONALIZE, "AppsUseLightTheme"),
    (PERSONALIZE, "SystemUsesLightTheme"),
    (ACCENT, "AccentColorMenu"),
    (ACCENT, "StartColorMenu"),
    (ACCENT, "AccentPalette"),
    (DWM, "AccentColor"),
    (DWM, "ColorizationColor"),
    (DWM, "ColorizationAfterglow"),
    (DESKTOP, "AutoColorization"),
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()).flatten()
}

/// The accent and the one for Start, as the registry and uxtheme have them: 0xffBBGGRR. Pure.
pub fn abgr(c: u32) -> u32 {
    0xff00_0000 | colorref(c)
}

/// The accent a little darker, as Windows keeps one for Start and for what is pressed. Pure.
pub fn darker(accent: u32) -> u32 {
    palette::mix(accent, 0x000000, 0.12)
}

/// The eight colours of `AccentPalette`: three lighter, the accent, three darker, and one Windows keeps for itself (as it
/// was). Each is red, green, blue and a zero. Pure.
pub fn shades(accent: u32, was: Option<&[u8]>) -> Vec<u8> {
    let all = [
        palette::mix(accent, 0xffffff, 0.6),
        palette::mix(accent, 0xffffff, 0.4),
        palette::mix(accent, 0xffffff, 0.2),
        accent,
        darker(accent),
        palette::mix(accent, 0x000000, 0.34),
        palette::mix(accent, 0x000000, 0.56),
    ];
    let mut out: Vec<u8> = all.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8, 0]).collect();
    match was {
        Some(w) if w.len() == 32 => out.extend_from_slice(&w[28..]),
        _ => out.extend_from_slice(&[0xf7, 0x63, 0x0c, 0x00]),
    }
    out
}

#[repr(C)]
#[derive(Default)]
struct Preference {
    start: u32,
    accent: u32,
}

fn by_number(dll: PCWSTR, n: usize) -> Option<unsafe extern "system" fn() -> isize> {
    unsafe { GetProcAddress(LoadLibraryW(dll).ok()?, PCSTR(n as *const u8)) }
}

/// The accent Windows goes by, asked of uxtheme (number 120). None: this Windows does not have it there, or it is something
/// else, as far as can be told: it answers, and with the accent the registry has.
pub fn preference() -> Option<(u32, u32)> {
    type Get = unsafe extern "system" fn(*mut Preference, i32) -> HRESULT;
    let get: Get = unsafe { std::mem::transmute(by_number(w!("uxtheme.dll"), 120)?) };
    let mut p = Preference::default();
    let ok = unsafe { get(&mut p, 0) }.is_ok() && p.accent >> 24 == 0xff && reg::number(ACCENT, "AccentColorMenu").is_none_or(|r| r == p.accent);
    ok.then_some((p.start, p.accent))
}

/// Sets it as Settings does (number 122): Windows works its shades out, keeps them, and tells every program. The shades are
/// Windows' own (lighter and darker ones of the same colour, as light as it wants an accent to be): what a program shows
/// is close to the theme's accent, not always the same.
fn set_preference(start: u32, accent: u32) -> bool {
    type Set = unsafe extern "system" fn(*const Preference, i32) -> HRESULT;
    if preference().is_none() {
        return false;
    }
    let Some(f) = by_number(w!("uxtheme.dll"), 122) else { return false };
    let set: Set = unsafe { std::mem::transmute(f) };
    unsafe { set(&Preference { start, accent }, 1) }.is_ok()
}

fn tell_programs() {
    let s = crate::util::wide("ImmersiveColorSet");
    let mut res = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(s.as_ptr() as isize), SMTO_ABORTIFHUNG, 200, Some(&mut res));
    }
}

/// What the window manager colours with: asked (number 127) and, where it did not follow the accent, told (131).
fn colorization(accent: u32) {
    type Get = unsafe extern "system" fn(*mut [u32; 7]) -> HRESULT;
    type Set = unsafe extern "system" fn(*const [u32; 7], u32) -> HRESULT;
    let (Some(get), Some(set)) = (by_number(w!("dwmapi.dll"), 127), by_number(w!("dwmapi.dll"), 131)) else { return };
    let (get, set): (Get, Set) = unsafe { (std::mem::transmute(get), std::mem::transmute(set)) };
    let mut now = [0u32; 7];
    if unsafe { get(&mut now) }.is_err() || now[0] & 0xff_ffff == accent {
        return;
    }
    (now[0], now[1]) = (now[0] & 0xff00_0000 | accent, now[1] & 0xff00_0000 | accent);
    let done = unsafe { set(&now, 0) }.is_ok();
    crate::log!("follow: the window manager had another colour: {}", if done { "told" } else { "it would not be told" });
}

fn set_accent(accent: u32) -> &'static str {
    // Windows takes the accent from the wallpaper when asked to: then it would take Hull's away again.
    if reg::number(DESKTOP, "AutoColorization") == Some(1) {
        reg::set_number(DESKTOP, "AutoColorization", 0);
    }
    let was = reg::get(HKEY_CURRENT_USER, ACCENT, "AccentPalette").map(|v| v.1);
    let glass = 0xc400_0000 | accent;
    reg::set_number(DWM, "AccentColor", abgr(accent));
    reg::set_number(DWM, "ColorizationColor", glass);
    reg::set_number(DWM, "ColorizationAfterglow", glass);
    let mut how = "as Settings does";
    let took = set_preference(abgr(darker(accent)), abgr(accent)) && {
        // It is kept a moment later.
        (0..12).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            reg::number(ACCENT, "AccentColorMenu") == Some(abgr(accent))
        })
    };
    if !took {
        // Programs started from now on read it there; those that run keep the accent they had.
        how = "in the registry";
        reg::set_number(ACCENT, "AccentColorMenu", abgr(accent));
        reg::set_number(ACCENT, "StartColorMenu", abgr(darker(accent)));
        reg::set(ACCENT, "AccentPalette", REG_BINARY.0, &shades(accent, was.as_deref()));
        tell_programs();
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    colorization(accent);
    how
}

fn light_now() -> (bool, bool) {
    let on = |name| reg::number(PERSONALIZE, name).unwrap_or(1) != 0;
    (on("AppsUseLightTheme"), on("SystemUsesLightTheme"))
}

fn take_windows(w: &Wanted, s: &mut State) {
    if !s.has("windows") {
        for (i, (key, name)) in KEPT.iter().enumerate() {
            let was = reg::get(HKEY_CURRENT_USER, key, name).map(|(kind, data)| format!("{kind}:{}", hex(&data))).unwrap_or_else(|| "-".into());
            s.set(&format!("was.{i}"), &was);
        }
        s.set("windows", "1");
        // Before anything is changed: if Hull ends in the middle, what was there is still known.
        s.save();
    }
    if let Some(light) = w.light
        && light_now() != (light, light)
    {
        super::status::set_dark_mode(!light);
    }
    let how = set_accent(w.accent);
    crate::log!("follow: Windows is {}, its accent #{:06x} ({how})", match w.light { Some(true) => "light", Some(false) => "dark", None => "light or dark as it was" }, w.accent);
}

fn give_windows_back(s: &mut State) {
    let mode = light_now();
    for (i, (key, name)) in KEPT.iter().enumerate() {
        let k = format!("was.{i}");
        match s.get(&k).and_then(|v| v.split_once(':')).and_then(|(kind, data)| Some((kind.parse::<u32>().ok()?, unhex(data)?))) {
            Some((kind, data)) => {
                reg::set(key, name, kind, &data);
            }
            // It was not there ("-"). Nothing remembered at all: left as it is.
            None if s.get(&k) == Some("-") => reg::delete(key, name),
            None => {}
        }
        s.remove(&k);
    }
    s.remove("windows");
    // Windows without an accent of the user's has its blue.
    let accent = reg::number(ACCENT, "AccentColorMenu").unwrap_or(0xffd4_7800);
    let start = reg::number(ACCENT, "StartColorMenu").unwrap_or(0xffc0_6700);
    if !set_preference(start, accent) || light_now() != mode {
        tell_programs();
    }
    crate::log!("follow: Windows' mode and accent are as they were before");
}

// ---- The other programs ----

/// What was chosen in one Terminal's settings, as it is remembered.
fn terminal_was(s: &State, key: &str) -> terminal::Was {
    let own = format!("{key}.profile.");
    terminal::Was {
        theme: s.get(&format!("{key}.theme")).map(str::to_string),
        scheme: s.get(&format!("{key}.scheme")).map(str::to_string),
        // "-": the profile had no colour scheme of its own.
        profiles: s.0.iter().filter_map(|(k, v)| Some((k.strip_prefix(&own)?.to_string(), (v != "-").then(|| v.clone())))).collect(),
    }
}

fn forget_terminal(s: &mut State, key: &str) {
    let below = format!("{key}.");
    s.0.retain(|k, _| k != key && !k.starts_with(&below));
}

fn terminals(w: &Wanted, p: &Palette, s: &mut State) {
    for (name, path) in terminal::files() {
        let key = format!("terminal.{name}");
        if !w.terminal && !s.has(&key) {
            continue;
        }
        let Some((text, mark)) = terminal::read(&path) else { continue };
        let mut was = terminal_was(s, &key);
        let next = if w.terminal {
            if !s.has(&key) {
                // Once, a copy of the file as it was.
                let _ = std::fs::create_dir_all(data());
                let _ = std::fs::copy(&path, data().join(format!("terminal-{name}-settings.json")));
            }
            // What the user has chosen, also what was chosen while Hull's were in.
            terminal::remember(&text, &mut was);
            forget_terminal(s, &key);
            s.set(&key, "1");
            for (part, v) in [("theme", &was.theme), ("scheme", &was.scheme)] {
                if let Some(v) = v {
                    s.set(&format!("{key}.{part}"), v);
                }
            }
            for (id, v) in &was.profiles {
                s.set(&format!("{key}.profile.{id}"), v.as_deref().unwrap_or("-"));
            }
            // Before the file is changed: if Hull ends in the middle, what was there is still known.
            s.save();
            terminal::themed(&text, p)
        } else {
            let t = terminal::plain(&text, &was);
            if t.is_some() {
                forget_terminal(s, &key);
            }
            t
        };
        match next {
            Some(t) if t == text => {}
            Some(t) => {
                let all = if mark { format!("\u{feff}{t}") } else { t };
                match crate::ui::config::write_whole(&path, &all) {
                    Ok(()) => crate::log!("follow: Windows Terminal ({name}): {}", if w.terminal { "the theme's colours" } else { "as it was" }),
                    Err(e) => crate::log!("follow: Windows Terminal ({name}): could not write its settings: {e}"),
                }
            }
            None => crate::log!("follow: Windows Terminal ({name}): its settings are not as Hull knows them: left alone"),
        }
    }
}

fn browsers(w: &Wanted, s: &mut State) {
    for b in &browser::ALL {
        let key = format!("browser.{}", b.id);
        if w.browser {
            if b.take(w.background, s.has(&key)) {
                s.set(&key, "1");
            }
        } else if s.has(&key) {
            b.give_back();
            s.remove(&key);
            crate::log!("follow: {} has its own theme again", b.name);
        }
    }
}

/// Where the theme's colours are written for anybody.
pub fn colours_file() -> PathBuf {
    crate::ui::config::path().with_file_name("colours.toml")
}

fn command(w: &Wanted, p: &Palette) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = std::process::Command::new("cmd");
    // As it would be typed: cmd takes the quotes round all of it off, and nothing else.
    c.raw_arg(format!("/S /C \"{}\"", w.run)).envs(p.env(&w.theme)).env("HULL_COLOURS", colours_file()).creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = colours_file().parent() {
        c.current_dir(dir);
    }
    match c.spawn() {
        Ok(_) => crate::log!("follow: the command for a change of colours was started"),
        Err(e) => crate::log!("follow: the command for a change of colours could not start: {e}"),
    }
}

fn hex3(w: &Wanted) -> String {
    format!("{:06x} {:06x} {:06x}", w.background, w.foreground, w.accent)
}

/// Every part that is asked for something new, on a thread that may wait.
fn work(w: &Wanted) {
    let p = Palette::of(w.background, w.foreground, w.accent);
    let file = colours_file();
    let text = p.to_toml(&w.theme);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&text)
        && file.parent().is_some_and(|d| d.is_dir())
        && let Err(e) = crate::ui::config::write_whole(&file, &text)
    {
        crate::log!("follow: could not write {}: {e}", file.display());
    }
    let mut s = State::load();
    let before = s.clone();

    let sign = if w.windows { format!("{} {:06x}", match w.light { Some(true) => "light", Some(false) => "dark", None => "-" }, w.accent) } else { String::new() };
    if s.due("windows", &sign) {
        if w.windows {
            take_windows(w, &mut s);
        } else if s.has("windows") {
            give_windows_back(&mut s);
        }
        s.done("windows", &sign);
    }
    // For the guard: title bars may be coloured, and stay so if Hull ends without a word.
    match w.windows {
        true => s.set("frames", "1"),
        false => s.remove("frames"),
    }

    let there: Vec<&str> = terminal::files().iter().map(|f| f.0).collect();
    let sign = if w.terminal { format!("{} {}", hex3(w), there.join(" ")) } else { String::new() };
    if s.due("terminal", &sign) {
        terminals(w, &p, &mut s);
        s.done("terminal", &sign);
    }

    // Which are installed, and which Windows lets Hull colour: allowed later, it is done then.
    let there: Vec<String> = browser::ALL.iter().filter(|b| b.path().is_some()).map(|b| format!("{}{}", b.id, if b.allowed() { "" } else { " (not allowed)" })).collect();
    let sign = if w.browser { format!("{:06x} {}", w.background, there.join(", ")) } else { String::new() };
    if s.due("browser", &sign) {
        browsers(w, &mut s);
        s.done("browser", &sign);
    }

    let sign = if w.run.trim().is_empty() { String::new() } else { format!("{} {} {}", hex3(w), w.theme, w.run) };
    if s.due("run", &sign) {
        if !sign.is_empty() {
            command(w, &p);
        }
        s.done("run", &sign);
    }
    if s != before {
        s.save();
    }
}

/// The newest of what is asked, and whether a thread is at it.
static NEXT: Mutex<(Option<Wanted>, bool)> = Mutex::new((None, false));

/// What the settings ask for now. On the thread with the windows' messages; what takes time is done on another, and only
/// the last of several asked close together (a colour being dragged).
pub fn sync(w: Wanted) {
    if LAST.with(|l| l.borrow().as_ref() == Some(&w)) {
        return;
    }
    frames(&w);
    LAST.set(Some(w.clone()));
    let Ok(mut next) = NEXT.lock() else { return };
    next.0 = Some(w);
    if next.1 {
        return;
    }
    next.1 = true;
    drop(next);
    let _ = std::thread::Builder::new().name("hull-follow".into()).spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(350));
            let w = {
                let Ok(mut next) = NEXT.lock() else { return };
                match next.0.take() {
                    Some(w) => w,
                    None => {
                        next.1 = false;
                        return;
                    }
                }
            };
            work(&w);
        }
    });
}

/// The same is asked again as if it were new (something outside the settings changed: a browser was allowed).
pub fn again() {
    LAST.set(None);
}

/// Hull ends: windows that come after would not be coloured, so none stays coloured. Windows' accent and the other
/// programs keep the theme, as a wallpaper would stay.
pub fn stop() {
    if FRAMES.swap(false, Ordering::Relaxed) {
        unhook();
        clear_frames();
    }
}

/// Hull ended without a word (the guard): title bars and borders as Windows has them, if they were Hull's.
pub fn frames_back() {
    if State::load().has("frames") {
        clear_frames();
    }
}

/// Everything given back (`hull --restore`, and before Hull is uninstalled). Says what was.
pub fn give_back() -> Vec<String> {
    let mut said = Vec::new();
    let mut s = State::load();
    let off = Wanted::default();
    let p = Palette::of(0, 0xffffff, 0xffffff);
    if s.has("frames") {
        clear_frames();
        s.remove("frames");
        said.push("title bars and borders are as Windows has them".into());
    }
    if s.has("windows") {
        give_windows_back(&mut s);
        said.push("Windows' light or dark and its accent are as they were".into());
    }
    if s.0.keys().any(|k| k.starts_with("terminal.")) {
        terminals(&off, &p, &mut s);
        said.push("Windows Terminal has the colours it had".into());
    }
    if s.0.keys().any(|k| k.starts_with("browser.")) {
        browsers(&off, &mut s);
        said.push("Brave and Chrome have their own themes".into());
    }
    // And what the user was allowed in their keys, with the keys.
    for b in &browser::ALL {
        b.forget();
    }
    for part in ["windows", "terminal", "browser", "run"] {
        s.done(part, "");
    }
    s.save();
    said
}

/// What is there, for `hull probe follow`: nothing is changed.
pub fn report() -> String {
    let mut o = String::new();
    let c = crate::ui::config::read_file();
    o += &format!("settings: windows {}, terminal {}, browser {}, run {:?}\n", c.follow_windows, c.follow_terminal, c.follow_browser, c.follow_run);
    let (apps, system) = light_now();
    o += &format!("Windows: apps {}, system {}\n", if apps { "light" } else { "dark" }, if system { "light" } else { "dark" });
    for (key, name) in KEPT.iter().skip(2) {
        let v = reg::get(HKEY_CURRENT_USER, key, name);
        let shown = match &v {
            Some((k, d)) if *k == REG_DWORD.0 && d.len() == 4 => format!("{:08x}", u32::from_le_bytes([d[0], d[1], d[2], d[3]])),
            Some((_, d)) => hex(d),
            None => "not there".into(),
        };
        o += &format!("  {name}: {shown}\n");
    }
    o += &match preference() {
        Some((start, accent)) => format!("uxtheme says: accent {accent:08x}, start {start:08x} (the accent can be set as Settings does)\n"),
        None => "uxtheme does not answer as expected: the accent would be set in the registry\n".into(),
    };
    o += &format!("windows with a frame: {}\n", every_window().into_iter().filter(|h| framed(*h)).count());
    let files = terminal::files();
    if files.is_empty() {
        o += "Windows Terminal: no settings found\n";
    }
    for (name, path) in files {
        let state = match terminal::read(&path) {
            Some((t, _)) if !super::jsonc::whole(&t) => "not as Hull knows them".to_string(),
            Some((t, _)) => format!("theme {}, colour scheme {}", super::jsonc::get(&t, &["theme"]).unwrap_or("not set"), super::jsonc::get(&t, &["profiles", "defaults", "colorScheme"]).unwrap_or("not set")),
            None => "cannot be read".into(),
        };
        o += &format!("Windows Terminal ({name}): {}: {state}\n", path.display());
    }
    for b in &browser::ALL {
        o += &match b.path() {
            Some(p) => format!("{}: {p}: colour by policy {}, {}\n", b.name, b.colour().unwrap_or_else(|| "not set".into()), if b.allowed() { "Hull may write it" } else { "Windows does not let Hull write it yet (Settings, Look: Allow)" }),
            None => format!("{}: not installed\n", b.name),
        };
    }
    o += &format!("colours file: {}{}\n", colours_file().display(), if colours_file().is_file() { "" } else { " (not written yet)" });
    let s = State::load();
    o += &format!("remembered in {}: {}\n", data().join("follow").display(), if s.0.is_empty() { "nothing" } else { "" });
    for (k, v) in &s.0 {
        o += &format!("  {k} = {v}\n");
    }
    o
}

// ---- Tried on this PC ----

/// The colour in the middle of a window's title bar, as the window manager draws it.
fn title_bar(hwnd: HWND) -> Option<u32> {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    unsafe {
        let mut rc = windows::Win32::Foundation::RECT::default();
        GetWindowRect(hwnd, &mut rc).ok()?;
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(2)).as_bool();
        let c = GetPixel(mem, w / 2, 12);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        ok.then(|| colorref(c.0))
    }
}

/// `hull selftest follow`: each part done for a moment on this PC and undone, with what was found. Windows' accent is
/// another one for a moment (`hold` milliseconds) and Terminal's settings are written twice; `browser` gives Brave or Chrome
/// the policy for a moment too. Not while something follows the theme already: what was there before is that, not the user's.
pub fn try_out(browser: bool, hold: u64) -> Vec<(String, bool, String)> {
    let mut said: Vec<(String, bool, String)> = Vec::new();
    if !State::load().0.is_empty() {
        return vec![("not run".into(), false, "something follows the theme now: switch it off or run `hull --restore` first".into())];
    }
    let (bg, fg, accent) = (0x0c1821, 0xdfebf1, 0x62c6e3);
    let p = Palette::of(bg, fg, accent);
    let wait = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));

    // A window of another program, opened for this.
    if let Ok(mut about) = std::process::Command::new("winver.exe").spawn() {
        let mut found = None;
        for _ in 0..50 {
            wait(100);
            found = every_window().into_iter().find(|h| crate::util::window_pid(*h) == about.id() && unsafe { IsWindowVisible(*h) }.as_bool() && framed(*h));
            if found.is_some() {
                break;
            }
        }
        match found {
            Some(h) => {
                wait(300);
                let before = title_bar(h);
                for (i, c) in [p.background, p.foreground, p.accent, p.border].into_iter().enumerate() {
                    COLOURS[i].store(colorref(c), Ordering::Relaxed);
                }
                paint(h, true);
                wait(300);
                let painted = title_bar(h);
                said.push(("a title bar takes the background".into(), painted == Some(bg), format!("{before:06x?} became {painted:06x?}, asked for {bg:06x}")));
                for a in [BORDER, CAPTION, TEXT] {
                    attribute(h, a, AS_IT_WAS);
                }
                wait(300);
                let after = title_bar(h);
                said.push(("and is given back".into(), after == before && after != Some(bg), format!("{after:06x?}")));
            }
            None => said.push(("a title bar takes the background".into(), false, "the window to try it on did not open".into())),
        }
        let _ = about.kill();
    }

    // As Hull does it: every window that is there, and one that opens afterwards, which is heard of.
    frames(&Wanted { windows: true, background: bg, foreground: fg, accent, ..Default::default() });
    if let Ok(mut about) = std::process::Command::new("winver.exe").spawn() {
        let mut seen = (None, None);
        for _ in 0..100 {
            // What Windows tells of windows comes with this thread's messages.
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    DispatchMessageW(&m);
                }
            }
            wait(50);
            seen.0 = every_window().into_iter().find(|h| crate::util::window_pid(*h) == about.id() && unsafe { IsWindowVisible(*h) }.as_bool() && framed(*h));
            seen.1 = seen.0.and_then(title_bar);
            if seen.1 == Some(bg) {
                break;
            }
        }
        said.push(("a window that opens is coloured without being asked".into(), seen.1 == Some(bg), format!("{:06x?}", seen.1)));
        frames(&Wanted::default());
        wait(300);
        let after = seen.0.and_then(title_bar);
        said.push(("and all are given back when it is switched off".into(), after.is_some() && after != Some(bg), format!("{after:06x?}")));
        let _ = about.kill();
    }
    frames(&Wanted::default());

    // Windows' accent, and back.
    let read = || KEPT.iter().map(|(key, name)| reg::get(HKEY_CURRENT_USER, key, name)).collect::<Vec<_>>();
    let before = read();
    let mut s = State::default();
    take_windows(&Wanted { windows: true, accent, background: bg, foreground: fg, ..Default::default() }, &mut s);
    let kept = reg::number(ACCENT, "AccentColorMenu");
    said.push(("Windows keeps the accent".into(), kept == Some(abgr(accent)), format!("{:08x?}, asked for {:08x}", kept, abgr(accent))));
    let told = preference().map(|p| p.1);
    said.push(("and goes by it".into(), told == Some(abgr(accent)), format!("uxtheme says {told:08x?}")));
    // Windows works them out itself: the same colour, lighter and darker, as light as it wants an accent to be.
    let shades = reg::get(HKEY_CURRENT_USER, ACCENT, "AccentPalette").map(|v| v.1);
    said.push(("with shades it worked out".into(), shades.is_some() && shades != before[4].as_ref().map(|v| v.1.clone()), shades.map(|s| hex(&s)).unwrap_or_default()));
    wait(hold);
    give_windows_back(&mut s);
    wait(800);
    let after = read();
    let other: Vec<String> = KEPT.iter().zip(before.iter().zip(&after)).filter(|(_, (b, a))| b != a).map(|(k, (b, a))| format!("{}: {:?} was {:?}", k.1, a.as_ref().map(|v| hex(&v.1)), b.as_ref().map(|v| hex(&v.1)))).collect();
    said.push(("Windows' colours are as they were".into(), other.is_empty(), other.join("; ")));

    // Terminal's settings, and back to the letter.
    for (name, path) in terminal::files() {
        let Ok(before) = std::fs::read(&path) else { continue };
        let on = Wanted { terminal: true, ..Default::default() };
        terminals(&on, &p, &mut s);
        let with = terminal::read(&path).map(|t| t.0).unwrap_or_default();
        let chosen = super::jsonc::get(&with, &["theme"]) == Some("\"Hull\"") && with.contains(&format!("\"background\": \"#{bg:06X}\""));
        said.push((format!("Windows Terminal ({name}) has the theme"), chosen, format!("theme {:?}", super::jsonc::get(&with, &["theme"]))));
        wait(hold);
        terminals(&Wanted::default(), &p, &mut s);
        let after = std::fs::read(&path).unwrap_or_default();
        said.push((format!("Windows Terminal ({name}) is as it was"), after == before, format!("{} bytes, {} before", after.len(), before.len())));
        if after != before {
            // What it was, whatever went wrong.
            let _ = std::fs::write(&path, &before);
        }
    }

    // The whole way, as the settings ask for it: asked, done on the other thread, remembered, and undone the same way.
    {
        let said_file = std::env::temp_dir().join(format!("hull-follow-{}.txt", std::process::id()));
        let had_colours = colours_file().is_file();
        let before: Vec<Option<Vec<u8>>> = terminal::files().iter().map(|f| std::fs::read(&f.1).ok()).collect();
        let on = Wanted { terminal: true, run: format!("echo %HULL_THEME% %HULL_ACCENT% %HULL_BRIGHT_WHITE%> \"{}\"", said_file.display()), theme: "harbour".into(), light: Some(false), background: bg, foreground: fg, accent, ..Default::default() };
        let settled = |part: &str, sign_there: bool| (0..80).any(|_| {
            wait(100);
            State::load().has(&format!("applied.{part}")) == sign_there && NEXT.lock().is_ok_and(|n| !n.1)
        });
        sync(on);
        let done = settled("run", true);
        let s = State::load();
        let themed = terminal::files().iter().all(|f| terminal::read(&f.1).is_some_and(|t| t.0.contains(&format!("\"background\": \"#{bg:06X}\""))));
        said.push(("asked as the settings ask: Terminal follows and it is remembered".into(), done && themed && (terminal::files().is_empty() || s.has("applied.terminal")), s.written().lines().filter(|l| l.starts_with("applied.")).collect::<Vec<_>>().join("; ")));
        wait(600);
        let told = std::fs::read_to_string(&said_file).unwrap_or_default();
        said.push(("the command is started with the colours".into(), told.trim() == format!("harbour #{accent:06x} #{fg:06x}"), told.trim().to_string()));
        let file = std::fs::read_to_string(colours_file()).unwrap_or_default();
        said.push(("the colours are written for other programs".into(), file.contains(&format!("accent = \"#{accent:06x}\"")) && file.contains("bright_white = "), colours_file().display().to_string()));
        sync(Wanted::default());
        let undone = settled("terminal", false);
        let after: Vec<Option<Vec<u8>>> = terminal::files().iter().map(|f| std::fs::read(&f.1).ok()).collect();
        said.push(("switched off, all of it is as it was and nothing is remembered".into(), undone && after == before && State::load().0.is_empty(), State::load().written().replace('\n', "; ")));
        let _ = std::fs::remove_file(&said_file);
        if !had_colours {
            let _ = std::fs::remove_file(colours_file());
        }
    }

    if browser {
        for b in browser::ALL.iter().filter(|b| b.path().is_some()) {
            if b.colour().is_some() || !b.allowed() {
                said.push((format!("{} takes the colour", b.name), false, if b.allowed() { "it has a colour by policy already: not tried" } else { "Windows has to allow it once (Settings, Look: Allow): not tried" }.into()));
                continue;
            }
            let took = b.take(bg, false);
            said.push((format!("{} takes the colour", b.name), took && b.colour() == Some(browser::written(bg)), format!("{:?}", b.colour())));
            wait(hold.max(2500));
            b.give_back();
            said.push((format!("{} is as it was", b.name), b.colour().is_none(), format!("{:?}", b.colour())));
        }
    }
    State::default().save();
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_as_windows_counts_them() {
        assert_eq!(colorref(0x0c1821), 0x0021_180c);
        assert_eq!(abgr(0x0078d4), 0xffd4_7800);
        let s = shades(0x0078d4, None);
        assert_eq!(s.len(), 32);
        assert_eq!(&s[12..16], &[0x00, 0x78, 0xd4, 0x00]);
        assert!(s[0] > s[4] && s[4] > s[8] && s[18] > s[22] && s[22] > s[26], "lighter to darker: {}", hex(&s));
        // Windows' eighth stays its own.
        let mut was = vec![0u8; 32];
        was[28..].copy_from_slice(&[1, 2, 3, 0]);
        assert_eq!(&shades(0x0078d4, Some(&was))[28..], &[1, 2, 3, 0]);
        assert_eq!(unhex(&hex(&s)), Some(s));
        assert_eq!(unhex("0g"), None);
    }

    #[test]
    fn windows_with_a_frame() {
        let (caption, thick, child, popup) = (WS_CAPTION.0, WS_THICKFRAME.0, WS_CHILD.0, WS_POPUP.0);
        assert!(has_frame(caption | thick) && has_frame(caption) && has_frame(popup | thick));
        // A menu or a tip, a border alone, a window inside another.
        assert!(!has_frame(popup) && !has_frame(WS_BORDER.0) && !has_frame(child | caption));
    }

    #[test]
    fn what_is_remembered_reads_back() {
        let mut s = State::default();
        s.set("terminal.store.theme", "{\r\n    \"dark\": \"a\\\\b\",\n}");
        s.set("windows", "1");
        s.done("windows", "dark 62c6e3");
        assert!(!s.due("windows", "dark 62c6e3") && s.due("windows", "light 62c6e3") && s.due("terminal", "x") && !s.due("terminal", ""));
        assert_eq!(s.written().lines().count(), 3);
        assert_eq!(State::parse(&s.written()), s);
        s.done("windows", "");
        assert!(!s.has("applied.windows"));
    }
}
