//! What is selected in a File Explorer window: for the quick look, which shows the file Space is pressed on.
//!
//! Explorer lists its windows (`IShellWindows`), each tab as one of its own in the same top-level window. The tab that
//! shows is the one whose window is visible; its view says which items are selected. Asked for on a worker: Explorer
//! answers from its own process.

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{IShellBrowser, IShellItemArray, IShellWindows, SID_STopLevelBrowser, SIGDN_FILESYSPATH, SVGIO_SELECTION, ShellWindows};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetParent, GetWindowThreadProcessId, GUITHREADINFO, IsWindowVisible};
use windows::core::Interface;

/// A File Explorer window's class.
const EXPLORER: &str = "CabinetWClass";
/// The list of files in it is a window of the first class in one of the second (there are others of the first: the
/// panes beside the list). While a file is renamed, or the address or the search is typed into, another window has the
/// keyboard.
const LIST: (&str, &str) = ("DirectUIHWND", "SHELLDLL_DefView");

fn class_is(h: HWND, name: &str) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    n == name.len() && buf[..n].iter().zip(name.bytes()).all(|(a, b)| *a == b as u16)
}

/// Whether the keyboard is on the list of files of a File Explorer window in front. Asked by the keyboard hook before it
/// takes Space, so it neither waits nor allocates: two calls that Windows answers from what it already knows.
pub fn list_has_keyboard() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || !class_is(fg, EXPLORER) {
            return false;
        }
        let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(GetWindowThreadProcessId(fg, None), &mut g).is_ok()
            && !g.hwndFocus.is_invalid()
            && class_is(g.hwndFocus, LIST.0)
            && GetParent(g.hwndFocus).is_ok_and(|p| class_is(p, LIST.1))
    }
}

/// Where the keyboard is in the window in front, for `hull probe selected`: the window's class, the class of what has
/// the keyboard in it, and of what that is in.
pub fn keyboard_on() -> String {
    unsafe {
        let fg = GetForegroundWindow();
        let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let _ = GetGUIThreadInfo(GetWindowThreadProcessId(fg, None), &mut g);
        let class = |h: HWND| if h.is_invalid() { "nothing".to_string() } else { crate::util::class_name(h) };
        format!("{} > {} in {}", class(fg), class(g.hwndFocus), class(GetParent(g.hwndFocus).unwrap_or_default()))
    }
}

/// The paths of the files selected in the File Explorer window `top`, in the tab that shows (empty: nothing is selected,
/// it is no such window, or what is selected is no file on a disk).
pub fn files(top: HWND) -> Vec<String> {
    let top = top.0 as isize;
    // On a thread of its own, in a single-threaded apartment: a view is asked for its window, and that is a call COM
    // lets only such a thread make.
    let asked = std::thread::Builder::new().name("hull-selected".into()).spawn(move || unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = selection(HWND(top as *mut _)).unwrap_or_default();
        if hr.is_ok() {
            CoUninitialize();
        }
        out
    });
    asked.ok().and_then(|t| t.join().ok()).unwrap_or_default()
}

unsafe fn selection(top: HWND) -> Option<Vec<String>> {
    unsafe {
        let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok()?;
        for i in 0..all.Count().ok()? {
            let Ok(window) = all.Item(&VARIANT::from(i)) else { continue };
            let Ok(browser) = window.cast::<IServiceProvider>().and_then(|s| s.QueryService::<IShellBrowser>(&SID_STopLevelBrowser)) else { continue };
            let Ok(tab) = browser.GetWindow() else { continue };
            if GetAncestor(tab, GA_ROOT) != top || !IsWindowVisible(tab).as_bool() {
                continue;
            }
            let Ok(view) = browser.QueryActiveShellView() else { continue };
            let Ok(items) = view.GetItemObject::<IShellItemArray>(SVGIO_SELECTION) else { return Some(Vec::new()) };
            let mut out = Vec::new();
            for j in 0..items.GetCount().unwrap_or(0) {
                let Ok(name) = items.GetItemAt(j).and_then(|it| it.GetDisplayName(SIGDN_FILESYSPATH)) else { continue };
                if let Ok(s) = name.to_string() {
                    out.push(s);
                }
                CoTaskMemFree(Some(name.0 as *const _));
            }
            return Some(out);
        }
        None
    }
}

/// The File Explorer windows that are open, for `hull probe selected`.
pub fn explorers() -> Vec<HWND> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let v = unsafe { &mut *(l.0 as *mut Vec<HWND>) };
        if class_is(h, EXPLORER) && unsafe { IsWindowVisible(h).as_bool() } {
            v.push(h);
        }
        true.into()
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize));
    }
    v
}
