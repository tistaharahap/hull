//! The keyboard layer: Alt+Tab and the Win-key shortcuts, through one low-level keyboard hook (`WH_KEYBOARD_LL`).
//!
//! Beside Explorer this is the only way to take these keys: Explorer has registered them, so `RegisterHotKey` fails. In Shell
//! mode it is also the only way to see a TAP of the Win key alone. Rules taken from RustyFiles' `shell-keys.md`:
//!
//! - The Win key, Alt and the modifiers are NEVER swallowed, so none can get stuck down. Only the key of a chord that Hull
//!   handles (Tab under Alt, E under Win, ...) is swallowed, with its repeats and its release.
//! - Windows opens Start when Win is released with no other key seen, and an app opens its menu when Alt is released alone. A
//!   swallowed chord key would make both happen, so before such a release Hull sends one press and release of an unassigned
//!   key (`0xE8`, the "mask key").
//! - What happens on the lock screen, at a "run as administrator" question or after Ctrl+Alt+Del is not heard: Win+L goes
//!   down here and comes up there. So what Hull believes to be held is checked against the keyboard itself when Windows is
//!   unlocked, and before the first key after a while without any.
//! - Injected keys (other programs' `SendInput`, including our own mask) pass untouched.
//! - The app switcher's shortcut (Win+Tab under the Omarchy keys) is no plain chord: while the Win, Alt or Ctrl of it stays
//!   down the switcher stays open and the keys are the switcher's, as under Alt+Tab. Letting go picks.
//! - The callback does nothing slow: no allocation, no lock, no logging, no COM. It decides, posts one message, and returns.
//!   Windows silently removes a hook that is too slow.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const VK_TAB_: u32 = 0x09;
/// The key above Tab (` and ~).
pub const VK_TILDE_: u32 = 0xC0;
pub const VK_ESC_: u32 = 0x1B;
pub const VK_SPACE_: u32 = 0x20;
pub const VK_ENTER_: u32 = 0x0D;
pub const VK_LWIN_: u32 = 0x5B;
pub const VK_RWIN_: u32 = 0x5C;
pub const VK_ALT_: u32 = 0x12;
pub const VK_LALT_: u32 = 0xA4;
pub const VK_RALT_: u32 = 0xA5;
pub const VK_LSHIFT_: u32 = 0xA0;
pub const VK_RSHIFT_: u32 = 0xA1;
pub const VK_SHIFT_: u32 = 0x10;
pub const VK_CONTROL_: u32 = 0x11;
pub const VK_LCONTROL_: u32 = 0xA2;
pub const VK_RCONTROL_: u32 = 0xA3;
pub const MASK_KEY: u16 = 0xE8;
/// `dwExtraInfo` of the input `hull selftest` sends. Accepted as if typed only while a self-test runs; every other injected
/// key still passes untouched.
pub const TEST_MARK: usize = 0x4855_4C4C;
static ACCEPT_TEST: AtomicBool = AtomicBool::new(false);

pub fn accept_test_input(on: bool) {
    ACCEPT_TEST.store(on, Ordering::SeqCst);
}

/// What the layer tells the UI thread (as `wParam` kind + `lParam` value of the posted message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    /// The Win key was tapped alone.
    WinTap,
    /// A shortcut: modifiers and key in one number (see `ui::commands`).
    Chord(u32),
    /// Settings is listening for a new shortcut: this was pressed.
    Recorded(u32),
    /// Alt+Tab (or Alt+Shift+Tab when `true`): open the switcher, or move in it.
    SwitchNext(bool),
    /// Alt+` (or Alt+~ when `true`): the same, with only the windows of the app in front.
    SwitchApp(bool),
    /// The app switcher's own shortcut, held (`true`: with Shift, or the key above Tab): open it with one icon for each
    /// app, whatever desktop its windows are on, or move in it.
    Apps(bool),
    /// An arrow while the switcher is open.
    SwitchArrow(u32),
    /// A letter, a digit, Space, Backspace or Delete while the switcher is open: it narrows the windows, picks one by its
    /// number, or closes one.
    SwitchType(u32),
    /// What held the switcher open was let go of (Alt; the app switcher's Win), or Enter: pick what is chosen.
    SwitchCommit,
    /// Esc: close the switcher without switching.
    SwitchCancel,
    /// A volume or media key (VK_VOLUME_MUTE..VK_MEDIA_PLAY_PAUSE), taken so Windows shows no pop-up of its own.
    Media(u32),
    /// Space on a file in File Explorer: show it, or put away what shows.
    Look,
    /// Esc while a file shows: put it away.
    LookAway,
    /// Another key went to File Explorer while a file shows: another one may be selected now.
    LookMoved,
}

impl Out {
    pub fn encode(self) -> (usize, isize) {
        match self {
            Out::WinTap => (1, 0),
            Out::Chord(c) => (2, c as isize),
            Out::Recorded(c) => (8, c as isize),
            Out::SwitchNext(back) => (3, back as isize),
            Out::SwitchApp(back) => (9, back as isize),
            Out::SwitchArrow(vk) => (4, vk as isize),
            Out::SwitchType(vk) => (10, vk as isize),
            Out::SwitchCommit => (5, 0),
            Out::SwitchCancel => (6, 0),
            Out::Media(vk) => (7, vk as isize),
            Out::Look => (11, 0),
            Out::LookAway => (12, 0),
            Out::LookMoved => (13, 0),
            Out::Apps(back) => (14, back as isize),
        }
    }

    pub fn decode(kind: usize, v: isize) -> Option<Out> {
        Some(match kind {
            1 => Out::WinTap,
            2 => Out::Chord(v as u32),
            8 => Out::Recorded(v as u32),
            3 => Out::SwitchNext(v != 0),
            9 => Out::SwitchApp(v != 0),
            4 => Out::SwitchArrow(v as u32),
            10 => Out::SwitchType(v as u32),
            5 => Out::SwitchCommit,
            6 => Out::SwitchCancel,
            7 => Out::Media(v as u32),
            11 => Out::Look,
            12 => Out::LookAway,
            13 => Out::LookMoved,
            14 => Out::Apps(v != 0),
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub alt_tab: bool,
    pub win_keys: bool,
    /// Take the volume and media keys (Hull changes the volume and shows its island).
    pub media_keys: bool,
    /// The keyboard is on the files of a File Explorer window, and nothing is being typed there: Space would show the
    /// file it is pressed on (the hook finds out, for the keys that it matters to).
    pub on_files: bool,
    /// A file shows.
    pub looking: bool,
    /// The shortcuts of the app switcher (0: none). While what is held of one stays down, the switcher stays open.
    pub apps: [u32; MOST_APPS],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    win_down: bool,
    /// Another key went down while Win was held: the release is not a tap.
    win_chord: bool,
    alt_down: bool,
    shift_down: bool,
    ctrl_down: bool,
    switcher: bool,
    /// What holds the switcher open (ALT, WIN, CTRL): letting go of one of them picks.
    hold: u32,
    /// The key that opened the app switcher and moves on in it (0: Alt+Tab opened it, with the windows).
    key: u32,
    /// The mask was already sent for this Win or Alt hold.
    masked: bool,
    /// A shortcut with Alt was swallowed: its release must not open the app's menu.
    mask_alt: bool,
    /// A key whose press was swallowed: its repeats and release are swallowed too.
    swallowed: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Action {
    pub swallow: bool,
    pub post: Option<Out>,
    /// Send the mask key before this event goes on.
    pub mask: bool,
}

/// Keys that say something to the open switcher: letters, digits (also the number pad's), the marks beside them, Space,
/// Backspace and Delete.
fn types(vk: u32) -> bool {
    matches!(vk, 0x08 | 0x20 | 0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x69 | 0xBA..=0xBF | 0xDB..=0xDF | 0xE2)
}

fn is_win(vk: u32) -> bool {
    vk == VK_LWIN_ || vk == VK_RWIN_
}
fn is_alt(vk: u32) -> bool {
    vk == VK_ALT_ || vk == VK_LALT_ || vk == VK_RALT_
}
fn is_shift(vk: u32) -> bool {
    vk == VK_SHIFT_ || vk == VK_LSHIFT_ || vk == VK_RSHIFT_
}
fn is_ctrl(vk: u32) -> bool {
    vk == VK_CONTROL_ || vk == VK_LCONTROL_ || vk == VK_RCONTROL_
}

/// The shortcuts in use (modifiers in the high word, the key in the low), read by the hook without a lock. Room for a
/// whole key set and the user's own on top (`ui::commands::bindings` is tested to fit).
static CHORDS: [AtomicU32; MOST_CHORDS] = [const { AtomicU32::new(0) }; MOST_CHORDS];
pub const MOST_CHORDS: usize = 512;
/// The shortcuts of the app switcher among them. One more than these would be a plain shortcut, which holds nothing open.
pub const MOST_APPS: usize = 4;
static APPS: [AtomicU32; MOST_APPS] = [const { AtomicU32::new(0) }; MOST_APPS];

/// Sets the shortcuts that open the app switcher and hold it open.
pub fn set_apps(v: &[u32]) {
    for (i, slot) in APPS.iter().enumerate() {
        slot.store(v.get(i).copied().unwrap_or(0), Ordering::Relaxed);
    }
}
/// Settings is listening for a new shortcut.
static RECORDING: AtomicBool = AtomicBool::new(false);

/// Sets the shortcuts Hull takes.
pub fn set_chords(v: &[u32]) {
    for (i, slot) in CHORDS.iter().enumerate() {
        slot.store(v.get(i).copied().unwrap_or(0), Ordering::Relaxed);
    }
}

fn is_chord(c: u32) -> bool {
    CHORDS.iter().take_while(|x| x.load(Ordering::Relaxed) != 0).any(|x| x.load(Ordering::Relaxed) == c)
}

/// Hands the next shortcut pressed to Settings instead of running it.
pub fn record(on: bool) {
    RECORDING.store(on, Ordering::SeqCst);
}

/// Whether the hook is there to hear a shortcut being recorded.
pub fn running() -> bool {
    HOOK_THREAD.load(Ordering::SeqCst) != 0
}

pub const ALT: u32 = 1 << 16;
pub const CTRL: u32 = 2 << 16;
pub const SHIFT: u32 = 4 << 16;
pub const WIN: u32 = 8 << 16;

/// Volume mute, down, up; next, previous, stop, play/pause.
pub fn is_media(vk: u32) -> bool {
    (0xAD..=0xB3).contains(&vk)
}

/// One key event through the layer. Pure: the whole behaviour is tested without a hook.
/// `taken`: whether a chord is one of Hull's shortcuts; `recording`: Settings wants the next one.
pub fn step(mut s: State, vk: u32, down: bool, injected: bool, cfg: Config, recording: bool, taken: impl Fn(u32) -> bool) -> (State, Action) {
    let mut a = Action::default();
    if injected {
        return (s, a);
    }
    // Volume and media keys: every press (and auto-repeat) is Hull's, and no release reaches Windows either.
    if cfg.media_keys && is_media(vk) {
        a.swallow = true;
        if down {
            a.post = Some(Out::Media(vk));
        }
        return (s, a);
    }
    // A key we swallowed the press of: swallow its repeats and its release.
    if s.swallowed == Some(vk) {
        a.swallow = true;
        if !down {
            s.swallowed = None;
        }
        return (s, a);
    }
    if is_win(vk) {
        if down {
            if !s.win_down {
                s.win_down = true;
                s.win_chord = s.alt_down || s.ctrl_down || s.shift_down;
                s.masked = false;
            }
        } else {
            if s.switcher && s.hold & WIN != 0 {
                s.shut();
                a.post = Some(Out::SwitchCommit);
                a.mask = true;
            } else if s.win_down && !s.win_chord && recording {
                a.post = Some(Out::Recorded(WIN));
                a.mask = true;
            } else if s.win_down && !s.win_chord && cfg.win_keys && taken(WIN) {
                a.post = Some(Out::WinTap);
                a.mask = true;
            } else if s.win_down && s.masked {
                // The chord's key never reached Windows: mask again so Start stays closed.
                a.mask = true;
            }
            s.win_down = false;
            s.win_chord = false;
            s.masked = false;
        }
        return (s, a);
    }
    if is_shift(vk) {
        s.shift_down = down;
        if s.win_down && down {
            s.win_chord = true;
        }
        return (s, a);
    }
    if is_ctrl(vk) {
        s.ctrl_down = down;
        if s.win_down && down {
            s.win_chord = true;
        }
        if !down && s.switcher && s.hold & CTRL != 0 {
            s.shut();
            a.post = Some(Out::SwitchCommit);
        }
        return (s, a);
    }
    if is_alt(vk) {
        if down {
            if !s.alt_down {
                s.masked = false;
            }
            s.alt_down = true;
            if s.win_down {
                s.win_chord = true;
            }
        } else {
            s.alt_down = false;
            if s.switcher && s.hold & ALT != 0 {
                s.shut();
                a.post = Some(Out::SwitchCommit);
                a.mask = true;
            }
            a.mask |= s.mask_alt;
            s.mask_alt = false;
        }
        return (s, a);
    }
    // Any other key.
    if s.win_down && down {
        s.win_chord = true;
    }
    // The app switcher. Its shortcut opens it, and it stays open while the Win, Alt or Ctrl of that shortcut is held: the
    // same key moves on, and goes back with Shift, as the key above Tab does.
    if down && !recording && (cfg.win_keys || !s.win_down) {
        let held = if s.win_down { WIN } else { 0 } | if s.ctrl_down { CTRL } else { 0 } | if s.alt_down { ALT } else { 0 };
        let shift = if s.shift_down { SHIFT } else { 0 };
        let is = |c: u32| cfg.apps.contains(&c);
        let moves = s.switcher && s.key != 0 && (vk == s.key || vk == VK_TILDE_);
        // With Shift it opens going back, unless that is a shortcut of its own.
        let back = shift != 0 && !is(held | shift | vk) && is(held | vk) && !taken(held | shift | vk);
        let opens = !s.switcher && held != 0 && (is(held | shift | vk) || back);
        if moves || opens {
            a.post = Some(Out::Apps(if moves { s.shift_down || vk != s.key } else { back }));
            if opens {
                (s.switcher, s.hold, s.key) = (true, held, vk);
                s.masked = s.win_down;
                s.mask_alt = s.alt_down;
            }
            s.swallowed = Some(vk);
            a.swallow = true;
            return (s, a);
        }
    }
    if down && !s.switcher {
        let mods = if s.win_down { WIN } else { 0 } | if s.ctrl_down { CTRL } else { 0 } | if s.alt_down { ALT } else { 0 } | if s.shift_down { SHIFT } else { 0 };
        // With the Windows keys left to Windows, its chords are too.
        let ours = (cfg.win_keys || !s.win_down) && taken(mods | vk);
        if recording || ours {
            a.swallow = true;
            a.post = Some(if recording { Out::Recorded(mods | vk) } else { Out::Chord(mods | vk) });
            s.swallowed = Some(vk);
            s.masked = s.win_down;
            s.mask_alt = s.alt_down;
            return (s, a);
        }
    }
    // The quick look. Space alone on a file shows it, and puts it away again, as Esc does. Any other key is File
    // Explorer's still, and may select another file.
    if cfg.on_files && down && !s.switcher && !s.win_down && !s.alt_down {
        let alone = !s.ctrl_down && !s.shift_down;
        if alone && (vk == VK_SPACE_ || cfg.looking && vk == VK_ESC_) {
            a.swallow = true;
            a.post = Some(if vk == VK_SPACE_ { Out::Look } else { Out::LookAway });
            s.swallowed = Some(vk);
        } else if cfg.looking {
            a.post = Some(Out::LookMoved);
        }
        return (s, a);
    }
    if cfg.alt_tab && s.alt_down && !s.win_down && !s.ctrl_down && (vk == VK_TAB_ || vk == VK_TILDE_) && down {
        (s.switcher, s.hold, s.key) = (true, ALT, 0);
        s.swallowed = Some(vk);
        a.swallow = true;
        a.post = Some(if vk == VK_TAB_ { Out::SwitchNext(s.shift_down) } else { Out::SwitchApp(s.shift_down) });
        return (s, a);
    }
    if s.switcher && down {
        match vk {
            VK_ESC_ => {
                s.shut();
                s.swallowed = Some(vk);
                a.swallow = true;
                a.post = Some(Out::SwitchCancel);
                // Alt is still down: letting go of it opens no menu.
                s.mask_alt = s.alt_down;
            }
            VK_ENTER_ => {
                s.shut();
                s.swallowed = Some(vk);
                a.swallow = true;
                a.post = Some(Out::SwitchCommit);
                s.mask_alt = s.alt_down;
            }
            0x25..=0x28 => {
                s.swallowed = Some(vk);
                a.swallow = true;
                a.post = Some(Out::SwitchArrow(vk));
            }
            _ if types(vk) => {
                s.swallowed = Some(vk);
                a.swallow = true;
                a.post = Some(Out::SwitchType(vk));
            }
            _ => {}
        }
    }
    (s, a)
}

/// How long without a key before what is believed to be held is checked (ms). A key that is held repeats after at most a
/// second.
const QUIET: u32 = 1500;

impl State {
    /// Whether anything is believed to be held: only then is there something to check.
    fn holds(&self) -> bool {
        self.win_down || self.alt_down || self.shift_down || self.ctrl_down || self.switcher || self.swallowed.is_some()
    }

    /// The switcher is closed: nothing holds it open any more.
    fn shut(&mut self) {
        (self.switcher, self.hold, self.key) = (false, 0, 0);
    }

    /// Whether all that holds the switcher open is still down.
    fn holding(&self) -> bool {
        (self.hold & ALT == 0 || self.alt_down) && (self.hold & WIN == 0 || self.win_down) && (self.hold & CTRL == 0 || self.ctrl_down)
    }
}

/// What is really held, after a time Hull heard nothing: a key let go of meanwhile is let go of here too, and a switcher
/// without the key that held it open closes. `held`: whether a key is down now. Pure.
pub fn resync(mut s: State, held: impl Fn(u32) -> bool) -> (State, Option<Out>) {
    if !held(VK_LWIN_) && !held(VK_RWIN_) {
        (s.win_down, s.win_chord, s.masked) = (false, false, false);
    }
    s.shift_down &= held(VK_SHIFT_);
    s.ctrl_down &= held(VK_CONTROL_);
    s.swallowed = None;
    if s.alt_down && !held(VK_ALT_) {
        s.alt_down = false;
        s.mask_alt = false;
        s.masked = false;
    }
    let left_open = s.switcher && !s.holding();
    if left_open {
        s.shut();
    }
    (s, left_open.then_some(Out::SwitchCancel))
}

// --- The hook itself ---------------------------------------------------------------------------------------------------

static TARGET: AtomicIsize = AtomicIsize::new(0);
static TARGET_MSG: AtomicU32 = AtomicU32::new(0);
static ALT_TAB: AtomicBool = AtomicBool::new(false);
static WIN_KEYS: AtomicBool = AtomicBool::new(false);
static MEDIA_KEYS: AtomicBool = AtomicBool::new(false);
/// Space shows the file it is pressed on in File Explorer (the setting), and one shows now.
static QUICK_LOOK: AtomicBool = AtomicBool::new(false);
static LOOKING: AtomicBool = AtomicBool::new(false);
/// A name typed in a list of files selects the file: for this long after a letter, Space is part of the name (ms).
const TYPING: u32 = 1000;

/// Whether Space on a file in File Explorer is Hull's.
pub fn set_quick_look(on: bool) {
    QUICK_LOOK.store(on, Ordering::SeqCst);
}

/// Whether a file shows: Esc puts it away, and other keys are told of.
pub fn set_looking(on: bool) {
    LOOKING.store(on, Ordering::SeqCst);
}

/// A key that writes something: a letter, a digit, a sign.
fn writes(vk: u32) -> bool {
    matches!(vk, 0x30..=0x5A | 0x60..=0x6F | 0xBA..=0xE2)
}
/// Decide and log, but swallow, send and post nothing (a first try on a new machine).
static DRY_RUN: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Only the hook thread touches it.
    static STATE: Cell<State> = Cell::new(State::default());
    /// When the last key came (the hook's own clock, in ms).
    static LAST: Cell<u32> = const { Cell::new(0) };
    /// When a key that writes something last went down with no Ctrl, Alt or Win held.
    static WROTE: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Asks the hook's thread to look at what is really held.
const WM_CHECK: u32 = WM_APP + 1;

/// Windows was unlocked, or another of its own screens went: keys were let go of unheard.
pub fn check_held() {
    let tid = HOOK_THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_CHECK, WPARAM(0), LPARAM(0));
        }
    }
}

/// On the hook's thread. Windows calls the hook before it notes the key itself, so this is how things were before it.
fn check() {
    let heard = HELD.load(Ordering::Relaxed);
    HELD.store((0..MODS.len()).filter(|i| heard & 1 << i != 0 && unsafe { GetAsyncKeyState(MODS[*i].0 as i32) } < 0).fold(0, |v, i| v | 1 << i), Ordering::Relaxed);
    let s = STATE.with(|s| s.get());
    if !s.holds() {
        return;
    }
    let (now, out) = resync(s, |vk| unsafe { GetAsyncKeyState(vk as i32) } < 0);
    STATE.with(|s| s.set(now));
    if let Some(out) = out {
        post(out);
    }
}

/// Tells the UI thread, which acts on it.
fn post(out: Out) {
    let (k, v) = out.encode();
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
    // In a dry run the kind is offset by 100 so the UI only logs it.
    let k = if DRY_RUN.load(Ordering::Relaxed) { k + 100 } else { k };
    unsafe {
        let _ = PostMessageW(Some(target), TARGET_MSG.load(Ordering::Relaxed), WPARAM(k), LPARAM(v));
    }
}

static TRACE: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static JOIN: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);

/// Installs the hook on a thread of its own, which does nothing else: Windows skips a low-level hook that answers late, so
/// the hook must never wait behind UI work (a burst of window changes, an app slow to answer). Decisions are posted to
/// `target` as `msg`.
pub fn install(target: HWND, msg: u32, cfg: Config, dry_run: bool) -> windows::core::Result<()> {
    use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    TARGET.store(target.0 as isize, Ordering::SeqCst);
    TARGET_MSG.store(msg, Ordering::SeqCst);
    ALT_TAB.store(cfg.alt_tab, Ordering::SeqCst);
    WIN_KEYS.store(cfg.win_keys, Ordering::SeqCst);
    MEDIA_KEYS.store(cfg.media_keys, Ordering::SeqCst);
    DRY_RUN.store(dry_run, Ordering::SeqCst);
    TRACE.store(std::env::var_os("HULL_KEYS_TRACE").is_some(), Ordering::SeqCst);
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("hull-keys".into())
        .spawn(move || unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            let h = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let _ = tx.send(Ok(()));
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                if m.message == WM_CHECK {
                    check();
                }
                DispatchMessageW(&m);
            }
            let _ = UnhookWindowsHookEx(h);
        })
        .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    rx.recv().map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))??;
    if let Ok(mut j) = JOIN.lock() {
        *j = Some(handle);
    }
    crate::log!("keys: hook installed on its own thread (alt+tab {}, win keys {}, dry run {dry_run})", cfg.alt_tab, cfg.win_keys);
    Ok(())
}

pub fn uninstall() {
    let tid = HOOK_THREAD.swap(0, Ordering::SeqCst);
    if tid == 0 {
        return;
    }
    unsafe {
        let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
    }
    if let Some(j) = JOIN.lock().ok().and_then(|mut j| j.take()) {
        let _ = j.join();
    }
    crate::log!("keys: hook removed");
}

// --- Sending a chord ---------------------------------------------------------------------------------------------------

/// The modifier keys, and what each is in a chord.
const MODS: [(u32, u32); 8] = [(VK_LWIN_, WIN), (VK_RWIN_, WIN), (VK_LCONTROL_, CTRL), (VK_RCONTROL_, CTRL), (VK_LALT_, ALT), (VK_RALT_, ALT), (VK_LSHIFT_, SHIFT), (VK_RSHIFT_, SHIFT)];
/// Which of them the hook heard go down and not come up: one bit each, in the order of `MODS`.
static HELD: AtomicU32 = AtomicU32::new(0);

fn note_held(vk: u32, down: bool) {
    if let Some(i) = MODS.iter().position(|m| m.0 == vk) {
        if down {
            HELD.fetch_or(1 << i, Ordering::Relaxed);
        } else {
            HELD.fetch_and(!(1 << i), Ordering::Relaxed);
        }
    }
}

/// The keys that make an app see `mods` and `vk` and nothing more, while the modifiers `held` (bits of `MODS`) are down:
/// (key, whether it goes up). A shortcut's own modifiers are still held when its command runs, so the ones that are no part
/// of what is sent are let go of first and pressed again after. Before Win or Alt goes up, the mask key keeps Start and
/// the app's menu closed. Pure.
pub fn typed(held: u32, mods: u32, vk: u16) -> Vec<(u16, bool)> {
    let on = |i: usize| held & 1 << i != 0;
    let lift: Vec<usize> = (0..MODS.len()).filter(|i| on(*i) && mods & MODS[*i].1 == 0).collect();
    // The left one of each that is asked for and not down already.
    let press: Vec<usize> = (0..MODS.len()).step_by(2).filter(|i| mods & MODS[*i].1 != 0 && !on(*i) && !on(*i + 1)).collect();
    let mut out = Vec::new();
    if lift.iter().any(|i| MODS[*i].1 & (WIN | ALT) != 0) {
        out.extend([(MASK_KEY, false), (MASK_KEY, true)]);
    }
    out.extend(lift.iter().map(|i| (MODS[*i].0 as u16, true)));
    out.extend(press.iter().map(|i| (MODS[*i].0 as u16, false)));
    out.extend([(vk, false), (vk, true)]);
    out.extend(press.iter().rev().map(|i| (MODS[*i].0 as u16, true)));
    out.extend(lift.iter().rev().map(|i| (MODS[*i].0 as u16, false)));
    out
}

fn input(vk: u16, up: bool) -> INPUT {
    // The arrows and the keys above them are "extended": without the flag an app reads the number pad's.
    let extended = matches!(vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5C | 0xA3 | 0xA5);
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) } | if extended { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() },
        },
    }
}

/// Types a chord (`mods` as in `ui::commands`, and a key) into whatever has the keyboard, as one piece nothing else gets
/// in between. The hook lets it through, as all sent keys.
pub fn send(mods: u32, vk: u16) {
    // Held by the hand, and down for Windows too: a key let go of where the hook did not hear it is not held.
    let heard = HELD.load(Ordering::Relaxed);
    let held = (0..MODS.len()).filter(|i| heard & 1 << i != 0 && unsafe { GetAsyncKeyState(MODS[*i].0 as i32) } < 0).fold(0, |v, i| v | 1 << i);
    let seq: Vec<INPUT> = typed(held, mods, vk).into_iter().map(|(k, up)| input(k, up)).collect();
    unsafe {
        SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
    // Let go of by the hand meanwhile: what was pressed again for it would stay down.
    let gone = held & !HELD.load(Ordering::Relaxed);
    let mut up = Vec::new();
    for i in (0..MODS.len()).filter(|i| gone & 1 << i != 0 && mods & MODS[*i].1 == 0) {
        if MODS[i].1 & (WIN | ALT) != 0 {
            up.extend([input(MASK_KEY, false), input(MASK_KEY, true)]);
        }
        up.push(input(MODS[i].0 as u16, true));
    }
    if !up.is_empty() {
        unsafe {
            SendInput(&up, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

fn send_mask() {
    let down = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_KEY), ..Default::default() } } };
    let up = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_KEY), dwFlags: KEYEVENTF_KEYUP, ..Default::default() } },
    };
    unsafe {
        SendInput(&[down, up], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let injected = kb.flags.0 & LLKHF_INJECTED.0 != 0
            && !(ACCEPT_TEST.load(Ordering::Relaxed) && kb.dwExtraInfo == TEST_MARK && kb.vkCode != MASK_KEY as u32);
        if kb.time.wrapping_sub(LAST.with(|l| l.replace(kb.time))) > QUIET {
            check();
        }
        if !injected {
            note_held(kb.vkCode, down);
        }
        let looking = LOOKING.load(Ordering::Relaxed);
        // Asked only for the keys it matters to: Space, and every key while a file shows.
        let on_files = down
            && !injected
            && QUICK_LOOK.load(Ordering::Relaxed)
            && (looking || kb.vkCode == VK_SPACE_ && WROTE.with(|w| w.get()).is_none_or(|t| kb.time.wrapping_sub(t) > TYPING))
            && crate::sys::selected::list_has_keyboard();
        if down && !injected && writes(kb.vkCode) && HELD.load(Ordering::Relaxed) & 0x3F == 0 {
            WROTE.with(|w| w.set(Some(kb.time)));
        }
        let cfg = Config { alt_tab: ALT_TAB.load(Ordering::Relaxed), win_keys: WIN_KEYS.load(Ordering::Relaxed), media_keys: MEDIA_KEYS.load(Ordering::Relaxed), on_files, looking, apps: std::array::from_fn(|i| APPS[i].load(Ordering::Relaxed)) };
        let (next, act) = STATE.with(|s| {
            let (n, a) = step(s.get(), kb.vkCode, down, injected, cfg, RECORDING.load(Ordering::Relaxed), is_chord);
            s.set(n);
            (n, a)
        });
        if TRACE.load(Ordering::Relaxed) {
            // Debugging only (HULL_KEYS_TRACE): key codes, never typed text.
            crate::log!("keys trace: vk {:#x} down {down} injected {injected} extra {:#x} -> {:?} {:?}", kb.vkCode, kb.dwExtraInfo, act, next);
        }
        if let Some(out) = act.post {
            post(out);
        }
        if !DRY_RUN.load(Ordering::Relaxed) {
            if act.mask {
                send_mask();
            }
            if act.swallow {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Config = Config { alt_tab: true, win_keys: true, media_keys: true, on_files: false, looking: false, apps: [0; MOST_APPS] };
    /// The same with the app switcher on Win+Tab, as under the Omarchy keys.
    const APPS_ON: Config = Config { apps: [WIN | VK_TAB_, 0, 0, 0], ..ON };

    /// Win alone, Win+E, Win+Tab, Win+X and Ctrl+Alt+T are Hull's.
    fn taken(c: u32) -> bool {
        [WIN, WIN | 0x45, WIN | VK_TAB_, WIN | 0x58, CTRL | ALT | 0x54].contains(&c)
    }

    fn run(events: &[(u32, bool)], cfg: Config) -> Vec<Action> {
        let mut s = State::default();
        let mut out = Vec::new();
        for &(vk, down) in events {
            let (n, a) = step(s, vk, down, false, cfg, false, taken);
            s = n;
            out.push(a);
        }
        out
    }

    fn after(events: &[(u32, bool)]) -> State {
        events.iter().fold(State::default(), |s, &(vk, down)| step(s, vk, down, false, ON, false, taken).0)
    }

    #[test]
    fn a_sent_chord_is_seen_alone() {
        let (lwin, lctrl, lshift, lalt) = (VK_LWIN_ as u16, VK_LCONTROL_ as u16, VK_LSHIFT_ as u16, VK_LALT_ as u16);
        // Nothing held: the modifiers go down around the key.
        assert_eq!(typed(0, CTRL, 0x43), [(lctrl, false), (0x43, false), (0x43, true), (lctrl, true)]);
        // Win+C held, Ctrl+C sent: Win comes up behind the mask key, and goes down again after.
        assert_eq!(typed(1, CTRL, 0x43), [(MASK_KEY, false), (MASK_KEY, true), (lwin, true), (lctrl, false), (0x43, false), (0x43, true), (lctrl, true), (lwin, false)]);
        // Win+Shift+3 held, Ctrl+Win+Right sent: Win stays, Shift is let go of.
        assert_eq!(typed(1 | 1 << 6, CTRL | WIN, 0x27), [(lshift, true), (lctrl, false), (0x27, false), (0x27, true), (lctrl, true), (lshift, false)]);
        // The right Ctrl held counts as Ctrl.
        assert_eq!(typed(1 << 3, CTRL, 0x56), [(0x56, false), (0x56, true)]);
        // Alt is masked as Win is.
        assert_eq!(typed(1 << 4, 0, 0x7A), [(MASK_KEY, false), (MASK_KEY, true), (lalt, true), (0x7A, false), (0x7A, true), (lalt, false)]);
    }

    #[test]
    fn win_let_go_of_on_the_lock_screen_does_not_stay_down() {
        // Win+L: both come up where Hull does not hear it. Then E is typed.
        let s = after(&[(VK_LWIN_, true), (0x4C, true)]);
        assert_eq!(step(s, 0x45, true, false, ON, false, taken).1.post, Some(Out::Chord(WIN | 0x45)), "what went wrong");
        let (s, out) = resync(s, |_| false);
        assert_eq!((s, out), (State::default(), None));
        assert_eq!(step(s, 0x45, true, false, ON, false, taken).1, Action::default(), "typed");
        // The next tap of Win is one.
        let s = step(s, VK_LWIN_, true, false, ON, false, taken).0;
        assert_eq!(step(s, VK_LWIN_, false, false, ON, false, taken).1.post, Some(Out::WinTap));
    }

    #[test]
    fn what_is_still_held_stays_so() {
        // Alt+Tab, and a long look at the windows before the next Tab.
        let s = after(&[(VK_LALT_, true), (VK_TAB_, true), (VK_TAB_, false)]);
        assert_eq!(resync(s, |vk| vk == VK_ALT_), (s, None));
        // Win held through a chord, by the right key.
        let s = after(&[(VK_RWIN_, true), (0x45, true), (0x45, false)]);
        assert_eq!(resync(s, |vk| vk == VK_RWIN_), (s, None));
        assert_eq!(resync(after(&[(VK_LSHIFT_, true)]), |vk| vk == VK_SHIFT_).0, after(&[(VK_LSHIFT_, true)]));
    }

    #[test]
    fn alt_tab_closes_when_alt_went_unheard() {
        let s = after(&[(VK_LALT_, true), (VK_TAB_, true)]);
        assert_eq!(resync(s, |_| false), (State::default(), Some(Out::SwitchCancel)));
        // Nothing held, nothing to ask the keyboard.
        assert!(!State::default().holds() && s.holds());
    }

    #[test]
    fn typing_in_the_switcher_reaches_no_program() {
        let a = run(&[(VK_LALT_, true), (VK_TAB_, true), (VK_TAB_, false), (0x48, true), (0x48, false), (0x2E, true), (0x2E, false), (VK_ENTER_, true), (VK_ENTER_, false), (VK_LALT_, false)], ON);
        assert_eq!((a[3].post, a[3].swallow, a[4].swallow), (Some(Out::SwitchType(0x48)), true, true));
        assert_eq!(a[5].post, Some(Out::SwitchType(0x2E)));
        assert_eq!(a[7].post, Some(Out::SwitchCommit));
        assert!(a[9].mask && a[9].post.is_none(), "letting go of Alt opens no menu");
        assert_eq!(run(&[(VK_LALT_, true), (0x48, true)], ON)[1], Action::default(), "nor is anything taken while it is closed");
    }

    #[test]
    fn alt_tilde_switches_within_the_app() {
        let a = run(&[(VK_LALT_, true), (VK_TILDE_, true), (VK_TILDE_, false), (VK_LSHIFT_, true), (VK_TILDE_, true), (VK_TILDE_, false), (VK_LSHIFT_, false), (VK_LALT_, false)], ON);
        assert_eq!((a[1].post, a[1].swallow), (Some(Out::SwitchApp(false)), true));
        assert!(a[2].swallow, "its release too");
        assert_eq!(a[4].post, Some(Out::SwitchApp(true)));
        assert_eq!(a[7].post, Some(Out::SwitchCommit));
        // Without Alt it is typed.
        let a = run(&[(VK_TILDE_, true), (VK_TILDE_, false)], ON);
        assert!(a.iter().all(|x| !x.swallow && x.post.is_none()));
    }

    /// As `run`, with the shortcuts `taken` says are Hull's.
    fn run_with(events: &[(u32, bool)], cfg: Config, taken: impl Fn(u32) -> bool) -> Vec<Action> {
        let mut s = State::default();
        events
            .iter()
            .map(|&(vk, down)| {
                let (n, a) = step(s, vk, down, false, cfg, false, &taken);
                s = n;
                a
            })
            .collect()
    }

    #[test]
    fn win_tab_held_is_the_app_switcher() {
        // Win stays down: Tab opens it and moves on, Shift+Tab and the key above Tab go back, letting go of Win picks.
        let (win, tab, shift, tilde) = (VK_LWIN_, VK_TAB_, VK_LSHIFT_, VK_TILDE_);
        let a = run(&[(win, true), (tab, true), (tab, true), (tab, false), (tab, true), (tab, false), (shift, true), (tab, true), (tab, false), (shift, false), (tilde, true), (tilde, false), (win, false)], APPS_ON);
        assert_eq!((a[1].post, a[1].swallow), (Some(Out::Apps(false)), true));
        assert!(a[2].swallow && a[2].post.is_none() && a[3].swallow, "a key held down moves once");
        assert_eq!(a[4].post, Some(Out::Apps(false)));
        assert_eq!(a[7].post, Some(Out::Apps(true)));
        assert_eq!((a[10].post, a[10].swallow, a[11].swallow), (Some(Out::Apps(true)), true, true));
        // Win itself is never swallowed, and Start stays closed.
        assert_eq!((a[12].post, a[12].mask, a[12].swallow), (Some(Out::SwitchCommit), true, false));
        // Where the switcher has no such shortcut, Win+Tab is the plain one it was.
        assert_eq!(run(&[(win, true), (tab, true)], ON)[1].post, Some(Out::Chord(WIN | VK_TAB_)));
        // With the Windows keys left to Windows, this one is too.
        assert_eq!(run(&[(win, true), (tab, true)], Config { win_keys: false, ..APPS_ON })[1], Action::default());
    }

    #[test]
    fn win_shift_tab_opens_the_app_switcher_going_back() {
        let keys = [(VK_LWIN_, true), (VK_LSHIFT_, true), (VK_TAB_, true), (VK_TAB_, false), (VK_LSHIFT_, false), (VK_LWIN_, false)];
        let a = run(&keys, APPS_ON);
        assert_eq!((a[2].post, a[2].swallow), (Some(Out::Apps(true)), true));
        assert_eq!(a[4], Action::default(), "Shift holds nothing open");
        assert_eq!(a[5].post, Some(Out::SwitchCommit));
        // Unless Win+Shift+Tab is a shortcut of its own.
        let a = run_with(&keys, APPS_ON, |c| c == WIN | SHIFT | VK_TAB_);
        assert_eq!(a[2].post, Some(Out::Chord(WIN | SHIFT | VK_TAB_)));
        assert!(a[5].post.is_none() && a[5].mask);
    }

    #[test]
    fn keys_in_the_app_switcher_are_its_own() {
        // Win+Q closes a window under the Omarchy keys. While the switcher is open, Q is the switcher's.
        let (win, tab, q) = (VK_LWIN_, VK_TAB_, 0x51);
        let keys = [(win, true), (tab, true), (tab, false), (q, true), (q, false), (0x27, true), (0x27, false), (VK_ESC_, true), (VK_ESC_, false), (q, true), (q, false), (win, false)];
        let a = run_with(&keys, APPS_ON, |c| c == WIN | q);
        assert_eq!((a[3].post, a[3].swallow, a[4].swallow), (Some(Out::SwitchType(q)), true, true));
        assert_eq!((a[5].post, a[5].swallow), (Some(Out::SwitchArrow(0x27)), true));
        assert_eq!(a[7].post, Some(Out::SwitchCancel));
        // Closed with Esc while Win is still down: Q is the shortcut again, and letting go of Win picks nothing.
        assert_eq!(a[9].post, Some(Out::Chord(WIN | q)));
        assert!(a[11].post.is_none() && a[11].mask);
    }

    #[test]
    fn enter_picks_in_the_app_switcher_and_win_opens_nothing_after() {
        let a = run(&[(VK_LWIN_, true), (VK_TAB_, true), (VK_TAB_, false), (VK_ENTER_, true), (VK_ENTER_, false), (VK_LWIN_, false)], APPS_ON);
        assert_eq!((a[3].post, a[3].swallow), (Some(Out::SwitchCommit), true));
        assert!(a[5].post.is_none() && a[5].mask, "no second pick, and no Start");
    }

    #[test]
    fn the_app_switcher_closes_when_win_went_unheard() {
        let s = [(VK_LWIN_, true), (VK_TAB_, true), (VK_TAB_, false)].iter().fold(State::default(), |s, &(vk, down)| step(s, vk, down, false, APPS_ON, false, taken).0);
        assert!(s.switcher && s.hold == WIN);
        assert_eq!(resync(s, |_| false), (State::default(), Some(Out::SwitchCancel)));
        // Alt is no part of what holds it: Win still down keeps it open.
        assert_eq!(resync(s, |vk| vk == VK_LWIN_), (s, None));
    }

    #[test]
    fn alt_tab_is_not_held_by_win() {
        // Alt+Tab, then Win pressed and let go of: the windows stay up until Alt goes.
        let a = run(&[(VK_LALT_, true), (VK_TAB_, true), (VK_TAB_, false), (VK_LWIN_, true), (VK_LWIN_, false), (VK_LALT_, false)], APPS_ON);
        assert_eq!(a[1].post, Some(Out::SwitchNext(false)));
        assert!(a[4].post.is_none());
        assert_eq!(a[5].post, Some(Out::SwitchCommit));
    }

    #[test]
    fn win_tap_opens_launcher_and_masks() {
        let a = run(&[(VK_LWIN_, true), (VK_LWIN_, false)], ON);
        assert!(!a[0].swallow && a[0].post.is_none());
        assert_eq!(a[1].post, Some(Out::WinTap));
        assert!(a[1].mask && !a[1].swallow);
    }

    #[test]
    fn win_tap_ignored_when_off() {
        let a = run(&[(VK_LWIN_, true), (VK_LWIN_, false)], Config::default());
        assert_eq!(a[1], Action::default());
    }

    #[test]
    fn win_e_is_taken_with_its_release_and_masked() {
        let a = run(&[(VK_LWIN_, true), (0x45, true), (0x45, true), (0x45, false), (VK_LWIN_, false)], ON);
        assert_eq!(a[1].post, Some(Out::Chord(WIN | 0x45)));
        assert!(a[1].swallow && a[2].swallow && a[3].swallow);
        assert!(a[2].post.is_none());
        // Not a tap, but masked so Start does not open.
        assert!(a[4].post.is_none() && a[4].mask && !a[4].swallow);
    }

    #[test]
    fn win_with_unhandled_key_passes_through() {
        let a = run(&[(VK_LWIN_, true), (0x4C, true), (0x4C, false), (VK_LWIN_, false)], ON); // Win+L
        assert!(a.iter().all(|x| !x.swallow && x.post.is_none() && !x.mask));
    }

    #[test]
    fn win_shift_s_is_left_to_windows() {
        let a = run(&[(VK_LWIN_, true), (VK_LSHIFT_, true), (0x53, true), (0x53, false), (VK_LSHIFT_, false), (VK_LWIN_, false)], ON);
        assert!(a.iter().all(|x| !x.swallow && x.post.is_none()));
    }

    #[test]
    fn alt_tab_cycle_and_commit() {
        let a = run(&[(VK_LALT_, true), (VK_TAB_, true), (VK_TAB_, false), (VK_TAB_, true), (VK_TAB_, false), (VK_LALT_, false)], ON);
        assert!(!a[0].swallow);
        assert_eq!(a[1].post, Some(Out::SwitchNext(false)));
        assert!(a[1].swallow && a[2].swallow && a[3].swallow && a[4].swallow);
        assert_eq!(a[3].post, Some(Out::SwitchNext(false)));
        // Alt itself is never swallowed; its release commits and masks the app's menu.
        assert_eq!(a[5].post, Some(Out::SwitchCommit));
        assert!(!a[5].swallow && a[5].mask);
    }

    #[test]
    fn alt_shift_tab_goes_back_and_esc_cancels() {
        let a = run(&[(VK_LALT_, true), (VK_LSHIFT_, true), (VK_TAB_, true), (VK_ESC_, true), (VK_ESC_, false), (VK_LALT_, false)], ON);
        assert_eq!(a[2].post, Some(Out::SwitchNext(true)));
        assert_eq!(a[3].post, Some(Out::SwitchCancel));
        assert!(a[3].swallow && a[4].swallow);
        assert!(a[5].post.is_none());
    }

    #[test]
    fn alt_tab_off_passes_tab() {
        let a = run(&[(VK_LALT_, true), (VK_TAB_, true)], Config { alt_tab: false, win_keys: true, media_keys: false, ..ON });
        assert!(!a[1].swallow && a[1].post.is_none());
    }

    #[test]
    fn media_keys_are_hulls_when_on() {
        // Volume up held (two auto-repeats), then released: three actions, nothing reaches Windows.
        let a = run(&[(0xAF, true), (0xAF, true), (0xAF, true), (0xAF, false)], ON);
        assert!(a.iter().all(|x| x.swallow));
        assert_eq!(a.iter().filter(|x| x.post == Some(Out::Media(0xAF))).count(), 3);
        // Off: they pass.
        let a = run(&[(0xB3, true), (0xB3, false)], Config { media_keys: false, ..ON });
        assert!(a.iter().all(|x| !x.swallow && x.post.is_none()));
    }

    #[test]
    fn win_tab_and_win_x_are_hulls() {
        let a = run(&[(VK_LWIN_, true), (VK_TAB_, true), (VK_TAB_, false), (VK_LWIN_, false)], ON);
        assert_eq!(a[1].post, Some(Out::Chord(WIN | VK_TAB_)));
        assert!(a[1].swallow && a[2].swallow);
        // The Win release is masked, so Start does not open.
        assert!(a[3].mask && a[3].post.is_none());
        let a = run(&[(VK_LWIN_, true), (0x58, true), (0x58, false), (VK_LWIN_, false)], ON);
        assert_eq!(a[1].post, Some(Out::Chord(WIN | 0x58)));
    }

    #[test]
    fn injected_keys_pass() {
        let (_, a) = step(State::default(), VK_TAB_, true, true, ON, false, taken);
        assert_eq!(a, Action::default());
    }

    #[test]
    fn a_chord_without_win_is_taken_and_leaves_no_menu() {
        let a = run(&[(VK_LCONTROL_, true), (VK_LALT_, true), (0x54, true), (0x54, false), (VK_LALT_, false), (VK_LCONTROL_, false)], ON);
        assert_eq!(a[2].post, Some(Out::Chord(CTRL | ALT | 0x54)));
        assert!(a[2].swallow && a[3].swallow && !a[4].swallow);
        assert!(a[4].mask, "Alt's release opens no menu");
        // The same with Windows keeping the Windows key: not a Win chord, so still Hull's.
        let a = run(&[(VK_LCONTROL_, true), (VK_LALT_, true), (0x54, true)], Config { win_keys: false, ..ON });
        assert!(a[2].swallow);
        let a = run(&[(VK_LWIN_, true), (0x45, true)], Config { win_keys: false, ..ON });
        assert!(!a[1].swallow);
    }

    #[test]
    fn recording_hands_over_whatever_is_pressed() {
        let mut s = State::default();
        let mut go = |vk, down| {
            let (n, a) = step(s, vk, down, false, ON, true, taken);
            s = n;
            a
        };
        assert!(go(VK_LWIN_, true).post.is_none());
        assert!(go(VK_LSHIFT_, true).post.is_none());
        let a = go(0x43, true);
        assert!(a.swallow && a.post == Some(Out::Recorded(WIN | SHIFT | 0x43)));
        go(0x43, false);
        go(VK_LSHIFT_, false);
        assert!(go(VK_LWIN_, false).post.is_none(), "a chord, not a tap");
        go(VK_LWIN_, true);
        assert_eq!(go(VK_LWIN_, false).post, Some(Out::Recorded(WIN)));
    }

    #[test]
    fn space_on_a_file_shows_it() {
        let files = Config { on_files: true, ..ON };
        // Space alone is Hull's, with its repeats and its release, and tells once.
        let a = run(&[(VK_SPACE_, true), (VK_SPACE_, true), (VK_SPACE_, false)], files);
        assert_eq!(a.iter().map(|x| (x.post, x.swallow)).collect::<Vec<_>>(), [(Some(Out::Look), true), (None, true), (None, true)]);
        // Anywhere else it is typed as ever, and so are Esc and the arrows while nothing shows.
        assert!(run(&[(VK_SPACE_, true), (VK_SPACE_, false)], ON).iter().all(|x| x.post.is_none() && !x.swallow));
        assert!(run(&[(VK_ESC_, true), (0x28, true)], files).iter().all(|x| x.post.is_none() && !x.swallow));
        // With Ctrl or Shift it selects, as File Explorer has it; a shortcut stays a shortcut.
        let a = run(&[(VK_LCONTROL_, true), (VK_SPACE_, true), (VK_LCONTROL_, false), (VK_LWIN_, true), (0x45, true)], files);
        assert_eq!((a[1].post, a[1].swallow, a[4].post), (None, false, Some(Out::Chord(WIN | 0x45))));
        // While a file shows: Esc puts it away, and an arrow goes to the files and is told of.
        let showing = Config { looking: true, ..files };
        let a = run(&[(VK_ESC_, true), (VK_ESC_, false), (0x28, true), (0x28, false), (VK_LSHIFT_, true), (0x28, true), (VK_SPACE_, true)], showing);
        assert_eq!((a[0].post, a[0].swallow, a[1].swallow), (Some(Out::LookAway), true, true));
        assert_eq!((a[2].post, a[2].swallow, a[3].post), (Some(Out::LookMoved), false, None));
        assert_eq!((a[5].post, a[5].swallow, a[6].post, a[6].swallow), (Some(Out::LookMoved), false, Some(Out::LookMoved), false));
        // A shortcut being recorded is heard first.
        assert_eq!(step(State::default(), VK_SPACE_, true, false, files, true, taken).1.post, Some(Out::Recorded(VK_SPACE_)));
    }

    #[test]
    fn encode_roundtrip() {
        for o in [Out::WinTap, Out::Chord(WIN | 0x45), Out::SwitchNext(true), Out::SwitchArrow(0x25), Out::SwitchCommit, Out::SwitchCancel, Out::SwitchType(0x41), Out::Media(0xAF), Out::Look, Out::LookAway, Out::LookMoved] {
            let (k, v) = o.encode();
            assert_eq!(Out::decode(k, v), Some(o));
        }
    }
}
