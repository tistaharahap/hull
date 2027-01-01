//! Virtual desktops: how many there are and which one is shown (read from Explorer's registry key), moving between
//! them, and taking a window along to another one.
//!
//! The documented interface (`IVirtualDesktopManager`) only says which desktop a window is on; the count and the current one
//! are kept by Explorer under `HKCU\...\Explorer\VirtualDesktops` as GUID lists, which every Windows 10 and 11 build writes.
//! Without Explorer (Shell mode) there are no virtual desktops: the switcher then shows one.
//!
//! Going to a desktop is asked of Explorer itself (`straight`): one step to any desktop, with no slide and none of the
//! desktops between shown. That interface is undocumented, so where it does not answer the keys Windows answers do the
//! work instead (Ctrl+Win+Left/Right, a desktop at a time; Hull's keyboard layer lets injected keys through).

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

/// Moves `delta` desktops to the right (negative: left), on a worker. Past the first or the last one it stays there.
pub fn switch(delta: i32) {
    if delta != 0 {
        worker(move || {
            reach(Goal::By(delta), false, None);
        });
    }
}

/// The most desktops a key can ask for (Win+1 to Win+0).
pub const MOST: usize = 10;

/// Goes to desktop `to` (counted from 0), on a worker. One that is not there yet is made, with the ones before it.
pub fn go(to: usize) {
    worker(move || {
        reach(Goal::To(to), true, None);
    });
}

/// Goes to desktop `to` (counted from 0) and returns whether it is shown. `make`: one that is not there yet is made.
/// Waits: not for the UI thread.
pub fn go_now(to: usize, make: bool) -> bool {
    reach(Goal::To(to), make, None)
}

/// Goes back to the desktop that was shown before this one, on a worker. Returns false when there was none.
pub fn back() -> bool {
    let (n, at) = read();
    match last(n, at) {
        Some(to) => {
            worker(move || {
                reach(Goal::To(to), false, None);
            });
            true
        }
        None => false,
    }
}

/// Goes to the desktop a window is on and gives that window the keyboard, on a worker (the app switcher, for an app whose
/// windows are on another desktop). A window on the desktop shown, or on every one, only comes to the front.
pub fn follow(hwnd: HWND) {
    let h = hwnd.0 as isize;
    worker(move || follow_now(HWND(h as *mut _)));
}

/// The same, done when it returns. Waits: not for the UI thread.
pub fn follow_now(hwnd: HWND) {
    use crate::sys::tasks::{activate, in_front};
    let to = {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (to, shown) = crate::util::with_mta(|| {
            let (to, at) = (of(&[hwnd])[0], read().1);
            // Asked of Explorer, the desktop is shown at once: no slide, and none of the desktops between.
            let shown = match to.filter(|to| *to != at) {
                Some(to) => straight::Desks::open().and_then(|all| all.show(to)),
                None => Ok(()),
            };
            (to, shown)
        });
        if let Err(e) = &shown {
            crate::log!("desktops: Explorer was not asked ({e}): Windows goes there with the window");
        }
        activate(hwnd);
        // Windows itself goes to the desktop of a window that comes to the front. Where neither did, the keys do.
        if let Some(to) = to
            && !wait_until(1500, || read().1 == to)
            && walk(to, false)
        {
            activate(hwnd);
        }
        to
    };
    // Arriving, Windows may hand the keyboard to the window that had it last on that desktop: the one chosen keeps it.
    let has = wait_until(500, || in_front(hwnd));
    let taken = has && wait_until(250, || !in_front(hwnd));
    if !has || taken {
        activate(hwnd);
    }
    crate::log!("desktops: went to a window on desktop {:?}; it had the keyboard at once: {}", to.map(|d| d + 1), has && !taken);
}

/// Changing desktop waits for Windows: on a thread of its own.
fn worker(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(f);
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

/// Where to go: a desktop counted from 0, or so many to the right (negative: left).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    To(usize),
    By(i32),
}

/// The desktop a goal names, from `at` of `n`: never past what the keys can name, and by steps never past either end. Pure.
fn aim(goal: Goal, n: usize, at: usize) -> usize {
    match goal {
        Goal::To(to) => to.min(MOST - 1),
        Goal::By(delta) => (at as i64 + delta as i64).clamp(0, n.max(1) as i64 - 1) as usize,
    }
}

/// One change of desktop at a time: a second key waits for the first, and goes on from where that one arrived.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Goes to a desktop. `make`: the ones missing are made first. `with`: this window comes along. Returns whether the
/// desktop is shown. Waits: not for the UI thread.
fn reach(goal: Goal, make: bool, with: Option<HWND>) -> bool {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // The caller may have COM already, in either mode.
    match crate::util::with_mta(|| jump(goal, make, with)) {
        Ok(Some(to)) => return wait_until(1500, || read().1 == to),
        Ok(None) => return false,
        Err(e) => crate::log!("desktops: Explorer was not asked ({e}): the keys go there"),
    }
    let (n, at) = read();
    let to = aim(goal, n, at);
    match with {
        Some(hwnd) => held(hwnd, || walk(to, make)),
        None => walk(to, make),
    }
}

/// Asks Explorer for the desktop, in one step. Returns the one that is shown now (None: there is no such desktop, and
/// none was to be made). After an error the keys can still go on from wherever this got to.
fn jump(goal: Goal, make: bool, with: Option<HWND>) -> Result<Option<usize>, String> {
    let mut all = straight::Desks::open()?;
    let (n, at) = (all.count(), all.shown()?);
    let to = aim(goal, n, at);
    if to >= n && !make {
        return Ok(None);
    }
    all.grow(to + 1)?;
    if to == at {
        return Ok(Some(to));
    }
    match with {
        Some(hwnd) => all.put(hwnd, to)?,
        // The window in front stays behind. Left with the keyboard, its button would ask for attention, and what is typed
        // next would go to a window that is not shown. With the keyboard on the desktop itself, Windows gives it to the
        // window that had it last where it arrives, as it does after its own Ctrl+Win+Arrow. Task View is on every desktop
        // and keeps the keyboard: it shows the desktop it arrives on.
        None if crate::ui::overview::showing() => {}
        None => to_the_desktop(),
    }
    all.show(to)?;
    if with.is_none() && !crate::ui::overview::showing() {
        settle(all.id(to));
    }
    Ok(Some(to))
}

/// The keyboard goes to the desktop itself (the shell's window behind all others). Windows only lets the process with the
/// last input hand it on: an empty mouse event makes Hull that one, as in `tasks::activate`.
pub fn to_the_desktop() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
    use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, SetForegroundWindow};
    unsafe {
        let desktop = GetShellWindow();
        if desktop.is_invalid() || SetForegroundWindow(desktop).as_bool() {
            return;
        }
        SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], std::mem::size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(desktop);
    }
}

/// The desktop `on` is shown now: the keyboard is to be with a window that is on it. Windows sees to that itself a moment
/// later, and it knows which window had it last there. Only where it does not, Hull gives it to the one in front.
fn settle(on: windows::core::GUID) {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetShellWindow};
    let Ok(which) = (unsafe { CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }) else { return };
    // What only just left with the desktop before may not be hidden yet: a window is asked where it is.
    let here = |h: HWND| unsafe { which.GetWindowDesktopId(h) }.is_ok_and(|id| id == on || straight::EVERYWHERE.contains(&id));
    // The one in front that is not minimized.
    let foremost = || crate::sys::tasks::list().into_iter().filter(|t| !t.minimized).map(|t| t.hwnd).find(|&h| here(h));
    let settled = wait_until(250, || {
        let with = unsafe { GetForegroundWindow() };
        // One of Hull's own windows is on every desktop. The desktop itself keeps the keyboard where no window is.
        here(with) || crate::util::window_pid(with) == std::process::id() || (with == unsafe { GetShellWindow() } && foremost().is_none())
    });
    if !settled {
        match foremost() {
            Some(h) => crate::sys::tasks::activate(h),
            None => to_the_desktop(),
        }
    }
    crate::log!("desktops: the keyboard is with {:?}, given by {}", unsafe { GetForegroundWindow().0 }, if settled { "Windows" } else { "Hull" });
}

/// Goes to desktop `to` by the keys Windows answers. `make`: the ones missing are made first. Returns whether it is shown.
fn walk(to: usize, make: bool) -> bool {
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

/// A window belongs to the desktop it is shown on: it is hidden while `go` changes the desktop, and shown again, which
/// takes it along where Explorer cannot be asked to move it (tried on Windows 11 26300, over one and two desktops).
fn held(hwnd: HWND, go: impl FnOnce() -> bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SW_HIDE, SW_SHOW, ShowWindowAsync};
    unsafe {
        let _ = ShowWindowAsync(hwnd, SW_HIDE);
        let hidden = wait_until(500, || !IsWindowVisible(hwnd).as_bool());
        let there = hidden && go();
        // Whatever happened, it comes back. Behind a hide its app has yet to answer too, which is then undone.
        let _ = ShowWindowAsync(hwnd, SW_SHOW);
        there
    }
}

/// Asks `f` until it says yes, for at most `ms`.
fn wait_until(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    f()
}

/// Takes a window along to desktop `to` (counted from 0), and goes there with it. Waits: not for the UI
/// thread.
///
/// The documented `IVirtualDesktopManager::MoveWindowToDesktop` only moves the caller's own windows. Explorer's own
/// interface moves any (`straight`); where that does not answer, the window is hidden, the desktop is changed, and it is
/// shown again (`held`).
pub fn carry(hwnd: HWND, to: usize) -> Result<(), String> {
    carry_to(hwnd, to, false)
}

/// The same. `make`: a desktop that is not there yet is made, with the ones before it.
pub fn carry_to(hwnd: HWND, to: usize, make: bool) -> Result<(), String> {
    let (n, at) = read();
    if to >= n && !(make && to < MOST) {
        return Err(format!("There is no desktop {}", to + 1));
    }
    if to == at {
        return Ok(());
    }
    if reach(Goal::To(to), make, Some(hwnd)) { Ok(()) } else { Err(format!("Windows did not go to desktop {}", to + 1)) }
}

/// Puts a window on desktop `to` (counted from 0) while the desktop shown stays (Task View, where a window is dropped on a
/// desktop). `make`: a desktop that is not there yet is made, with the ones before it. Returns whether Hull stayed: where
/// Explorer cannot be asked to move the window, Hull goes there with it (`carry_to`). Waits: not for the UI thread.
pub fn send(hwnd: HWND, to: usize, make: bool) -> Result<bool, String> {
    let sent = {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::util::with_mta(|| {
            let mut all = straight::Desks::open()?;
            if to >= all.count() && !(make && to < MOST) {
                return Err(format!("there is no desktop {}", to + 1));
            }
            all.grow(to + 1)?;
            all.put(hwnd, to)
        })
    };
    match sent {
        Ok(()) => Ok(true),
        Err(e) => {
            crate::log!("desktops: Explorer did not move the window ({e}): Hull goes there with it");
            carry_to(hwnd, to, make).map(|_| false)
        }
    }
}

/// Makes a desktop after the last one. Returns whether the one shown stayed: where Explorer cannot be asked, the key
/// Windows answers makes it, and goes there. Waits: not for the UI thread.
pub fn add() -> Result<bool, String> {
    let n = read().0;
    if n >= MOST {
        return Err(format!("{MOST} desktops are the most"));
    }
    let made = {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::util::with_mta(|| straight::Desks::open()?.grow(n + 1))
    };
    match made {
        Ok(()) => Ok(true),
        Err(e) => {
            crate::log!("desktops: Explorer made none ({e}): Ctrl+Win+D does");
            if reach(Goal::To(n), true, None) { Ok(false) } else { Err("Windows made no desktop".into()) }
        }
    }
}

/// Which desktop each of these windows is on, counted from 0 (None: on every one, on none, or Windows does not say), as
/// the documented interface tells it.
pub fn of(windows: &[HWND]) -> Vec<Option<usize>> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
    let Ok(which) = (unsafe { CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }) else { return vec![None; windows.len()] };
    let ids = binary(w!("VirtualDesktopIDs"));
    windows.iter().map(|h| unsafe { which.GetWindowDesktopId(*h) }.ok().and_then(|id| index_of(&ids, &straight::bytes(&id)))).collect()
}

/// Where the desktop `id` is among `ids` (16 bytes each). Pure.
fn index_of(ids: &[u8], id: &[u8; 16]) -> Option<usize> {
    ids.chunks_exact(16).position(|c| c == id)
}

/// What Explorer itself says of the desktops, for `hull probe arrange`: (count, the one shown), or why it does not say.
pub fn asked() -> Result<(usize, usize), String> {
    crate::util::with_mta(|| {
        let all = straight::Desks::open()?;
        Ok((all.count(), all.shown()?))
    })
}

/// Removes the last desktop, which must not be the one shown (the selftest, after making one). Its windows would go to
/// the one before it.
pub fn unmake_last() -> Result<(), String> {
    crate::util::with_mta(|| straight::Desks::open()?.drop_last())
}

/// Explorer's own desktops: the interface Task View uses, which shows any desktop in one step without the slide, and
/// moves any window to one. It is undocumented. Windows gives it a new id when it changes (last with 24H2, build
/// 26100.2605; 25H2 and build 26300 have the same), so an older or a newer Windows simply does not answer; and it is only
/// trusted where its desktops are the ones the registry lists, in that order. Laid out as MScholtes/VirtualDesktop and
/// Ciantic/VirtualDesktopAccessor have it.
mod straight {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, IServiceProvider};
    use windows::Win32::UI::Shell::Common::IObjectArray;
    use windows::core::{GUID, HRESULT, IUnknown, Interface, w};

    const SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
    const MANAGER: GUID = GUID::from_u128(0xc5e0cdca_7b6e_41b2_9fc4_d93975cc467b);

    /// What `IVirtualDesktopManager::GetWindowDesktopId` says of a window that is on every desktop: its app is pinned,
    /// or it is itself.
    pub const EVERYWHERE: [GUID; 2] = [GUID::from_u128(0xbb64d5b7_4de3_4ab2_a87c_db7601aea7dc), GUID::from_u128(0xc2ddea68_66f2_4cf9_8264_1bfd00fbbbac)];

    #[windows::core::interface("3f07f4be-b107-441a-af0f-39d82529072c")]
    unsafe trait IVirtualDesktop: IUnknown {
        unsafe fn is_view_visible(&self, view: *mut c_void, visible: *mut i32) -> HRESULT;
        unsafe fn id(&self, id: *mut GUID) -> HRESULT;
    }

    /// Only as far as Hull calls it: the order is the interface. A parameter that is an object is its plain pointer,
    /// lent for the call.
    #[windows::core::interface("53f5ca0b-158f-4124-900c-057158060b27")]
    unsafe trait IVirtualDesktopManagerInternal: IUnknown {
        unsafe fn count(&self, n: *mut u32) -> HRESULT;
        unsafe fn move_view(&self, view: *mut c_void, desktop: *mut c_void) -> HRESULT;
        unsafe fn can_move_view(&self, view: *mut c_void, can: *mut i32) -> HRESULT;
        unsafe fn current(&self, desktop: *mut Option<IVirtualDesktop>) -> HRESULT;
        unsafe fn all(&self, desktops: *mut Option<IObjectArray>) -> HRESULT;
        unsafe fn adjacent(&self, from: *mut c_void, direction: u32, desktop: *mut Option<IVirtualDesktop>) -> HRESULT;
        /// Without the slide. The one with it comes much later in the interface.
        unsafe fn switch(&self, desktop: *mut c_void) -> HRESULT;
        unsafe fn switch_with_front_view(&self, desktop: *mut c_void) -> HRESULT;
        /// After the last one. It is not shown.
        unsafe fn create(&self, desktop: *mut Option<IVirtualDesktop>) -> HRESULT;
        unsafe fn move_to(&self, desktop: *mut c_void, index: u32) -> HRESULT;
        /// What is on it goes to `fallback`.
        unsafe fn remove(&self, desktop: *mut c_void, fallback: *mut c_void) -> HRESULT;
    }

    /// A view is what Explorer keeps for a window. Its service has the interface's own id.
    #[windows::core::interface("1841c6d7-4f9d-42c0-af41-8747538f10e5")]
    unsafe trait IApplicationViewCollection: IUnknown {
        unsafe fn views(&self, all: *mut Option<IObjectArray>) -> HRESULT;
        unsafe fn views_by_z_order(&self, all: *mut Option<IObjectArray>) -> HRESULT;
        unsafe fn views_of_app(&self, id: windows::core::PCWSTR, all: *mut Option<IObjectArray>) -> HRESULT;
        unsafe fn view_of(&self, hwnd: HWND, view: *mut Option<IUnknown>) -> HRESULT;
    }

    fn said(e: windows::core::Error) -> String {
        format!("{:#010x}", e.code().0)
    }

    /// A GUID as the registry keeps it. Pure.
    pub fn bytes(g: &GUID) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[..4].copy_from_slice(&g.data1.to_le_bytes());
        b[4..6].copy_from_slice(&g.data2.to_le_bytes());
        b[6..8].copy_from_slice(&g.data3.to_le_bytes());
        b[8..].copy_from_slice(&g.data4);
        b
    }

    /// Whether Explorer's desktops (`mine`) are the ones the registry lists (`ids`, 16 bytes each), in that order. A
    /// Windows that never had a second desktop may list none. Pure.
    pub fn agree(mine: &[[u8; 16]], ids: &[u8]) -> bool {
        (ids.is_empty() && mine.len() == 1) || (!mine.is_empty() && mine.concat() == ids)
    }

    /// Explorer's desktops, in their order.
    pub struct Desks {
        shell: IServiceProvider,
        manager: IVirtualDesktopManagerInternal,
        all: Vec<(IVirtualDesktop, GUID)>,
    }

    impl Desks {
        /// COM must be ready on this thread.
        pub fn open() -> Result<Self, String> {
            unsafe {
                let shell: IServiceProvider = CoCreateInstance(&SHELL, None, CLSCTX_LOCAL_SERVER).map_err(said)?;
                let manager: IVirtualDesktopManagerInternal = shell.QueryService(&MANAGER).map_err(said)?;
                let mut list = None;
                manager.all(&mut list).ok().map_err(said)?;
                let list = list.ok_or("it lists no desktops")?;
                let mut all = Vec::new();
                for i in 0..list.GetCount().map_err(said)? {
                    all.push(known(list.GetAt::<IVirtualDesktop>(i).map_err(said)?)?);
                }
                let mine: Vec<[u8; 16]> = all.iter().map(|d| bytes(&d.1)).collect();
                if !agree(&mine, &super::binary(w!("VirtualDesktopIDs"))) {
                    return Err("its desktops are not the ones the registry lists".into());
                }
                Ok(Desks { shell, manager, all })
            }
        }

        pub fn count(&self) -> usize {
            self.all.len()
        }

        pub fn id(&self, i: usize) -> GUID {
            self.all[i].1
        }

        /// The one that is shown.
        pub fn shown(&self) -> Result<usize, String> {
            unsafe {
                let mut now = None;
                self.manager.current(&mut now).ok().map_err(said)?;
                let now = known(now.ok_or("it shows no desktop")?)?.1;
                self.all.iter().position(|d| d.1 == now).ok_or_else(|| "the desktop shown is not in its list".into())
            }
        }

        /// Makes desktops after the last one until there are `n`. None of them is shown.
        pub fn grow(&mut self, n: usize) -> Result<(), String> {
            while self.all.len() < n.min(super::MOST) {
                unsafe {
                    let mut new = None;
                    self.manager.create(&mut new).ok().map_err(said)?;
                    self.all.push(known(new.ok_or("it made no desktop")?)?);
                }
            }
            Ok(())
        }

        /// Removes the last one, unless it is shown or the only one.
        pub fn drop_last(&mut self) -> Result<(), String> {
            let n = self.all.len();
            if n < 2 || self.shown()? == n - 1 {
                return Err("the last desktop is the one shown".into());
            }
            unsafe { self.manager.remove(self.all[n - 1].0.as_raw(), self.all[n - 2].0.as_raw()).ok().map_err(said)? };
            self.all.pop();
            Ok(())
        }

        /// Shows desktop `i`, at once.
        pub fn show(&self, i: usize) -> Result<(), String> {
            let to = self.all.get(i).ok_or("there is no such desktop")?;
            unsafe { self.manager.switch(to.0.as_raw()).ok().map_err(said) }
        }

        /// Puts a window on desktop `i`. It is not gone to.
        pub fn put(&self, hwnd: HWND, i: usize) -> Result<(), String> {
            let to = self.all.get(i).ok_or("there is no such desktop")?;
            unsafe {
                let views: IApplicationViewCollection = self.shell.QueryService(&IApplicationViewCollection::IID).map_err(said)?;
                let mut view = None;
                views.view_of(hwnd, &mut view).ok().map_err(said)?;
                let view = view.ok_or("it knows no such window")?;
                let mut can = 0;
                self.manager.can_move_view(view.as_raw(), &mut can).ok().map_err(said)?;
                if can == 0 {
                    return Err("it does not move that window".into());
                }
                self.manager.move_view(view.as_raw(), to.0.as_raw()).ok().map_err(said)
            }
        }
    }

    /// A desktop with its id.
    unsafe fn known(d: IVirtualDesktop) -> Result<(IVirtualDesktop, GUID), String> {
        let mut id = GUID::zeroed();
        unsafe { d.id(&mut id) }.ok().map_err(said)?;
        Ok((d, id))
    }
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
    fn a_window_s_desktop_is_found_by_its_id() {
        let ids = [[1u8; 16], [2u8; 16], [3u8; 16]].concat();
        assert_eq!(index_of(&ids, &[2u8; 16]), Some(1));
        assert_eq!(index_of(&ids, &[0u8; 16]), None, "a window that is on none: a Store app that sleeps");
        assert_eq!(index_of(&[], &[1u8; 16]), None, "one desktop, never listed");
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
    fn a_goal_stays_among_the_desktops() {
        assert_eq!(aim(Goal::To(2), 3, 0), 2);
        assert_eq!(aim(Goal::To(40), 3, 0), MOST - 1, "never more than the keys can name");
        assert_eq!(aim(Goal::By(1), 3, 1), 2);
        assert_eq!(aim(Goal::By(1), 3, 2), 2, "past the last one");
        assert_eq!(aim(Goal::By(-1), 3, 0), 0, "before the first one");
        assert_eq!(aim(Goal::By(-2), 3, 2), 0);
        assert_eq!(aim(Goal::By(i32::MIN), 1, 0), 0);
    }

    #[test]
    fn explorer_and_the_registry_agree() {
        use straight::{agree, bytes};
        // As the registry keeps one: the first three parts the other way about.
        let id = windows::core::GUID::from_u128(0x00112233_4455_6677_8899_aabbccddeeff);
        let kept = [0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];
        assert_eq!(bytes(&id), kept);
        let (a, b) = ([1u8; 16], [2u8; 16]);
        assert!(agree(&[a, b], &[a, b].concat()));
        assert!(!agree(&[a, b], &[b, a].concat()), "another order");
        assert!(!agree(&[a, b], &a), "one more than listed");
        assert!(agree(&[a], &[]), "one desktop, never listed");
        assert!(!agree(&[a, b], &[]));
        assert!(!agree(&[], &[]));
    }

    #[test]
    fn back_goes_to_the_one_before() {
        assert_eq!(before(3, 2, 0), Some(0));
        assert_eq!(before(3, 2, 2), None, "the same one");
        assert_eq!(before(2, 0, 2), None, "it was removed");
        assert_eq!(before(3, 0, usize::MAX), None, "none yet");
    }
}
