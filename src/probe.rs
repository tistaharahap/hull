//! `hull probe <part>`: each system part on its own, printed as plain text. Every probe is read-only, except `tray`, which
//! runs the tray host for a few seconds beside Explorer (relaying everything to it) and then stops it.

use crate::sys::{self, mode::Mode};
use crate::util;

pub fn run(part: &str, args: &[String]) {
    util::with_mta(|| match part {
        "mode" => mode(),
        "tasks" => tasks(),
        "arrange" => {
            println!("windows that can be gone to (front to back), where each shows, and what lies each way:");
            for l in sys::arrange::describe() {
                println!("  {l}");
            }
            println!("desktops: {:?} (how many, which one is shown, counted from 0)", sys::desktops::read());
            match sys::desktops::asked() {
                Ok(d) => println!("Explorer itself says {d:?}: a desktop is gone to in one step, without the slide"),
                Err(e) => println!("Explorer itself does not say ({e}): a desktop is gone to by Ctrl+Win+arrows, one at a time"),
            }
        }
        "selected" => {
            // Names are the user's: only how many files are selected, and how each ends.
            let all = sys::selected::explorers();
            println!("File Explorer windows: {}", all.len());
            for h in all {
                let files = sys::selected::files(h);
                let ends: Vec<&str> = files.iter().map(|f| util::file_name(f).rsplit_once('.').map_or("", |e| e.1)).collect();
                println!("  {:?}: {} selected, ending in {:?}", h.0, files.len(), ends);
            }
            println!("the keyboard is on a list of files now: {} ({})", sys::selected::list_has_keyboard(), sys::selected::keyboard_on());
        }
        "apps" => apps(args),
        "files" => files(),
        "search" => search(args),
        "audio" => audio(),
        "brightness" => brightness(),
        "status" => status(),
        "notify" => notify(),
        "media" => {
            // Titles are the user's: only whether something plays and the thumbnail's size.
            let now = sys::media::now();
            println!("media session: {}", if now.is_some() { "yes" } else { "none" });
            if let Some(n) = now {
                println!("playing: {}", n.playing);
                println!("thumbnail: {:?}", sys::media::thumbnail(160).map(|i| (i.w, i.h)));
            }
        }
        "startup" => startup(),
        "taskbars" => taskbars(),
        "tray" => tray(args),
        "update" => update(),
        "follow" => print!("{}", sys::follow::report()),
        "all" => {
            for p in ["mode", "tasks", "audio", "brightness", "status", "notify", "startup", "taskbars"] {
                println!("\n===== {p} =====");
                run(p, &[]);
            }
            println!("\n===== apps =====");
            apps(&["10".to_string()]);
        }
        _ => {
            eprintln!("unknown part '{part}'. Parts: mode tasks arrange selected apps files search audio brightness status notify startup taskbars tray update follow all");
        }
    })
}

/// Asks GitHub, and tries this version's download and its check. Nothing is installed.
fn update() {
    use sys::update as u;
    println!("installed by the installer: {}", u::installed());
    println!("newer than {}: {:?}", env!("CARGO_PKG_VERSION"), u::newer());
    if let Some(v) = u::parse(env!("CARGO_PKG_VERSION")) {
        println!("this version's installer, downloaded and checked: {:?}", u::fetch(v));
        u::clean();
    }
}

fn mode() {
    let m = sys::mode::detect();
    println!("mode: {:?}", m);
    println!("shell window owner: {}", sys::mode::shell_owner());
    if m == Mode::Beside {
        println!("(Hull would run beside Explorer: nothing of Explorer's is changed unless asked)");
    }
}

fn tasks() {
    let t = sys::tasks::list();
    println!("{} task windows (front to back):", t.len());
    for t in t {
        let exe = t.exe.as_deref().map(util::file_name).unwrap_or("?");
        println!("  {:<24} {}{}", exe, t.title.chars().take(70).collect::<String>(), if t.minimized { "  [minimized]" } else { "" });
    }
}

fn apps(args: &[String]) {
    let started = std::time::Instant::now();
    let apps = std::thread::spawn(sys::apps::list_apps).join().unwrap_or_default();
    let packaged = apps.iter().filter(|a| matches!(a.target, sys::apps::Target::Packaged(_))).count();
    let linked = apps.iter().filter(|a| a.link.is_some()).count();
    let shell_only = apps.iter().filter(|a| matches!(a.target, sys::apps::Target::Shell(_)) && a.link.is_none() && sys::apps::split_known_folder(match &a.target { sys::apps::Target::Shell(s) => s, _ => "" }).is_none()).count();
    println!("{} apps ({} Store apps, {} with a shortcut target, {} that only the shell's namespace can start) in {:?}", apps.len(), packaged, linked, shell_only, started.elapsed());
    let n: usize = args.first().and_then(|a| a.parse().ok()).unwrap_or(25);
    for a in apps.iter().take(n) {
        println!("  {:<40} {:?}", a.name, a.target);
    }
}

fn files() {
    let started = std::time::Instant::now();
    let f = sys::index::read_all();
    println!("{} files and folders indexed in {:?}", f.iter().map(|f| f.len()).sum::<usize>(), started.elapsed());
}

fn search(args: &[String]) {
    let q = args.join(" ");
    let started = std::time::Instant::now();
    let apps = std::thread::spawn(sys::apps::list_apps).join().unwrap_or_default();
    let files = sys::index::read_all();
    let built = started.elapsed();
    let t = std::time::Instant::now();
    let hits = sys::find::search(&apps, &files, &q, 15);
    println!("index of {} entries built in {:?}; query '{}' took {:?}", apps.len() + files.iter().map(|f| f.len()).sum::<usize>(), built, q, t.elapsed());
    for (_, h) in hits {
        println!("  {} {:<40} {:?}", if h.is_app { "app " } else { "file" }, h.name, h.target);
    }
}

fn audio() {
    match sys::audio::get() {
        Some(v) => println!("volume {:.0}%{}", v.level * 100.0, if v.muted { " (muted)" } else { "" }),
        None => println!("no audio output"),
    }
}

fn brightness() {
    let t = std::time::Instant::now();
    match sys::brightness::get() {
        Some(b) => println!("screen brightness {b}% (WMI, {:?})", t.elapsed()),
        None => println!("no WMI brightness control on this screen ({:?})", t.elapsed()),
    }
}

fn status() {
    println!("wifi radio: {:?}", sys::status::wifi());
    println!("bluetooth radio: {:?}", sys::status::bluetooth());
    match sys::status::network() {
        Some(n) => println!("network: {} ({}, internet: {})", n.name, if n.wifi { "Wi-Fi" } else { "wired/other" }, n.internet),
        None => println!("network: not connected"),
    }
    match sys::status::battery() {
        Some(b) => println!("battery: {:?}% charging {} on AC {}", b.percent, b.charging, b.on_ac),
        None => println!("battery: none"),
    }
    println!("dark mode: {}", sys::status::dark_mode());
}

fn notify() {
    let a = sys::notify::access();
    println!("notification access: {:?}", a);
    if a == sys::notify::Access::Allowed {
        match sys::notify::list() {
            // Texts are the user's: only counts and app names are printed.
            Ok(l) => {
                println!("{} notifications in Windows' list", l.len());
                for t in l.iter().take(10) {
                    let logo = t.logo.as_ref().map(|i| format!("logo {}x{}", i.w, i.h)).unwrap_or_else(|| "no logo".into());
                    println!("  from {} ({} chars, {logo})", if t.app.is_empty() { "?" } else { &t.app }, t.title.len() + t.body.len());
                }
            }
            Err(e) => println!("could not read the list: {e}"),
        }
    } else {
        println!("(turn on Settings > Privacy & security > Notifications > 'Let apps access your notifications' to allow it)");
    }
}

fn startup() {
    let items = sys::startup::list();
    println!("{} startup entries (what Hull would run in Shell mode):", items.len());
    for i in items {
        println!("  {} {:<14?} {:<28} {}", if i.enabled { "on " } else { "off" }, i.source, i.name, i.command.chars().take(80).collect::<String>());
    }
}

fn taskbars() {
    let t = sys::appbar::explorer_taskbars();
    println!("{} Explorer taskbar windows", t.len());
    for h in t {
        println!("  {} visible {}", util::class_name(h), unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool() });
    }
}

/// Runs the tray host beside Explorer for N seconds (default 8), relaying everything, then prints what it learned.
fn tray(args: &[String]) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let secs: u64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(8);
    let relay = sys::mode::detect() == Mode::Beside;
    let host = match sys::tray::start(windows::Win32::Foundation::HWND::default(), 0, relay) {
        Ok(h) => h,
        Err(e) => {
            println!("could not start the tray host: {e}");
            return;
        }
    };
    println!("tray host running for {secs} s (relay to Explorer: {relay}); programs are re-adding their icons...");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut msg = MSG::default();
    while std::time::Instant::now() < end {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = MsgWaitForMultipleObjects(None, false, 100, QS_ALLINPUT);
        }
        sys::tray::tick();
    }
    sys::tray::MODEL.with(|m| {
        let m = m.borrow();
        println!("messages seen: appbar {} / notify {} / icon-rect {}; unexpected block sizes: {:?}", m.seen[0], m.seen[1], m.seen[3], m.odd_sizes);
        println!("{} icons:", m.icons.len());
        for i in &m.icons {
            let owner = util::process_path(util::window_pid(i.owner_hwnd())).map(|p| util::file_name(&p).to_string()).unwrap_or_default();
            println!("  {:<24} v{} {}{}{}", owner, i.version, i.tip.lines().next().unwrap_or(""), if i.hidden { " [hidden]" } else { "" }, if i.icon.is_some() { "" } else { " [no picture]" });
        }
    });
    sys::tray::stop();
    let _ = host;
    println!("tray host stopped; icons handed back to Explorer");
}
