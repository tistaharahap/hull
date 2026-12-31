//! Brave and Chrome in the theme's colour. Chromium has one way to be coloured from outside while it runs: the policy
//! `BrowserThemeColor`, a colour its frame and tabs are made from. It reads policies of the user's own part of the registry
//! too, and reads them again when started with `--refresh-platform-policy`, which a running browser hears.
//!
//! Two prices, and why this is a switch of its own:
//! - A browser with any policy says "Managed by your organization" in its menu.
//! - Windows lets only an administrator write policies. So once, with Windows asking the user (`ask`), Hull has the
//!   browser's key made and this user allowed to set values in that one key. From then on Hull writes the colour as the
//!   user. Other programs of the user could then write that browser's policies too; without the policy the browser shows
//!   the theme it had.

use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HLOCAL, HWND, LPARAM, LocalFree};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, SE_REGISTRY_KEY, SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W};
use windows::Win32::Security::{ACL, DACL_SECURITY_INFORMATION, GetTokenInformation, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetCurrentProcess, INFINITE, OpenProcessToken, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};

use super::follow::reg;

pub struct Browser {
    pub id: &'static str,
    pub name: &'static str,
    /// Where its policies are, in the user's part of the registry.
    key: &'static str,
    exe: &'static str,
}

pub const ALL: [Browser; 2] = [
    Browser { id: "brave", name: "Brave", key: r"Software\Policies\BraveSoftware\Brave", exe: "brave.exe" },
    Browser { id: "chrome", name: "Chrome", key: r"Software\Policies\Google\Chrome", exe: "chrome.exe" },
];

const POLICY: &str = "BrowserThemeColor";

/// What the policy is given for a colour. Pure.
pub fn written(colour: u32) -> String {
    format!("#{:06X}", colour & 0xff_ffff)
}

impl Browser {
    /// Where it is installed, if it is.
    pub fn path(&self) -> Option<String> {
        let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{}", self.exe);
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| reg::text(root, &key, "")).map(|p| p.trim_matches('"').to_string()).filter(|p| std::path::Path::new(p).is_file())
    }

    /// The colour its policy asks for now.
    pub fn colour(&self) -> Option<String> {
        reg::text(HKEY_CURRENT_USER, self.key, POLICY)
    }

    /// Whether Windows lets this user set values where its policies are.
    pub fn allowed(&self) -> bool {
        let mut h = HKEY::default();
        unsafe {
            let ok = RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(self.key), None, KEY_SET_VALUE, &mut h) == ERROR_SUCCESS;
            if ok {
                let _ = RegCloseKey(h);
            }
            ok
        }
    }

    /// Whether one of its windows is open.
    fn running(&self, path: &str) -> bool {
        unsafe extern "system" fn each(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let (path, found) = unsafe { &mut *(lparam.0 as *mut (&str, bool)) };
            if crate::util::class_name(hwnd) == "Chrome_WidgetWin_1" && crate::util::process_path(crate::util::window_pid(hwnd)).is_some_and(|p| p.eq_ignore_ascii_case(path)) {
                *found = true;
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut with = (path, false);
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut with as *mut _ as isize));
        }
        with.1
    }

    /// Has the browser that runs read its policies again. One that does not run reads them when it starts.
    fn refresh(&self) {
        let Some(path) = self.path() else { return };
        if !self.running(&path) {
            return;
        }
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 8;
        let done = std::process::Command::new(&path).args(["--refresh-platform-policy", "--no-startup-window"]).creation_flags(DETACHED_PROCESS).spawn();
        crate::log!("follow: {} asked to read its policies again: {}", self.name, if done.is_ok() { "sent" } else { "could not start it" });
    }

    /// Gives it the colour. `ours`: Hull wrote the policy that is there. False: left alone (not installed, not allowed yet,
    /// or the policy is somebody else's).
    pub fn take(&self, colour: u32, ours: bool) -> bool {
        if self.path().is_none() {
            return false;
        }
        let now = self.colour();
        if now.is_some() && !ours {
            crate::log!("follow: {} has a colour by policy that is not Hull's: left as it is", self.name);
            return false;
        }
        let want = written(colour);
        if now.as_deref() != Some(&want) {
            let bytes: Vec<u8> = crate::util::wide(&want).iter().flat_map(|u| u.to_le_bytes()).collect();
            if !reg::set(self.key, POLICY, REG_SZ.0, &bytes) {
                crate::log!("follow: {}: Windows does not let Hull write its policy yet (Settings, Look: Allow)", self.name);
                return false;
            }
            self.refresh();
        }
        true
    }

    /// Takes Hull's policy away again. The key stays, and with it that Hull may write there: switched on again, Windows
    /// need not ask again.
    pub fn give_back(&self) {
        if self.colour().is_none() {
            return;
        }
        reg::delete(self.key, POLICY);
        self.refresh();
    }

    /// The key made for the policy goes too, when nothing else is in it, and with it what the user was allowed there
    /// (`hull --restore`). A key that is somebody else's does not let itself be removed.
    pub fn forget(&self) {
        reg::drop_if_empty(self.key);
        if let Some((maker, _)) = self.key.rsplit_once('\\') {
            reg::drop_if_empty(maker);
        }
    }
}

/// The installed browsers Windows does not let Hull colour yet.
pub fn locked() -> Vec<&'static Browser> {
    ALL.iter().filter(|b| b.path().is_some() && !b.allowed()).collect()
}

/// This user, as Windows writes who somebody is ("S-1-5-21-...").
fn me() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut buf = vec![0u8; 256];
        let mut len = 0u32;
        let read = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut len);
        let _ = CloseHandle(token);
        read.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0 as *mut _)));
        sid
    }
}

/// A user's own id, and nothing else. Pure.
pub fn is_user(sid: &str) -> bool {
    sid.strip_prefix("S-1-5-21-").is_some_and(|rest| rest.split('-').count() == 4 && rest.split('-').all(|n| !n.is_empty() && n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit())))
}

/// Makes a key and lets one user read it, set values in it and delete it; whoever could do what before still can. Under
/// `Policies` only an administrator can do this.
pub fn grant(root: HKEY, key: &str, sid: &str) -> Result<(), String> {
    const DELETE: u32 = 0x0001_0000;
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    unsafe {
        let mut h = HKEY::default();
        let made = RegCreateKeyExW(root, &HSTRING::from(key), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS(KEY_READ.0 | READ_CONTROL | WRITE_DAC), None, &mut h, None);
        if made != ERROR_SUCCESS {
            return Err(format!("the key could not be made: {made:?}"));
        }
        let done = (|| {
            let (mut old, mut about) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
            let read = GetSecurityInfo(HANDLE(h.0), SE_REGISTRY_KEY, DACL_SECURITY_INFORMATION, None, None, Some(&mut old), None, Some(&mut about));
            if read != ERROR_SUCCESS {
                return Err(format!("who may use it could not be read: {read:?}"));
            }
            let mut who = PSID::default();
            let named = ConvertStringSidToSidW(&HSTRING::from(sid), &mut who);
            let mut new = std::ptr::null_mut::<ACL>();
            let out = match named {
                Err(e) => Err(format!("no such user: {e}")),
                Ok(()) => {
                    let entry = EXPLICIT_ACCESS_W {
                        grfAccessPermissions: KEY_QUERY_VALUE.0 | KEY_SET_VALUE.0 | DELETE,
                        grfAccessMode: GRANT_ACCESS,
                        grfInheritance: NO_INHERITANCE,
                        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_USER, ptstrName: PWSTR(who.0 as *mut u16), ..Default::default() },
                    };
                    match SetEntriesInAclW(Some(&[entry]), Some(old), &mut new) {
                        ERROR_SUCCESS => match SetSecurityInfo(HANDLE(h.0), SE_REGISTRY_KEY, DACL_SECURITY_INFORMATION, None, None, Some(new), None) {
                            ERROR_SUCCESS => Ok(()),
                            e => Err(format!("who may use it could not be written: {e:?}")),
                        },
                        e => Err(format!("who may use it could not be worked out: {e:?}")),
                    }
                }
            };
            for p in [about.0, who.0, new as *mut core::ffi::c_void] {
                if !p.is_null() {
                    let _ = LocalFree(Some(HLOCAL(p)));
                }
            }
            out
        })();
        let _ = RegCloseKey(h);
        done
    }
}

/// `hull --let-browser-follow <user> <browser>...`, started as an administrator by `ask`: lets that user write the colour
/// policy of those browsers. The user is named because the administrator who confirms may be somebody else.
pub fn allow(args: &[String]) -> Result<usize, String> {
    let sid = args.first().filter(|s| is_user(s)).ok_or("no user named")?;
    let mut done = 0;
    for b in ALL.iter().filter(|b| args[1..].iter().any(|a| a == b.id)) {
        grant(HKEY_USERS, &format!("{sid}\\{}", b.key), sid).map_err(|e| format!("{}: {e}", b.name))?;
        done += 1;
    }
    Ok(done)
}

/// Has Windows ask the user whether Hull may (the prompt for changes to the PC), and waits for the answer. True: every
/// installed browser can be coloured now.
pub fn ask() -> bool {
    use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    let ids: Vec<&str> = locked().iter().map(|b| b.id).collect();
    if ids.is_empty() {
        return true;
    }
    let (Some(sid), Ok(exe)) = (me(), std::env::current_exe()) else { return false };
    let (verb, file, args) = (HSTRING::from("runas"), HSTRING::from(exe.as_os_str()), HSTRING::from(format!("--let-browser-follow {sid} {}", ids.join(" "))));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    unsafe {
        // Refused at the prompt: nothing was started.
        if ShellExecuteExW(&mut info).is_err() || info.hProcess.is_invalid() {
            crate::log!("follow: the browsers were not allowed: Windows' prompt was refused");
            return false;
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = CloseHandle(info.hProcess);
    }
    let left = locked();
    crate::log!("follow: the browsers Hull may colour now: {}", if left.is_empty() { "all that are installed".to_string() } else { format!("not {}", left.iter().map(|b| b.name).collect::<Vec<_>>().join(", ")) });
    left.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_as_the_policy_wants_it() {
        assert_eq!(written(0x0c1821), "#0C1821");
        assert_eq!(written(0xff00_00ff), "#0000FF");
    }

    #[test]
    fn only_a_user_is_let_in() {
        assert!(is_user("S-1-5-21-1004336348-1177238915-682003330-1001"));
        for bad in ["", "S-1-5-18", "S-1-5-32-544", "S-1-5-21-1-2-3", "S-1-5-21-1-2-3-4-5", "S-1-5-21-1-2-3-x", "S-1-5-21-1-2-3-4\\Software", "S-1-5-21-1-2--4"] {
            assert!(!is_user(bad), "{bad}");
        }
    }

    /// The same on a key of the user's own: the user is let in, and nobody is let out.
    #[test]
    #[ignore = "makes a key in the registry and asks PowerShell who may use it"]
    fn a_key_takes_one_more_user() {
        let key = format!(r"Software\Hull-test-{}", std::process::id());
        let Some(sid) = me() else { panic!("who am I") };
        assert!(is_user(&sid), "{sid}");
        let rights = |key: &str| {
            let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &format!("(Get-Acl 'HKCU:\\{key}').Access | ForEach-Object {{ '{{0}}|{{1}}|{{2}}|{{3}}' -f $_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]), [int]$_.RegistryRights, $_.AccessControlType, $_.IsInherited }}")]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect::<Vec<_>>()
        };
        assert_eq!(grant(HKEY_CURRENT_USER, &key, &sid), Ok(()));
        let with = rights(&key);
        // Query (1), set (2) and delete (0x10000), for this user, on this key alone.
        assert!(with.contains(&format!("{sid}|65539|Allow|False")), "{with:?}");
        // What came down from above is all still there.
        assert!(with.iter().filter(|l| l.ends_with("|True")).count() >= 3, "{with:?}");
        // Twice is once.
        assert_eq!(grant(HKEY_CURRENT_USER, &key, &sid), Ok(()));
        assert_eq!(rights(&key), with);
        reg::drop_if_empty(&key);
        assert!(reg::get(HKEY_CURRENT_USER, &key, "").is_none() && rights(&key).is_empty());
    }
}
