//! Starting an app, so that it opens in front and has the keyboard.
//!
//! Windows lets a new program come forward only when the one in front started it. Hull's dock never takes the focus, so it
//! is not: programs would open behind the window in use. Hull therefore hands its right on, and watches for the app's
//! window for a while and brings it forward itself when Windows did not. A window the user has gone to meanwhile is left in
//! front.
//!
//! Starting happens on a thread of its own: Windows can take its time over it, and the dock has to answer meanwhile.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{FILETIME, HWND};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::with_app;
use crate::sys::{self, apps::{self, Entry, Target}, tasks::Task};
use crate::util;

pub const TIMER_OPENING: usize = 46;
/// How often the windows are looked at meanwhile.
const EVERY_MS: u32 = 120;
/// How long a program may take to show its window, and how long its later ones (after a splash screen) are still brought
/// forward.
const PATIENCE: Duration = Duration::from_secs(20);
const AFTER: Duration = Duration::from_secs(3);

/// What is known of the app that was started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Want {
    pub exe: Option<String>,
    pub id: Option<String>,
}

impl Want {
    pub fn of(target: &Target) -> Want {
        match target {
            Target::Packaged(id) => Want { id: Some(id.clone()), exe: None },
            // A document opens in some other program.
            Target::Path(p) if p.to_ascii_lowercase().ends_with(".exe") => Want { exe: Some(p.clone()), id: None },
            _ => Want::default(),
        }
    }

    /// Whether a window's program (and app ID) is the app's: the same, or one beside or below it, as a starter's is. With
    /// nothing known, any is. Pure.
    fn fits(&self, exe: Option<&str>, id: Option<&str>) -> bool {
        if self.exe.is_none() && self.id.is_none() {
            return true;
        }
        if self.id.as_deref().is_some_and(|w| id.is_some_and(|i| i.eq_ignore_ascii_case(w))) {
            return true;
        }
        let (Some(want), Some(exe)) = (&self.exe, exe) else { return false };
        let (want, exe) = (want.to_lowercase(), exe.to_lowercase());
        let folder = want.rsplit_once('\\').map(|f| f.0).unwrap_or("");
        // Windows' own folder holds programs that have nothing to do with each other.
        want == exe || (folder.matches('\\').count() > 1 && !folder.contains("\\windows\\") && exe.starts_with(&format!("{folder}\\")))
    }
}

struct Opening {
    want: Want,
    until: Instant,
    /// When it was asked for, to tell the programs started since.
    since: u64,
    /// The window in front then, and those that were open.
    front: isize,
    known: HashSet<isize>,
    /// Seen in front: not touched again.
    came: HashSet<isize>,
}

thread_local! {
    static OPENING: RefCell<Option<Opening>> = const { RefCell::new(None) };
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

/// Whether the program of a window was started after `since`.
fn started_since(pid: u32, since: u64) -> bool {
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let (mut c, mut e, mut k, mut u) = Default::default();
        let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(h);
        ok && ticks(c) >= since
    }
}

/// Starts something (`f`, on a thread of its own) whose window is to come to the front.
pub fn start(name: &str, want: Want, f: impl FnOnce() -> Result<(), String> + Send + 'static) {
    let front = sys::tasks::front();
    let known = sys::tasks::list().iter().map(|t| t.hwnd.0 as isize).collect();
    let since = ticks(unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() });
    OPENING.with(|o| *o.borrow_mut() = Some(Opening { want, until: Instant::now() + PATIENCE, since, front: front.0 as isize, known, came: HashSet::new() }));
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if let Some(h) = with_app(|a| a.taskbar.hwnd) {
            let _ = SetTimer(Some(h), TIMER_OPENING, EVERY_MS, None);
        }
    }
    let name = name.to_string();
    let _ = std::thread::Builder::new().name("hull-launch".into()).spawn(move || {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let r = f();
        if let Err(e) = &r {
            super::ui_call(stop);
            if !refused_by_user(e) {
                let text = format!("Could not open {name}");
                super::ui_call(move || super::island::hint(super::draw::icon::WARN, text));
            }
        }
        super::post_mail(super::Mail::Log(match r {
            Ok(()) => format!("started {name}"),
            Err(e) => format!("not started: {e}"),
        }));
    });
}

/// Whether nothing went wrong: somebody said no when Windows asked whether the program may make changes
/// (`ERROR_CANCELLED`). Pure.
fn refused_by_user(e: &str) -> bool {
    e.contains("0x800704C7")
}

/// Starts an app or opens a file that search listed.
pub fn entry(e: Entry) {
    let want = match &e.link {
        Some((program, _)) => Want::of(&Target::Path(program.clone())),
        None => Want::of(&e.target),
    };
    start(&e.name.clone(), want, move || apps::launch_entry(&e));
}

/// Starts what an app ID or a path stands for.
pub fn target(t: Target) {
    start("the app", Want::of(&t), move || apps::launch(&t));
}

/// Starts a program by its path.
pub fn program(path: String, args: String) {
    let name = util::file_name(&path).to_string();
    start(name.strip_suffix(".exe").unwrap_or(&name), Want { exe: Some(path.clone()), id: None }, move || apps::run_program(&path, &args));
}

/// Opens a Settings page or any other address.
pub fn uri(uri: impl Into<String>) {
    let uri = uri.into();
    start("the page", Want::default(), move || apps::open_uri(&uri));
}

/// What a key that opens something is set to.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// An address: a site, or anything else Windows has a program for ("mailto:").
    Address(String),
    /// A program or a file, and what it is started with.
    Program(String, String),
    /// An app by its name, as the search lists it.
    App(String),
}

/// How what the user set is read (None: nothing is set). What has a scheme is an address, what ends as a program does or
/// is a path is a program with what follows it, and any other words are an app's name. Pure.
pub fn reads_as(target: &str) -> Option<Kind> {
    let t = target.trim();
    if t.is_empty() {
        return None;
    }
    // "https:", "mailto:" and "ms-settings:", but not the "C:" of a path.
    let scheme = t.split_once(':').map(|s| s.0).filter(|s| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)));
    if scheme.is_some() {
        return Some(Kind::Address(t.to_string()));
    }
    let low = t.to_ascii_lowercase();
    // A path may have spaces in it: the program ends where its kind of file is named.
    let end = [".exe", ".bat", ".cmd", ".lnk", ".msc"].iter().filter_map(|e| low.match_indices(e).map(|m| m.0 + e.len()).find(|i| low[*i..].chars().next().is_none_or(|c| c == ' '))).min();
    Some(match end {
        Some(i) => Kind::Program(t[..i].to_string(), t[i..].trim().to_string()),
        None if t.contains(['\\', '/']) => Kind::Program(t.to_string(), String::new()),
        None => Kind::App(t.to_string()),
    })
}

/// A key for an app or a site (`config::OPENS`, by its name in the file): opens what it is set to, and says so when
/// nothing is.
pub fn slot(name: &str) {
    let Some(i) = super::config::OPENS.iter().position(|o| o.toml == name) else { return };
    let label = super::config::OPENS[i].label;
    let set = super::config::get().opens[i].clone();
    match reads_as(&set) {
        Some(Kind::Address(a)) => uri(a),
        Some(Kind::Program(p, args)) => program(p, args),
        Some(Kind::App(app)) => start(&app.clone(), Want::default(), move || {
            let all = apps::list_apps();
            let low = app.to_lowercase();
            let found = all.iter().find(|e| e.is_app && e.name.to_lowercase() == low).or_else(|| all.iter().find(|e| e.is_app && e.name.to_lowercase().starts_with(&low)));
            match found {
                Some(e) => apps::launch_entry(e),
                None => Err(format!("no app is called {app}")),
            }
        }),
        // The browser that opens links is the one meant.
        None if name == "browser" => start("the browser", Want::default(), || match apps::default_browser() {
            Some(p) => apps::run_program(&p, ""),
            None => apps::open_uri("https://"),
        }),
        None => super::island::hint(super::draw::icon::KEYBOARD, format!("Nothing is set for {label}: see Hull settings, Shortcuts")),
    }
}

fn stop() {
    OPENING.with(|o| o.borrow_mut().take());
    if let Some(h) = with_app(|a| a.taskbar.hwnd) {
        unsafe {
            let _ = KillTimer(Some(h), TIMER_OPENING);
        }
    }
}

/// Whether the app's window may take the front from this one: the one that was there when it was asked for, one of Hull's,
/// the desktop, or nothing. Any other the user went to.
fn may_take(o: &Opening, fg: HWND) -> bool {
    fg.is_invalid()
        || fg.0 as isize == o.front
        || util::window_pid(fg) == std::process::id()
        || matches!(util::class_name(fg).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd")
        // A window of the app itself, such as its splash screen.
        || !o.known.contains(&(fg.0 as isize)) && started_since(util::window_pid(fg), o.since)
}

/// The timer, or a window that flashes: one Windows did not let come forward.
pub fn look(flashes: Option<HWND>) {
    if OPENING.with(|o| o.borrow().is_none()) {
        return;
    }
    if flashes.is_none() {
        super::taskbar::refresh_tasks();
    }
    let open: Vec<(Task, Option<String>)> =
        with_app(|a| a.taskbar.tasks.iter().map(|t| (t.clone(), a.taskbar.app_ids.get(&(t.hwnd.0 as isize)).cloned().flatten())).collect()).unwrap_or_default();
    let fg = sys::tasks::front();
    let (bring, over) = OPENING.with(|o| {
        let mut o = o.borrow_mut();
        let Some(o) = o.as_mut() else { return (None, false) };
        let mut bring = None;
        for (t, id) in &open {
            let k = t.hwnd.0 as isize;
            let new = !o.known.contains(&k);
            // Hull's own are not what was started.
            if o.came.contains(&k) || !(new && !t.minimized || flashes == Some(t.hwnd)) || t.pid == std::process::id() {
                continue;
            }
            if !(o.want.fits(t.exe.as_deref(), id.as_deref()) || new && started_since(t.pid, o.since)) {
                continue;
            }
            if sys::tasks::in_front(t.hwnd) {
                o.came.insert(k);
                o.until = o.until.min(Instant::now() + AFTER);
            } else if may_take(o, fg) {
                bring = Some(t.hwnd);
            }
        }
        (bring, Instant::now() > o.until)
    });
    if let Some(h) = bring {
        crate::log!("opening: brought to the front");
        sys::tasks::activate(h);
    }
    if over {
        stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_no_to_windows_is_no_failure() {
        let said = |code: i32| format!("could not open taskmgr.exe: {}", windows::core::Error::from_hresult(windows::core::HRESULT(code)));
        assert!(refused_by_user(&said(0x800704C7u32 as i32)));
        assert!(!refused_by_user(&said(0x80070002u32 as i32)));
    }

    #[test]
    fn what_a_key_opens_is_read_from_how_it_is_written() {
        let program = |p: &str, a: &str| Some(Kind::Program(p.into(), a.into()));
        assert_eq!(reads_as("https://example.com/#chat"), Some(Kind::Address("https://example.com/#chat".into())));
        assert_eq!(reads_as("mailto:"), Some(Kind::Address("mailto:".into())));
        assert_eq!(reads_as("ms-settings:display"), Some(Kind::Address("ms-settings:display".into())));
        assert_eq!(reads_as("wt.exe"), program("wt.exe", ""));
        assert_eq!(reads_as("wt.exe -p PowerShell"), program("wt.exe", "-p PowerShell"));
        assert_eq!(reads_as(r"C:\Program Files\Alacritty\alacritty.exe --title main"), program(r"C:\Program Files\Alacritty\alacritty.exe", "--title main"));
        assert_eq!(reads_as(r"C:\Tools\run.exe.config\go.CMD  /k dir"), program(r"C:\Tools\run.exe.config\go.CMD", "/k dir"));
        assert_eq!(reads_as(r"notepad.exe C:\My notes\todo.txt"), program("notepad.exe", r"C:\My notes\todo.txt"));
        assert_eq!(reads_as(r"C:\My notes\todo.txt"), program(r"C:\My notes\todo.txt", ""), "a file opens in its program");
        assert_eq!(reads_as("Docker Desktop"), Some(Kind::App("Docker Desktop".into())));
        assert_eq!(reads_as(" 1Password "), Some(Kind::App("1Password".into())));
        assert_eq!(reads_as("  "), None);
        // Everything Hull comes with is one of them.
        for o in &crate::ui::config::OPENS {
            assert_eq!(reads_as(o.comes).is_none(), o.comes.is_empty(), "{}", o.toml);
            assert!(crate::ui::commands::find(&format!("open-{}", o.toml)).is_some(), "{} has a command", o.toml);
        }
    }

    #[test]
    fn whose_window_it_is() {
        let exe = |p: &str| Want { exe: Some(p.into()), id: None };
        assert!(exe(r"C:\Apps\Discord\Update.exe").fits(Some(r"c:\apps\discord\app-1.0\Discord.exe"), None), "a starter's app");
        assert!(!exe(r"C:\Apps\Discord\Update.exe").fits(Some(r"C:\Apps\Other\other.exe"), None));
        assert!(!exe(r"C:\Windows\System32\charmap.exe").fits(Some(r"C:\Windows\System32\notepad.exe"), None));
        assert!(!exe(r"C:\tool.exe").fits(Some(r"C:\Apps\Other\other.exe"), None), "not everything on the disk");
        let id = Want { id: Some("Calc_8!App".into()), exe: None };
        assert!(id.fits(Some("ApplicationFrameHost.exe"), Some("calc_8!app")) && !id.fits(None, None));
        assert!(Want::default().fits(None, None), "a page opens in any program");
        assert_eq!(Want::of(&Target::Path(r"C:\a.pdf".into())), Want::default());
    }
}
