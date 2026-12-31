//! Everything Hull can be told to do, in one list: an id, a name, the keys it comes with and what runs. The search
//! palette (`>`), the shortcuts in Settings, the trackpad's clicks and `hull run <id>` all read it, so a command added
//! here is everywhere.
//!
//! Keys are written "Win+Shift+C". "Win" alone is a tap of the Windows key. The user's own are in the settings file
//! (`[keys]`), only where they differ from the ones here.

use windows::Win32::Foundation::HWND;

use super::config::Config;
use super::draw::icon;
use super::{launcher, notif, quick, with_app};
use crate::sys;
use crate::sys::power::Leave;

#[derive(Clone, Copy, Debug)]
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub icon: &'static str,
    /// The shortcuts it comes with, under Windows' own keys (`comes_with` knows the other key sets).
    pub keys: &'static [&'static str],
}

const fn cmd(group: &'static str, id: &'static str, label: &'static str, icon: &'static str, keys: &'static [&'static str]) -> Command {
    Command { id, label, group, icon, keys }
}

const OPEN: &str = "Open";
const APPS: &str = "Apps and sites";
const EDIT: &str = "Copy and paste";
const WIN: &str = "Windows";
const DOCK: &str = "Dock apps";
const SWITCH: &str = "Switches";
const SOUND: &str = "Sound and media";
const CAPTURE: &str = "Capture";
const HULL: &str = "Hull";
const POWER: &str = "Power";

pub const COMMANDS: [Command; 159] = [
    cmd(OPEN, "search", "Search", icon::SEARCH, &["Win", "Win+S", "Win+R"]),
    cmd(OPEN, "commands", "Search commands", icon::SEARCH, &[]),
    cmd(OPEN, "control", "Control centre", icon::CONTROLS, &["Win+A"]),
    cmd(OPEN, "notifications", "Notifications", icon::BELL, &["Win+N"]),
    cmd(OPEN, "calendar", "Calendar", icon::CLOCK, &[]),
    cmd(OPEN, "clipboard", "Clipboard history", icon::CLIPBOARD, &["Win+V"]),
    cmd(OPEN, "shelf", "Shelf", icon::SHELF, &[]),
    cmd(OPEN, "overview", "Task View", icon::GRID, &["Win+Tab"]),
    cmd(OPEN, "files", "File manager", icon::FOLDER, &["Win+E"]),
    cmd(OPEN, "wifi-networks", "Wi-Fi networks", icon::WIFI, &[]),
    cmd(OPEN, "bluetooth-devices", "Bluetooth devices", icon::BLUETOOTH, &[]),
    cmd(OPEN, "mixer", "App volumes and output", icon::MIXER, &[]),
    cmd(OPEN, "project", "Project to a screen", icon::PROJECT, &[]),
    cmd(OPEN, "cast", "Cast", icon::CAST, &[]),
    cmd(OPEN, "keyboard", "Keyboard layouts", icon::KEYBOARD, &[]),
    cmd(OPEN, "eject", "Eject a USB drive", icon::USB, &[]),
    cmd(OPEN, "windows-settings", "Windows settings", icon::SETTINGS, &[]),
    cmd(OPEN, "emoji", "Emoji and symbols", icon::KEYBOARD, &[]),
    cmd(OPEN, "magnify", "Magnifier: zoom in", icon::SEARCH, &[]),
    cmd(OPEN, "magnify-off", "Magnifier: close", icon::SEARCH, &[]),
    // What each opens is the user's to say: `config::OPENS`.
    cmd(APPS, "open-terminal", "Open the terminal", icon::WINDOW, &[]),
    cmd(APPS, "open-browser", "Open the browser", icon::WINDOW, &[]),
    cmd(APPS, "open-editor", "Open the text editor", icon::PENCIL, &[]),
    cmd(APPS, "open-calculator", "Open the calculator", icon::WINDOW, &[]),
    cmd(APPS, "open-activity", "Open the activity monitor", icon::WINDOW, &[]),
    cmd(APPS, "open-notes", "Open notes", icon::PENCIL, &[]),
    cmd(APPS, "open-writer", "Open the writing app", icon::PENCIL, &[]),
    cmd(APPS, "open-passwords", "Open passwords", icon::LOCK, &[]),
    cmd(APPS, "open-docker", "Open containers", icon::WINDOW, &[]),
    cmd(APPS, "open-ai", "Open the AI chat", icon::WINDOW, &[]),
    cmd(APPS, "open-email", "Open email", icon::WINDOW, &[]),
    cmd(APPS, "open-chat", "Open chat", icon::WINDOW, &[]),
    cmd(APPS, "open-music", "Open music", icon::PLAY, &[]),
    cmd(APPS, "open-photos", "Open photos", icon::WINDOW, &[]),
    cmd(APPS, "open-maps", "Open maps", icon::WINDOW, &[]),
    cmd(APPS, "open-x", "Open X", icon::WINDOW, &[]),
    cmd(APPS, "open-youtube", "Open YouTube", icon::PLAY, &[]),
    // The app in front gets its own keys for these (`edit_keys`): for a hand that is used to them under Win.
    cmd(EDIT, "copy", "Copy", icon::CLIPBOARD, &[]),
    cmd(EDIT, "paste", "Paste", icon::CLIPBOARD, &[]),
    cmd(EDIT, "cut", "Cut", icon::CLIPBOARD, &[]),
    cmd(EDIT, "select-all", "Select all", icon::CLIPBOARD, &[]),
    cmd(WIN, "desktop", "Show desktop", icon::DESKTOP, &["Win+D"]),
    cmd(WIN, "minimize-all", "Minimize all windows", icon::MINIMIZE, &["Win+M"]),
    cmd(WIN, "snap", "Snap layouts", icon::WINDOW, &["Win+Z"]),
    cmd(WIN, "snap-left", "Snap left", icon::WINDOW, &["Win+Left"]),
    cmd(WIN, "snap-right", "Snap right", icon::WINDOW, &["Win+Right"]),
    cmd(WIN, "snap-up", "Maximize or snap up", icon::WINDOW, &["Win+Up"]),
    cmd(WIN, "snap-down", "Restore or snap down", icon::WINDOW, &["Win+Down"]),
    cmd(WIN, "focus-left", "Go to the window on the left", icon::CHEVRON_LEFT, &[]),
    cmd(WIN, "focus-right", "Go to the window on the right", icon::CHEVRON, &[]),
    cmd(WIN, "focus-up", "Go to the window above", icon::WINDOW, &[]),
    cmd(WIN, "focus-down", "Go to the window below", icon::WINDOW, &[]),
    cmd(WIN, "swap-left", "Trade places with the window on the left", icon::CHEVRON_LEFT, &[]),
    cmd(WIN, "swap-right", "Trade places with the window on the right", icon::CHEVRON, &[]),
    cmd(WIN, "swap-up", "Trade places with the window above", icon::WINDOW, &[]),
    cmd(WIN, "swap-down", "Trade places with the window below", icon::WINDOW, &[]),
    cmd(WIN, "mark-left", "Mark the left half for the next app", icon::CHEVRON_LEFT, &[]),
    cmd(WIN, "mark-right", "Mark the right half for the next app", icon::CHEVRON, &[]),
    cmd(WIN, "mark-up", "Mark the upper half for the next app", icon::WINDOW, &[]),
    cmd(WIN, "mark-down", "Mark the lower half for the next app", icon::WINDOW, &[]),
    cmd(WIN, "take-out", "Take the window out of the joined ones, or put it back", icon::WINDOW, &[]),
    cmd(WIN, "turn", "Joined windows side by side, or one above the other", icon::WINDOW, &[]),
    cmd(WIN, "even-out", "Equal shares for joined windows", icon::GRID, &[]),
    cmd(WIN, "tidy", "Arrange the windows on this screen, once", icon::GRID, &[]),
    cmd(WIN, "window-to-screen-left", "Move the window to the screen on the left", icon::PROJECT, &[]),
    cmd(WIN, "window-to-screen-right", "Move the window to the screen on the right", icon::PROJECT, &[]),
    cmd(WIN, "window-to-screen-up", "Move the window to the screen above", icon::PROJECT, &[]),
    cmd(WIN, "window-to-screen-down", "Move the window to the screen below", icon::PROJECT, &[]),
    cmd(WIN, "window-wider", "Make the window wider", icon::WINDOW, &[]),
    cmd(WIN, "window-narrower", "Make the window narrower", icon::WINDOW, &[]),
    cmd(WIN, "window-taller", "Make the window taller", icon::WINDOW, &[]),
    cmd(WIN, "window-shorter", "Make the window shorter", icon::WINDOW, &[]),
    cmd(WIN, "window-wider-a-little", "Make the window a little wider", icon::WINDOW, &[]),
    cmd(WIN, "window-narrower-a-little", "Make the window a little narrower", icon::WINDOW, &[]),
    cmd(WIN, "window-taller-a-little", "Make the window a little taller", icon::WINDOW, &[]),
    cmd(WIN, "window-shorter-a-little", "Make the window a little shorter", icon::WINDOW, &[]),
    cmd(WIN, "window-wider-a-lot", "Make the window a lot wider", icon::WINDOW, &[]),
    cmd(WIN, "window-narrower-a-lot", "Make the window a lot narrower", icon::WINDOW, &[]),
    cmd(WIN, "window-taller-a-lot", "Make the window a lot taller", icon::WINDOW, &[]),
    cmd(WIN, "window-shorter-a-lot", "Make the window a lot shorter", icon::WINDOW, &[]),
    cmd(WIN, "minimize-window", "Minimize the window in front", icon::MINIMIZE, &[]),
    cmd(WIN, "maximize-window", "Maximize the window in front, or restore it", icon::WINDOW, &[]),
    cmd(WIN, "fullscreen", "Full screen, where the app has it (F11)", icon::WINDOW, &[]),
    cmd(WIN, "close-window", "Close the window in front", icon::CLOSE, &[]),
    cmd(WIN, "force-quit", "Force quit the app in front", icon::WARN, &[]),
    cmd(WIN, "switch-windows", "Switch to the last window", icon::WINDOW, &[]),
    // Held, its shortcut keeps the switcher open (`sys::keys`): one icon for each app, on whatever desktop.
    cmd(WIN, "switch-apps", "App switcher", icon::GRID, &[]),
    cmd(WIN, "desktop-next", "Next desktop", icon::CHEVRON, &[]),
    cmd(WIN, "desktop-previous", "Previous desktop", icon::CHEVRON_LEFT, &[]),
    cmd(WIN, "desktop-last", "The desktop before this one", icon::CHEVRON_LEFT, &[]),
    cmd(WIN, "desktop-1", "Desktop 1", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-2", "Desktop 2", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-3", "Desktop 3", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-4", "Desktop 4", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-5", "Desktop 5", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-6", "Desktop 6", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-7", "Desktop 7", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-8", "Desktop 8", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-9", "Desktop 9", icon::DESKTOP, &[]),
    cmd(WIN, "desktop-10", "Desktop 10", icon::DESKTOP, &[]),
    cmd(WIN, "window-to-desktop-1", "Move the window to desktop 1", icon::DESKTOP, &["Win+Ctrl+1"]),
    cmd(WIN, "window-to-desktop-2", "Move the window to desktop 2", icon::DESKTOP, &["Win+Ctrl+2"]),
    cmd(WIN, "window-to-desktop-3", "Move the window to desktop 3", icon::DESKTOP, &["Win+Ctrl+3"]),
    cmd(WIN, "window-to-desktop-4", "Move the window to desktop 4", icon::DESKTOP, &["Win+Ctrl+4"]),
    cmd(WIN, "window-to-desktop-5", "Move the window to desktop 5", icon::DESKTOP, &["Win+Ctrl+5"]),
    cmd(WIN, "window-to-desktop-6", "Move the window to desktop 6", icon::DESKTOP, &["Win+Ctrl+6"]),
    cmd(WIN, "window-to-desktop-7", "Move the window to desktop 7", icon::DESKTOP, &["Win+Ctrl+7"]),
    cmd(WIN, "window-to-desktop-8", "Move the window to desktop 8", icon::DESKTOP, &["Win+Ctrl+8"]),
    cmd(WIN, "window-to-desktop-9", "Move the window to desktop 9", icon::DESKTOP, &["Win+Ctrl+9"]),
    cmd(WIN, "window-to-desktop-10", "Move the window to desktop 10", icon::DESKTOP, &[]),
    cmd(DOCK, "app-1", "App 1 on the dock", icon::DOCK, &["Win+1"]),
    cmd(DOCK, "app-2", "App 2 on the dock", icon::DOCK, &["Win+2"]),
    cmd(DOCK, "app-3", "App 3 on the dock", icon::DOCK, &["Win+3"]),
    cmd(DOCK, "app-4", "App 4 on the dock", icon::DOCK, &["Win+4"]),
    cmd(DOCK, "app-5", "App 5 on the dock", icon::DOCK, &["Win+5"]),
    cmd(DOCK, "app-6", "App 6 on the dock", icon::DOCK, &["Win+6"]),
    cmd(DOCK, "app-7", "App 7 on the dock", icon::DOCK, &["Win+7"]),
    cmd(DOCK, "app-8", "App 8 on the dock", icon::DOCK, &["Win+8"]),
    cmd(DOCK, "app-9", "App 9 on the dock", icon::DOCK, &["Win+9"]),
    cmd(SWITCH, "wifi", "Wi-Fi on or off", icon::WIFI, &[]),
    cmd(SWITCH, "bluetooth", "Bluetooth on or off", icon::BLUETOOTH, &[]),
    cmd(SWITCH, "airplane", "Airplane mode", icon::PLANE, &[]),
    cmd(SWITCH, "dnd", "Do not disturb", icon::DND, &[]),
    cmd(SWITCH, "dark", "Dark mode", icon::CONTRAST, &[]),
    cmd(SWITCH, "awake", "Keep awake", icon::CUP, &[]),
    cmd(SWITCH, "hotspot", "Mobile hotspot", icon::HOTSPOT, &[]),
    cmd(SWITCH, "nightlight", "Night light settings", icon::SUNSET, &[]),
    cmd(SWITCH, "gaps", "Gaps around snapped windows", icon::GRID, &[]),
    cmd(SWITCH, "toggle-bar", "Hide the top bar, or keep it shown", icon::WINDOW, &[]),
    cmd(SOUND, "mic", "Mute the microphone", icon::MIC, &[]),
    cmd(SOUND, "mute", "Mute", icon::SPEAKER, &[]),
    cmd(SOUND, "next-output", "Switch sound output", icon::HEADPHONES, &[]),
    cmd(SOUND, "volume-up", "Volume up", icon::VOLUME, &[]),
    cmd(SOUND, "volume-down", "Volume down", icon::VOLUME, &[]),
    cmd(SOUND, "play", "Play or pause", icon::PLAY, &[]),
    cmd(SOUND, "next", "Next track", icon::NEXT, &[]),
    cmd(SOUND, "previous", "Previous track", icon::PREV, &[]),
    cmd(CAPTURE, "screenshot", "Screenshot", icon::CROP, &[]),
    cmd(CAPTURE, "text", "Screenshot to text", icon::TEXT, &[]),
    cmd(CAPTURE, "record", "Record the screen", icon::RECORD, &[]),
    cmd(CAPTURE, "color-picker", "Colour picker", icon::DROPPER, &["Win+Shift+C"]),
    cmd(HULL, "settings", "Hull settings", icon::SLIDERS, &[]),
    cmd(HULL, "shortcuts", "Hull's shortcuts", icon::KEYBOARD, &[]),
    cmd(HULL, "next-theme", "Next theme", icon::CONTRAST, &[]),
    cmd(HULL, "edit-controls", "Edit the control centre", icon::PENCIL, &[]),
    cmd(HULL, "notification-open", "Open the newest notification", icon::BELL, &[]),
    cmd(HULL, "notification-dismiss", "Dismiss the newest notification", icon::BELL, &[]),
    cmd(HULL, "notifications-clear", "Clear all notifications", icon::BELL, &[]),
    cmd(HULL, "restart-hull", "Restart Hull", icon::RESET, &[]),
    cmd(HULL, "quit", "Quit Hull", icon::CLOSE, &[]),
    cmd(POWER, "power-menu", "Power menu", icon::POWER, &["Win+X"]),
    cmd(POWER, "lock", "Lock screen", icon::LOCK, &[]),
    cmd(POWER, "sleep", "Sleep", icon::SLEEP, &[]),
    cmd(POWER, "hibernate", "Hibernate", icon::SLEEP, &[]),
    cmd(POWER, "sign-out", "Sign out", icon::PERSON, &[]),
    cmd(POWER, "restart", "Restart the PC", icon::REFRESH, &[]),
    cmd(POWER, "shut-down", "Shut down", icon::POWER, &[]),
    cmd(POWER, "brightness-up", "Brightness up", icon::SUN, &[]),
    cmd(POWER, "brightness-down", "Brightness down", icon::SUN, &[]),
];

pub fn find(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// The key sets the commands' shortcuts can come from: what the settings file calls it, and its name. The first is the
/// one a command's own row gives.
pub const KEY_SETS: [(&str, &str); 2] = [("windows", "Windows"), ("omarchy", "Omarchy")];

/// Omarchy's keys (its manual's hotkeys, Super being Win), for the commands that differ from Windows' own: `[]` is a
/// command with no key there. A command that is not listed keeps the keys of its row. What Omarchy has and Hull does not
/// (groups, the scratchpad) has no line, and what Windows itself answers (Win+L, Win+Shift+S) is left to it. So are
/// Win+Left, Right, Up and Down, which in Omarchy go to the window that way: they snap as Windows does, and going to a
/// window by key has no key until it is given one.
const OMARCHY: [(&str, &[&str]); 118] = [
    ("search", &["Win", "Win+Space", "Win+S", "Win+R"]),
    ("commands", &["Win+Alt+Space"]),
    ("control", &["Win+Ctrl+O"]),
    ("notifications", &["Win+N", "Win+Ctrl+,", "Win+Alt+Shift+,"]),
    ("notification-open", &["Win+,"]),
    ("notification-dismiss", &["Win+Alt+,"]),
    ("notifications-clear", &["Win+Shift+,"]),
    ("open-terminal", &["Win+Enter"]),
    ("open-browser", &["Win+Shift+Enter", "Win+Shift+B"]),
    ("open-editor", &["Win+Shift+N"]),
    ("open-calculator", &["Win+Shift+Q"]),
    ("open-activity", &["Win+Shift+T"]),
    ("open-notes", &["Win+Shift+O"]),
    ("open-writer", &["Win+Shift+W"]),
    ("open-passwords", &["Win+Shift+/"]),
    ("open-docker", &["Win+Shift+D"]),
    ("open-ai", &["Win+Shift+A"]),
    ("open-email", &["Win+Shift+E"]),
    ("open-chat", &["Win+Shift+G"]),
    ("open-music", &["Win+Shift+M"]),
    ("open-photos", &["Win+Shift+P"]),
    ("open-x", &["Win+Shift+X"]),
    ("open-youtube", &["Win+Shift+Y"]),
    ("copy", &["Win+C"]),
    ("paste", &["Win+V"]),
    ("cut", &["Win+X"]),
    ("select-all", &["Win+A"]),
    ("emoji", &["Win+Ctrl+E"]),
    ("magnify", &["Win+Ctrl+Z"]),
    ("magnify-off", &["Win+Ctrl+Alt+Z"]),
    ("swap-left", &["Win+Shift+Left"]),
    ("swap-right", &["Win+Shift+Right"]),
    ("swap-up", &["Win+Shift+Up"]),
    ("swap-down", &["Win+Shift+Down"]),
    ("mark-left", &["Win+Ctrl+Alt+Left"]),
    ("mark-right", &["Win+Ctrl+Alt+Right"]),
    ("mark-up", &["Win+Ctrl+Alt+Up"]),
    ("mark-down", &["Win+Ctrl+Alt+Down"]),
    ("take-out", &["Win+T"]),
    ("turn", &["Win+J"]),
    ("even-out", &["Win+Shift+J"]),
    ("tidy", &["Win+Ctrl+J"]),
    ("window-to-screen-left", &["Win+Ctrl+Shift+Left"]),
    ("window-to-screen-right", &["Win+Ctrl+Shift+Right"]),
    ("window-to-screen-up", &["Win+Ctrl+Shift+Up"]),
    ("window-to-screen-down", &["Win+Ctrl+Shift+Down"]),
    ("window-wider", &["Win+="]),
    ("window-narrower", &["Win+-"]),
    ("window-taller", &["Win+Shift+="]),
    ("window-shorter", &["Win+Shift+-"]),
    ("window-wider-a-little", &["Win+Alt+="]),
    ("window-narrower-a-little", &["Win+Alt+-"]),
    ("window-taller-a-little", &["Win+Alt+Shift+="]),
    ("window-shorter-a-little", &["Win+Alt+Shift+-"]),
    ("window-wider-a-lot", &["Win+Ctrl+="]),
    ("window-narrower-a-lot", &["Win+Ctrl+-"]),
    ("window-taller-a-lot", &["Win+Ctrl+Shift+="]),
    ("window-shorter-a-lot", &["Win+Ctrl+Shift+-"]),
    ("minimize-window", &["Win+M"]),
    ("minimize-all", &[]),
    ("maximize-window", &["Win+Alt+F"]),
    ("fullscreen", &["Win+F"]),
    ("gaps", &["Win+Shift+Backspace"]),
    ("toggle-bar", &["Win+Shift+Space"]),
    ("calendar", &["Win+Ctrl+Alt+D", "Win+Shift+C"]),
    ("clipboard", &["Win+Ctrl+V"]),
    ("files", &["Win+E", "Win+Shift+F"]),
    ("wifi-networks", &["Win+Ctrl+N"]),
    ("bluetooth-devices", &["Win+Ctrl+B"]),
    ("mixer", &["Win+Ctrl+A"]),
    ("project", &["Win+Ctrl+D"]),
    ("snap-left", &["Win+Alt+Left"]),
    ("snap-right", &["Win+Alt+Right"]),
    ("snap-up", &["Win+Alt+Up"]),
    ("snap-down", &["Win+Alt+Down"]),
    ("close-window", &["Win+W", "Win+Q"]),
    // Win+Tab is the app switcher here, as Cmd+Tab is on a Mac. Task View has the key beside it, a corner and a swipe.
    ("switch-apps", &["Win+Tab"]),
    ("overview", &["Win+Alt+Tab"]),
    ("desktop-last", &["Win+Ctrl+Tab"]),
    ("desktop-1", &["Win+1"]),
    ("desktop-2", &["Win+2"]),
    ("desktop-3", &["Win+3"]),
    ("desktop-4", &["Win+4"]),
    ("desktop-5", &["Win+5"]),
    ("desktop-6", &["Win+6"]),
    ("desktop-7", &["Win+7"]),
    ("desktop-8", &["Win+8"]),
    ("desktop-9", &["Win+9"]),
    ("desktop-10", &["Win+0"]),
    ("window-to-desktop-1", &["Win+Shift+1"]),
    ("window-to-desktop-2", &["Win+Shift+2"]),
    ("window-to-desktop-3", &["Win+Shift+3"]),
    ("window-to-desktop-4", &["Win+Shift+4"]),
    ("window-to-desktop-5", &["Win+Shift+5"]),
    ("window-to-desktop-6", &["Win+Shift+6"]),
    ("window-to-desktop-7", &["Win+Shift+7"]),
    ("window-to-desktop-8", &["Win+Shift+8"]),
    ("window-to-desktop-9", &["Win+Shift+9"]),
    ("window-to-desktop-10", &["Win+Shift+0"]),
    ("app-1", &["Win+Ctrl+1"]),
    ("app-2", &["Win+Ctrl+2"]),
    ("app-3", &["Win+Ctrl+3"]),
    ("app-4", &["Win+Ctrl+4"]),
    ("app-5", &["Win+Ctrl+5"]),
    ("app-6", &["Win+Ctrl+6"]),
    ("app-7", &["Win+Ctrl+7"]),
    ("app-8", &["Win+Ctrl+8"]),
    ("app-9", &["Win+Ctrl+9"]),
    ("dnd", &["Win+Ctrl+Alt+,"]),
    ("awake", &["Win+Ctrl+I"]),
    ("screenshot", &["Print", "Win+Ctrl+C", "Win+Ctrl+Alt+C"]),
    ("text", &["Win+Ctrl+Print"]),
    ("record", &["Alt+Print"]),
    ("color-picker", &["Win+Print"]),
    ("shortcuts", &["Win+K"]),
    ("next-theme", &["Win+Ctrl+T", "Win+Ctrl+Shift+Space"]),
    ("power-menu", &["Win+Esc"]),
    ("lock", &["Win+Ctrl+L"]),
];

/// The shortcuts a command comes with under the key set that is chosen. Pure.
pub fn comes_with(c: &Config, cmd: &Command) -> &'static [&'static str] {
    comes_in(&c.key_set, cmd)
}

/// The same, for a key set by name. Pure.
pub fn comes_in(set: &str, cmd: &Command) -> &'static [&'static str] {
    match set {
        "omarchy" => OMARCHY.iter().find(|o| o.0 == cmd.id).map_or(cmd.keys, |o| o.1),
        _ => cmd.keys,
    }
}

/// What else a command is looked for as.
pub fn words(id: &str) -> &'static str {
    match id {
        "sleep" => "suspend standby",
        "force-quit" => "kill end-task terminate not-responding",
        id if id.starts_with(TO_DESKTOP) => "send virtual-desktop workspace",
        "desktop-last" => "back former previous virtual-desktop workspace",
        "switch-apps" => "cmd-tab command-tab alt-tab applications programs switch",
        "open-terminal" => "launch start console shell command-prompt powershell",
        "open-browser" => "launch start web internet",
        "open-activity" => "launch start task-manager processes btop",
        "open-docker" => "launch start docker lazydocker",
        "open-ai" => "launch start assistant chatbot",
        "open-email" => "launch start mail inbox",
        "open-chat" => "launch start messages messenger",
        id if id.starts_with("open-") => "launch start",
        id if id.starts_with("focus-") => "focus select switch move direction neighbour",
        id if id.starts_with("swap-") => "swap exchange switch move tile direction neighbour",
        id if id.starts_with("mark-") => "tile tiling join split preselect open beside half",
        "take-out" => "tile tiling float pop unjoin toggle",
        "turn" => "tile tiling split stack rotate orientation",
        "even-out" => "tile tiling balance equal same size",
        "tidy" => "tile tiling arrange all clean up",
        id if id.starts_with("window-to-screen-") => "send monitor display",
        id if resize_of(id).is_some() => "resize size grow shrink bigger smaller width height",
        "maximize-window" => "fill full-width zoom restore",
        "fullscreen" => "full-screen f11",
        "gaps" => "gap margin space spacing tile tiling",
        "toggle-bar" => "auto-hide topbar waybar panel",
        "emoji" => "emojis smiley symbols kaomoji gif picker",
        "magnify" | "magnify-off" => "zoom magnifier enlarge accessibility",
        "notification-open" => "act invoke last latest",
        "notification-dismiss" => "close last latest",
        "notifications-clear" => "dismiss all clear",
        id if desktop_no(id).is_some() => "go switch virtual-desktop workspace",
        "next-output" => "speakers headphones audio device",
        "text" => "ocr copy-text extract-text ss-to-text read",
        "eject" => "safely remove unplug pendrive flash",
        "sign-out" => "signout logout log-out logoff log-off",
        "restart" => "reboot",
        "shut-down" => "shutdown power-off poweroff turn-off",
        _ => "",
    }
}

/// Whether this PC can do it (it is not offered where it cannot).
pub fn usable(c: &Command) -> bool {
    c.id != "hibernate" || sys::power::can_hibernate()
}

/// What a command that loses what is not saved asks first, so that one press too many does not do it. `on`: the window it is
/// for.
pub fn asks_first(id: &str, on: HWND) -> Option<String> {
    Some(match id {
        "sign-out" => "Again to sign out".into(),
        "restart" => "Again to restart the PC".into(),
        "shut-down" => "Again to shut down".into(),
        "force-quit" => format!("Again to force quit {}", app_name(on)?),
        _ => return None,
    })
}

/// The app a window belongs to, by name (None: it is no app's window).
fn app_name(h: HWND) -> Option<String> {
    sys::tasks::is_task(h).then(|| sys::tasks::program_of(h)).flatten().map(|p| sys::mixer::program_name(&p.1))
}

thread_local! {
    /// Asked for once, for which window, and until when a second time does it.
    static ASKED: std::cell::Cell<Option<(&'static str, HWND, std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

/// Said yes to already (the search palette asks on its own row).
pub fn agreed(id: &'static str, on: HWND) {
    ASKED.set(Some((id, on, std::time::Instant::now() + std::time::Duration::from_secs(4))));
}

/// Whether the panel a command opens is open (None: it has none of its own).
pub fn is_open(id: &str) -> Option<bool> {
    with_app(|a| {
        Some(match id {
            "search" | "commands" => a.launcher.open,
            "control" | "wifi-networks" | "bluetooth-devices" | "mixer" | "project" | "keyboard" => a.quick.pres.open,
            "notifications" => a.notif.pres.open,
            "calendar" => a.calendar.open,
            "shelf" => a.shelf.open,
            "color-picker" => a.picker.open || a.picker.picking(),
            "overview" => a.overview.open,
            "power-menu" => a.power.open,
            _ => return None,
        })
    })
    .flatten()
}

pub fn run(id: &str) -> bool {
    run_on(id, unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() })
}

/// `fg`: the window that is meant, for the commands that are about one.
pub fn run_on(id: &str, fg: HWND) -> bool {
    let Some(c) = find(id) else { return false };
    crate::log!("command: {id}");
    if let Some(ask) = asks_first(c.id, fg) {
        let yes = ASKED.take().is_some_and(|(id, on, until)| id == c.id && (on == fg || c.id != "force-quit") && std::time::Instant::now() < until);
        if !yes {
            agreed(c.id, fg);
            super::island::hint(c.icon, ask);
            return true;
        }
    }
    super::screens::forget_anchor();
    match c.id {
        "search" => launcher::toggle(),
        "commands" if is_open("commands") == Some(true) => launcher::toggle(),
        "commands" => launcher::open_with(">"),
        "control" => quick::toggle(),
        "notifications" => notif::toggle_panel(),
        "calendar" => super::calendar::toggle(),
        "clipboard" => super::clipboard::toggle(),
        "shelf" => super::shelf::toggle(),
        "color-picker" => super::picker::toggle(),
        "overview" => super::overview::toggle(),
        "files" => super::opening::start("the file manager", Default::default(), || {
            sys::apps::open_file_manager();
            Ok(())
        }),
        "wifi-networks" => quick::toggle_detail("wifi"),
        "bluetooth-devices" => quick::toggle_detail("bluetooth"),
        "mixer" | "project" | "keyboard" => quick::toggle_detail(c.id),
        "windows-settings" => {
            super::opening::uri("ms-settings:");
        }
        id if id.starts_with("open-") => super::opening::slot(&id[5..]),
        "copy" | "paste" | "cut" | "select-all" => {
            let exe = sys::tasks::program_of(fg).map(|p| p.1).unwrap_or_default();
            let (mods, key) = edit_keys(c.id, is_terminal(&exe, &crate::util::class_name(fg)));
            sys::keys::send(mods, key);
        }
        "desktop" => super::show_desktop(),
        "minimize-all" => {
            let done = sys::tasks::minimize_all();
            with_app(|a| a.shown_desktop = done);
        }
        "snap" => super::snap_picker::open(fg),
        "snap-left" => sys::snap::arrow(fg, sys::snap::Arrow::Left),
        "snap-right" => sys::snap::arrow(fg, sys::snap::Arrow::Right),
        "snap-up" => sys::snap::arrow(fg, sys::snap::Arrow::Up),
        "snap-down" => sys::snap::arrow(fg, sys::snap::Arrow::Down),
        // Nothing that way: nothing happens, as when an arrow is pressed at the end of a list.
        "focus-left" | "focus-right" | "focus-up" | "focus-down" => {
            sys::arrange::focus(fg, way(c.id));
        }
        "swap-left" | "swap-right" | "swap-up" | "swap-down" => {
            if let Err(why) = super::tiling::swap(fg, way(c.id)) {
                super::island::hint(icon::WARN, why);
            }
        }
        "mark-left" | "mark-right" | "mark-up" | "mark-down" | "take-out" | "turn" | "even-out" | "tidy" => {
            use super::tiling;
            let done = match c.id {
                "take-out" => tiling::take_out(fg),
                "turn" => tiling::turn(fg),
                "even-out" => tiling::even_out(fg),
                "tidy" => tiling::tidy(fg),
                _ => tiling::mark(fg, way(c.id)),
            };
            if let Err(why) = done {
                super::island::hint(icon::WARN, why);
            }
        }
        id if id.starts_with("window-to-screen-") => match sys::arrange::to_screen(fg, way(id)) {
            Ok(true) => {}
            Ok(false) => super::island::hint(icon::PROJECT, "No screen lies that way"),
            Err(why) => super::island::hint(icon::WARN, why),
        },
        id if resize_of(id).is_some() => {
            let (dw, dh) = resize_of(id).unwrap_or_default();
            if let Err(why) = super::tiling::resize(fg, dw, dh) {
                super::island::hint(icon::WARN, why);
            }
        }
        "minimize-window" | "maximize-window" => match sys::arrange::held_back(fg) {
            Some(why) => super::island::hint(icon::WARN, why),
            None if c.id == "minimize-window" => sys::tasks::minimize(fg),
            None => sys::arrange::toggle_filled(fg),
        },
        // What has the keyboard gets the key, as if it were pressed.
        "fullscreen" => sys::keys::send(0, 0x7A),
        // Windows' own, which have no other way in: its keys are sent.
        "emoji" => sys::keys::send(WINKEY, 0xBE),
        "magnify" => sys::keys::send(WINKEY, 0xBB),
        "magnify-off" => sys::keys::send(WINKEY, 0x1B),
        "gaps" => {
            let on = !super::config::get().gaps;
            super::settings::apply(|c| c.gaps = on);
            super::island::hint(icon::GRID, if on { "Gaps around snapped windows" } else { "No gaps around snapped windows" });
        }
        "toggle-bar" => {
            let hides = !super::config::get().bar_auto_hide;
            super::settings::apply(|c| c.bar_auto_hide = hides);
            super::island::hint(icon::WINDOW, if hides { "The top bar hides" } else { "The top bar stays" });
        }
        "notification-open" | "notification-dismiss" => {
            if !notif::newest(c.id == "notification-open") {
                super::island::hint(icon::BELL, "No notifications");
            }
        }
        "notifications-clear" => notif::clear_all(),
        "close-window" if sys::tasks::is_task(fg) => sys::tasks::close(fg),
        "force-quit" => match app_name(fg).map(|n| (sys::tasks::force_quit(fg), n)) {
            Some((Ok(()), n)) => super::island::hint(icon::CLOSE, format!("{n} was ended")),
            Some((Err(e), _)) => super::island::hint(icon::WARN, e),
            None => super::island::hint(icon::WARN, "No app is in front"),
        },
        "next-output" => super::spawn("hull-output", || {
            let all = sys::mixer::outputs().unwrap_or_default();
            let said = match sys::mixer::after(&all) {
                Some(o) => sys::mixer::set_output(&o.id).map(|_| o.name.clone()).unwrap_or_else(|e| e),
                None => all.first().map_or("No sound output".into(), |o| format!("Only {}", o.name)),
            };
            super::ui_call(move || {
                super::follow_volume();
                quick::refresh_sound();
                super::island::hint(icon::SPEAKER, said);
            });
        }),
        "text" => super::grab::open(),
        "eject" => super::spawn("hull-eject", || {
            let all = sys::eject::drives();
            super::ui_call(move || match &all[..] {
                [] => super::island::hint(icon::USB, "No USB drive is in"),
                [one] => eject(one.clone()),
                // Which one is chosen in the search.
                _ => launcher::open_with("eject"),
            });
        }),
        // Held by the fingers on the trackpad, it is the whole switcher (`ui::on_swipe`).
        "switch-windows" => {
            super::switcher::next(false, false);
            super::switcher::commit();
        }
        // Run with nothing held (the search, a corner): to the app before this one. Its shortcut does not come here.
        "switch-apps" => {
            super::switcher::apps(false);
            super::switcher::commit();
        }
        "desktop-next" => sys::desktops::switch(1),
        "desktop-previous" => sys::desktops::switch(-1),
        "desktop-last" => {
            if !sys::desktops::back() {
                super::island::hint(icon::DESKTOP, "No desktop was shown before this one");
            }
        }
        id if desktop_no(id).is_some() => sys::desktops::go(desktop_no(id).unwrap_or(0)),
        "mute" => {
            sys::audio::toggle_mute();
        }
        "volume-up" => quick::nudge("volume", true),
        "volume-down" => quick::nudge("volume", false),
        "brightness-up" => quick::nudge("brightness", true),
        "brightness-down" => quick::nudge("brightness", false),
        "play" | "next" | "previous" => {
            let what = match c.id {
                "next" => sys::media::Cmd::Next,
                "previous" => sys::media::Cmd::Prev,
                _ => sys::media::Cmd::Toggle,
            };
            super::spawn("hull-media-command", move || {
                sys::media::send(what);
                quick::refresh_media();
            });
        }
        "settings" => super::settings::open(),
        "shortcuts" => super::settings::open_at("shortcuts"),
        "next-theme" => {
            let mut now = super::config::Config::clone(&super::config::get());
            let l = super::looks::next(&now);
            super::looks::apply(&mut now, l);
            super::settings::apply(|c| super::looks::apply(c, l));
            super::island::hint(icon::CONTRAST, l.name);
        }
        "edit-controls" => quick::edit_controls(),
        "restart-hull" => super::settings::restart(&[]),
        "quit" => super::quit(),
        "power-menu" => super::power_menu::toggle_at_start(),
        "sleep" => super::power_menu::leave(Leave::Sleep),
        "hibernate" => super::power_menu::leave(Leave::Hibernate),
        "sign-out" => super::power_menu::leave(Leave::SignOut),
        "restart" => super::power_menu::leave(Leave::Restart),
        "shut-down" => super::power_menu::leave(Leave::ShutDown),
        id if id.starts_with(TO_DESKTOP) => to_desktop(fg, id[TO_DESKTOP.len()..].parse::<usize>().unwrap_or(1).saturating_sub(1)),
        id if id.starts_with("app-") => super::taskbar::activate_nth(id[4..].parse::<usize>().unwrap_or(1).saturating_sub(1)),
        // The rest are the control centre's own controls.
        id => quick::run(id),
    }
    true
}

const TO_DESKTOP: &str = "window-to-desktop-";

/// Whether a window is a terminal's, by its program and its class: there Ctrl+C stops what runs, and copying is
/// Ctrl+Shift+C. Pure.
pub fn is_terminal(exe: &str, class: &str) -> bool {
    const PROGRAMS: [&str; 15] = [
        "windowsterminal.exe", "wt.exe", "conhost.exe", "openconsole.exe", "alacritty.exe", "wezterm-gui.exe", "wezterm.exe", "kitty.exe", "mintty.exe", "hyper.exe", "tabby.exe", "ghostty.exe", "rio.exe", "warp.exe", "wsl.exe",
    ];
    let name = crate::util::file_name(exe).to_ascii_lowercase();
    PROGRAMS.contains(&name.as_str()) || matches!(class, "CASCADIA_HOSTING_WINDOW_CLASS" | "ConsoleWindowClass" | "mintty")
}

/// The keys an app has for copying, pasting, cutting and selecting all: Ctrl and a letter, with Shift for the first two in
/// a terminal. Pure.
fn edit_keys(id: &str, terminal: bool) -> (u32, u16) {
    match id {
        "copy" if terminal => (CTRL | SHIFT, 0x43),
        "paste" if terminal => (CTRL | SHIFT, 0x56),
        "copy" => (CTRL, 0x43),
        "paste" => (CTRL, 0x56),
        "cut" => (CTRL, 0x58),
        _ => (CTRL, 0x41),
    }
}

/// "swap-left" → left: the way a command about a direction goes.
fn way(id: &str) -> sys::snap::Arrow {
    match id.rsplit('-').next() {
        Some("left") => sys::snap::Arrow::Left,
        Some("right") => sys::snap::Arrow::Right,
        Some("up") => sys::snap::Arrow::Up,
        _ => sys::snap::Arrow::Down,
    }
}

/// "window-wider-a-lot" → (300, 0): how much wider and taller a command makes the window in front, in pixels at 100%.
/// Omarchy's steps: 100, a little 25, a lot 300. Pure.
fn resize_of(id: &str) -> Option<(i32, i32)> {
    let rest = id.strip_prefix("window-")?;
    let (what, by) = match rest.split_once("-a-") {
        Some((what, "little")) => (what, 25),
        Some((what, "lot")) => (what, 300),
        Some(_) => return None,
        None => (rest, 100),
    };
    Some(match what {
        "wider" => (by, 0),
        "narrower" => (-by, 0),
        "taller" => (0, by),
        "shorter" => (0, -by),
        _ => return None,
    })
}

/// "desktop-3" → 2: the desktop a command goes to, counted from 0.
fn desktop_no(id: &str) -> Option<usize> {
    id.strip_prefix("desktop-")?.parse::<usize>().ok()?.checked_sub(1)
}

/// Takes a window along to another desktop (`to` counted from 0), goes there with it, and says why when it cannot.
fn to_desktop(fg: HWND, to: usize) {
    if !sys::tasks::is_task(fg) {
        return super::island::hint(icon::WARN, "No window is in front");
    }
    if sys::tasks::out_of_reach(fg) {
        return super::island::hint(icon::WARN, "Windows does not let Hull move a window of an administrator's app");
    }
    let h = fg.0 as isize;
    super::spawn("hull-to-desktop", move || {
        let r = sys::desktops::carry_to(HWND(h as *mut _), to, true);
        super::ui_call(move || match r {
            Ok(()) => sys::tasks::activate(HWND(h as *mut _)),
            Err(e) => super::island::hint(icon::WARN, e),
        });
    });
}

/// Lets go of a USB drive and says how it went.
pub fn eject(d: sys::eject::Drive) {
    super::spawn("hull-eject", move || {
        let r = sys::eject::eject(&d);
        super::ui_call(move || match r {
            Ok(()) => super::island::hint(icon::USB, format!("{} can be unplugged", d.label())),
            Err(e) => super::island::hint(icon::WARN, e),
        });
    });
}

// ----------------------------------------------------------------------------------------------------------------- chords

pub const ALT: u32 = 1 << 16;
pub const CTRL: u32 = 2 << 16;
pub const SHIFT: u32 = 4 << 16;
pub const WINKEY: u32 = 8 << 16;

/// Keys by name. Letters, digits and F1 to F24 are worked out.
const KEYS: [(&str, u32); 32] = [
    ("Tab", 0x09), ("Enter", 0x0D), ("Esc", 0x1B), ("Space", 0x20), ("Backspace", 0x08), ("Delete", 0x2E), ("Insert", 0x2D), ("Home", 0x24), ("End", 0x23), ("PageUp", 0x21), ("PageDown", 0x22),
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Print", 0x2C), ("Pause", 0x13), ("Menu", 0x5D), (",", 0xBC), (".", 0xBE), ("/", 0xBF), (";", 0xBA), ("'", 0xDE), ("[", 0xDB),
    ("]", 0xDD), ("\\", 0xDC), ("-", 0xBD), ("=", 0xBB), ("`", 0xC0), ("NumAdd", 0x6B), ("NumSubtract", 0x6D), ("CapsLock", 0x14),
];

/// "Win+Shift+C" → the modifiers and the key, in one number ("Win" alone: the modifier, with no key). Pure.
pub fn parse_chord(s: &str) -> Option<u32> {
    let mut mods = 0;
    let mut key = None;
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    for p in parts {
        match p.to_ascii_lowercase().as_str() {
            "win" | "super" | "meta" => mods |= WINKEY,
            "ctrl" | "control" => mods |= CTRL,
            "alt" => mods |= ALT,
            "shift" => mods |= SHIFT,
            "" => return None,
            k => {
                if key.is_some() {
                    return None;
                }
                key = Some(key_code(k)?);
            }
        }
    }
    match key {
        Some(k) => Some(mods | k),
        None if mods == WINKEY => Some(mods),
        None => None,
    }
}

fn key_code(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 && b[0].is_ascii_alphanumeric() {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6F + n);
    }
    KEYS.iter().find(|x| x.0.eq_ignore_ascii_case(k)).map(|x| x.1)
}

/// The parts of a chord as they are shown: ["Win", "Shift", "C"]. Pure.
pub fn chord_parts(c: u32) -> Vec<String> {
    let mut out: Vec<String> = [(WINKEY, "Win"), (CTRL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift")].iter().filter(|m| c & m.0 != 0).map(|m| m.1.to_string()).collect();
    let vk = c & 0xFFFF;
    if vk != 0 {
        out.push(match vk {
            0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
            0x70..=0x87 => format!("F{}", vk - 0x6F),
            _ => KEYS.iter().find(|k| k.1 == vk).map(|k| k.0.to_string()).unwrap_or_else(|| format!("Key{vk}")),
        });
    }
    out
}

pub fn chord_name(c: u32) -> String {
    chord_parts(c).join("+")
}

/// Why a chord cannot be a shortcut (None: it can). Pure.
pub fn refuse(c: u32) -> Option<&'static str> {
    let (mods, vk) = (c & !0xFFFF, c & 0xFFFF);
    if vk == 0 {
        return (mods != WINKEY).then_some("Add a key");
    }
    if chord_parts(c).last().is_some_and(|k| k.starts_with("Key")) {
        return Some("Hull does not know that key");
    }
    // The F keys and Print are no part of typing.
    if mods & (WINKEY | CTRL | ALT) == 0 && !(0x70..=0x87).contains(&vk) && vk != 0x2C {
        return Some("Add Win, Ctrl or Alt");
    }
    if c == WINKEY | 0x4C {
        return Some("Windows keeps Win+L for locking");
    }
    if c == CTRL | ALT | 0x2E {
        return Some("Windows keeps Ctrl+Alt+Delete");
    }
    if c == ALT | 0x09 || c == ALT | SHIFT | 0x09 {
        return Some("Alt+Tab is the window switcher");
    }
    None
}

/// A command's shortcuts now: the user's, else the ones it comes with under the key set. Pure.
pub fn keys_of(c: &Config, cmd: &Command) -> Vec<u32> {
    match c.keys.iter().find(|k| k.0 == cmd.id) {
        Some((_, v)) => v.iter().filter_map(|s| parse_chord(s)).collect(),
        None => comes_with(c, cmd).iter().filter_map(|s| parse_chord(s)).collect(),
    }
}

/// Every shortcut in use: chord and command. One the user gave a command stays with it, also when a new command comes with
/// the same. Win+V is Hull's only while it keeps a clipboard history. Pure.
pub fn bindings(c: &Config) -> Vec<(u32, &'static str)> {
    let mut out: Vec<(u32, &'static str)> = Vec::new();
    let own = |cmd: &&Command| c.keys.iter().any(|k| k.0 == cmd.id);
    for cmd in COMMANDS.iter().filter(own).chain(COMMANDS.iter().filter(|x| !own(x))) {
        if cmd.id == "clipboard" && !c.clipboard_history {
            continue;
        }
        for k in keys_of(c, cmd) {
            if !out.iter().any(|o| o.0 == k) {
                out.push((k, cmd.id));
            }
        }
    }
    out
}

/// The shortcuts that open the app switcher and hold it open (`sys::keys::set_apps`): the ones that are its own. Pure.
pub fn held(c: &Config) -> Vec<u32> {
    bindings(c).into_iter().filter(|b| b.1 == "switch-apps").map(|b| b.0).collect()
}

/// Gives a command its shortcuts (as chords). Taken from whichever other commands had them; returns those commands. What
/// matches how a command comes is not written down. Pure.
pub fn set_keys(c: &mut Config, id: &'static str, chords: Vec<u32>) -> Vec<&'static str> {
    let mut lost = Vec::new();
    for cmd in COMMANDS.iter().filter(|x| x.id != id) {
        let now = keys_of(c, cmd);
        let left: Vec<u32> = now.iter().copied().filter(|k| !chords.contains(k)).collect();
        if left.len() != now.len() {
            lost.push(cmd.id);
            store(c, cmd, left);
        }
    }
    if let Some(cmd) = find(id) {
        store(c, cmd, chords);
    }
    lost
}

fn store(c: &mut Config, cmd: &Command, chords: Vec<u32>) {
    c.keys.retain(|k| k.0 != cmd.id);
    let default: Vec<u32> = comes_with(c, cmd).iter().filter_map(|s| parse_chord(s)).collect();
    if chords != default {
        c.keys.push((cmd.id.to_string(), chords.into_iter().map(chord_name).collect()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_read_and_write() {
        for s in ["Win+Shift+C", "Win", "Ctrl+Alt+F12", "Win+Tab", "Win+,", "Alt+Space", "Win+1"] {
            assert_eq!(chord_name(parse_chord(s).unwrap()), s, "{s}");
        }
        assert_eq!(parse_chord("shift+win+c"), parse_chord("Win+Shift+C"));
        for s in ["", "Ctrl", "Win+", "Win+A+B", "Win+Nope"] {
            assert_eq!(parse_chord(s), None, "{s}");
        }
        assert!(refuse(parse_chord("C").unwrap()).is_some() && refuse(parse_chord("Win+L").unwrap()).is_some());
        assert!(refuse(parse_chord("F9").unwrap()).is_none() && refuse(WINKEY).is_none() && refuse(parse_chord("Print").unwrap()).is_none());
    }

    #[test]
    fn commands_are_sound() {
        let mut seen = std::collections::HashSet::new();
        for c in &COMMANDS {
            assert!(seen.insert(c.id), "{} twice", c.id);
        }
        for (set, _) in KEY_SETS {
            let mut keys = std::collections::HashSet::new();
            for c in &COMMANDS {
                for k in comes_in(set, c) {
                    let chord = parse_chord(k).unwrap_or_else(|| panic!("{set}: {k}"));
                    assert_eq!(chord_name(chord), *k, "{set}: written as it is shown");
                    assert!(keys.insert(chord), "{set}: {k} twice");
                    // Windows keeps these whatever a hook says.
                    assert!(![WINKEY | 0x4C, CTRL | ALT | 0x2E].contains(&chord), "{set}: {k}");
                }
            }
            assert!(keys.len() < sys::keys::MOST_CHORDS / 2, "{set}: room for the user's own too");
        }
        let mut lines = std::collections::HashSet::new();
        for (id, _) in OMARCHY {
            assert!(find(id).is_some(), "omarchy: {id} is no command");
            assert!(lines.insert(id), "omarchy: {id} twice");
        }
        for g in super::super::config::GESTURES.iter().filter(|g| g.0 != "none") {
            assert!(find(g.0).is_some(), "gesture {}", g.0);
        }
    }

    #[test]
    fn a_shortcut_moves_to_its_new_command() {
        let mut c = Config::default();
        let n = parse_chord("Win+N").unwrap();
        assert_eq!(set_keys(&mut c, "calendar", vec![n]), ["notifications"]);
        assert_eq!(keys_of(&c, find("calendar").unwrap()), [n]);
        assert!(keys_of(&c, find("notifications").unwrap()).is_empty());
        assert!(bindings(&c).contains(&(n, "calendar")));
        // Back as they came: nothing left to write down.
        set_keys(&mut c, "calendar", vec![]);
        set_keys(&mut c, "notifications", vec![n]);
        assert!(c.keys.is_empty());
        // One a later command comes with.
        let p = parse_chord("Win+Shift+C").unwrap();
        assert!(bindings(&c).contains(&(p, "color-picker")));
        c.keys = vec![("quit".into(), vec!["Win+Shift+C".into()])];
        assert!(bindings(&c).contains(&(p, "quit")));
        c.clipboard_history = false;
        assert!(!bindings(&c).iter().any(|b| b.1 == "clipboard"));
    }

    #[test]
    fn a_terminal_copies_with_shift() {
        assert!(is_terminal(r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.2_x64__8wekyb3d8bbwe\WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(is_terminal(r"C:\Windows\System32\conhost.exe", "") && is_terminal("", "ConsoleWindowClass") && is_terminal(r"C:\Tools\Alacritty.EXE", "Window Class"));
        assert!(!is_terminal(r"C:\Windows\notepad.exe", "Notepad") && !is_terminal("", ""));
        assert_eq!(edit_keys("copy", false), (CTRL, 0x43));
        assert_eq!(edit_keys("copy", true), (CTRL | SHIFT, 0x43));
        assert_eq!(edit_keys("paste", true), (CTRL | SHIFT, 0x56));
        assert_eq!((edit_keys("cut", true), edit_keys("select-all", true)), ((CTRL, 0x58), (CTRL, 0x41)));
        // The same bits as the keyboard layer's, which sends them.
        assert_eq!((ALT, CTRL, SHIFT, WINKEY), (sys::keys::ALT, sys::keys::CTRL, sys::keys::SHIFT, sys::keys::WIN));
    }

    #[test]
    fn a_command_says_which_way_and_how_far() {
        assert_eq!(way("swap-left"), sys::snap::Arrow::Left);
        assert_eq!(way("window-to-screen-up"), sys::snap::Arrow::Up);
        assert_eq!(way("focus-down"), sys::snap::Arrow::Down);
        assert_eq!(way("mark-right"), sys::snap::Arrow::Right);
        assert_eq!(resize_of("window-wider"), Some((100, 0)));
        assert_eq!(resize_of("window-shorter-a-little"), Some((0, -25)));
        assert_eq!(resize_of("window-narrower-a-lot"), Some((-300, 0)));
        assert_eq!(resize_of("window-to-desktop-3"), None);
        assert_eq!(resize_of("window-to-screen-left"), None);
        assert_eq!(COMMANDS.iter().filter(|c| resize_of(c.id).is_some()).count(), 12);
        assert_eq!(desktop_no("desktop-10"), Some(9));
        assert_eq!((desktop_no("desktop-next"), desktop_no("desktop"), desktop_no("desktop-0")), (None, None, None));
    }

    #[test]
    fn a_key_set_changes_what_commands_come_with() {
        let mut c = Config::default();
        let (one, tab) = (parse_chord("Win+1").unwrap(), parse_chord("Win+Tab").unwrap());
        assert!(bindings(&c).contains(&(one, "app-1")) && bindings(&c).contains(&(tab, "overview")));
        c.key_set = "omarchy".into();
        let b = bindings(&c);
        assert!(b.contains(&(one, "desktop-1")), "the numbers are desktops");
        assert!(b.contains(&(tab, "switch-apps")), "Win+Tab is the app switcher, as Cmd+Tab is");
        assert!(b.contains(&(parse_chord("Win+Alt+Tab").unwrap(), "overview")), "Task View has the key beside it");
        assert!(b.iter().all(|x| x.0 != parse_chord("Win+Shift+Tab").unwrap()), "with Shift the app switcher goes back");
        assert!(held(&c).contains(&tab) && held(&Config::default()).is_empty(), "only the app switcher's shortcuts are held");
        assert!(b.iter().all(|k| !["desktop-next", "desktop-previous"].contains(&k.1)), "the desktop beside this one has no key: the numbers go to any");
        assert!(b.contains(&(parse_chord("Win+Ctrl+Tab").unwrap(), "desktop-last")));
        assert!(b.contains(&(parse_chord("Win+Ctrl+1").unwrap(), "app-1")), "what had them moved");
        assert!(b.contains(&(parse_chord("Win+Z").unwrap(), "snap")), "what is not listed stays");
        assert!(b.contains(&(WINKEY, "search")), "a tap of Win is still the search");
        for k in ["Win+Left", "Win+Right", "Win+Up", "Win+Down"] {
            assert!(b.iter().all(|x| x.0 != parse_chord(k).unwrap()), "{k} is left to Windows");
        }
        assert!(b.contains(&(parse_chord("Win+Alt+Left").unwrap(), "snap-left")) && b.contains(&(parse_chord("Win+Shift+Left").unwrap(), "swap-left")));
        for (k, id) in [("Win+T", "take-out"), ("Win+J", "turn"), ("Win+Shift+J", "even-out"), ("Win+Ctrl+J", "tidy"), ("Win+Ctrl+Alt+Right", "mark-right")] {
            assert!(b.contains(&(parse_chord(k).unwrap(), id)), "{k}");
        }
        for k in ["Win+Alt+Shift+Left", "Win+Alt+Shift+Right", "Win+Alt+Shift+Up", "Win+Alt+Shift+Down"] {
            assert!(b.iter().all(|x| x.0 != parse_chord(k).unwrap()), "{k} moves a workspace to another screen in Omarchy");
        }
        // The user's own sit on top, and what matches the set is not written down.
        assert_eq!(set_keys(&mut c, "calendar", vec![one]), ["desktop-1"]);
        assert!(bindings(&c).contains(&(one, "calendar")));
        let came: Vec<u32> = comes_with(&c, find("calendar").unwrap()).iter().filter_map(|k| parse_chord(k)).collect();
        set_keys(&mut c, "calendar", came);
        set_keys(&mut c, "desktop-1", vec![one]);
        assert!(c.keys.is_empty(), "{:?}", c.keys);
        // A set that is not known is Windows'.
        c.key_set = "nope".into();
        assert!(bindings(&c).contains(&(one, "app-1")));
    }
}
