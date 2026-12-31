//! Windows Terminal in the theme's colours. Terminal keeps its settings in a `settings.json` it reads again whenever the
//! file is saved, so Hull writes two things of its own into it, a colour scheme and a theme (the row of tabs), both named
//! "Hull", and chooses them: `"theme"`, the profiles' default `"colorScheme"`, and each profile's own, since a profile that
//! came with a program (Ubuntu's, say) brings a scheme that the default does not reach.
//!
//! What was chosen before is remembered, and put back when Terminal is no longer to follow. The file is changed where
//! those values lie and nowhere else (`jsonc`); one that Hull does not understand is left alone.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::jsonc;
use super::palette::Palette;

/// What Hull's scheme and theme are called in Terminal.
pub const NAME: &str = "Hull";

/// Each Terminal there may be, by a name for it, and where it keeps its settings: the one from the Store, its preview, and
/// one that was only unpacked.
pub fn files() -> Vec<(&'static str, PathBuf)> {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return Vec::new() };
    let packaged = |p: &str| local.join("Packages").join(p).join("LocalState").join("settings.json");
    [
        ("store", packaged("Microsoft.WindowsTerminal_8wekyb3d8bbwe")),
        ("preview", packaged("Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe")),
        ("unpacked", local.join("Microsoft").join("Windows Terminal").join("settings.json")),
    ]
    .into_iter()
    .filter(|f| f.1.is_file())
    .collect()
}

fn hex(c: u32) -> String {
    format!("\"#{c:06X}\"")
}

/// Hull's colour scheme as Terminal writes one. Pure.
pub fn scheme(p: &Palette) -> String {
    // Terminal's names for the sixteen, in the order a terminal counts them.
    const NAMES: [&str; 16] = ["black", "red", "green", "yellow", "blue", "purple", "cyan", "white", "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightPurple", "brightCyan", "brightWhite"];
    let mut o = format!("{{ \"name\": \"{NAME}\", \"background\": {}, \"foreground\": {}, \"cursorColor\": {}, \"selectionBackground\": {}", hex(p.background), hex(p.foreground), hex(p.accent), hex(p.selection));
    for (n, c) in NAMES.iter().zip(p.ansi) {
        o += &format!(", \"{n}\": {}", hex(c));
    }
    o + " }"
}

/// Hull's theme for the window: buttons and menus light or dark as the theme is, the row of tabs as Hull's bars are, the
/// tab in front as the terminal under it. Pure.
pub fn theme(p: &Palette) -> String {
    format!(
        "{{ \"name\": \"{NAME}\", \"window\": {{ \"applicationTheme\": \"{}\" }}, \"tabRow\": {{ \"background\": {bar}, \"unfocusedBackground\": {bar} }}, \"tab\": {{ \"background\": \"terminalBackground\", \"unfocusedBackground\": \"#00000000\" }} }}",
        if p.light() { "light" } else { "dark" },
        bar = hex(p.bar)
    )
}

/// What the user had chosen, each as it was written in the file (None: nothing was written, Terminal's own choice).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Was {
    pub theme: Option<String>,
    /// The colour scheme of profiles that have none of their own.
    pub scheme: Option<String>,
    /// Each profile's own, by what the profile is known by.
    pub profiles: BTreeMap<String, Option<String>>,
}

const THEME: [&str; 1] = ["theme"];
const SCHEME: [&str; 3] = ["profiles", "defaults", "colorScheme"];
const OWN: [&str; 1] = ["colorScheme"];

fn ours(written: Option<&str>) -> bool {
    written.and_then(jsonc::said).is_some_and(|n| n == NAME)
}

/// The profiles written in the file: where each lies, and what it is known by (the id Terminal gives it, or its name).
fn profiles(text: &str) -> Vec<((usize, usize), String)> {
    let all = jsonc::list(text, &["profiles", "list"]).unwrap_or_default();
    all.into_iter()
        .filter_map(|(a, b)| {
            let item = text.get(a..b)?;
            let id = ["guid", "name"].iter().find_map(|k| jsonc::get(item, &[k]).and_then(jsonc::said))?;
            // As it is kept, a line for each.
            (!id.contains(" = ") && !id.contains(['\n', '\r'])).then_some(((a, b), id))
        })
        .collect()
}

/// Notes what is chosen in these settings, wherever that is not Hull's (there, what was noted before stands). Pure.
pub fn remember(text: &str, was: &mut Was) {
    let (theme, scheme) = (jsonc::get(text, &THEME), jsonc::get(text, &SCHEME));
    if !ours(theme) {
        was.theme = theme.map(str::to_string);
    }
    if !ours(scheme) {
        was.scheme = scheme.map(str::to_string);
    }
    for ((a, b), id) in profiles(text) {
        let own = jsonc::get(&text[a..b], &OWN);
        if !ours(own) {
            was.profiles.insert(id, own.map(str::to_string));
        }
    }
}

/// The settings with Hull's scheme and theme in them and chosen. None: not a file Hull understands. Pure.
pub fn themed(text: &str, p: &Palette) -> Option<String> {
    if !jsonc::whole(text) {
        return None;
    }
    let chosen = format!("\"{NAME}\"");
    let t = jsonc::put_named(text, &["schemes"], NAME, &scheme(p))?;
    let t = jsonc::put_named(&t, &["themes"], NAME, &theme(p))?;
    let t = jsonc::set(&t, &THEME, &chosen)?;
    // Profiles kept as a bare list (settings of long ago) have no defaults to choose a scheme in.
    let mut t = jsonc::set(&t, &SCHEME, &chosen).unwrap_or(t);
    // From the last one: the ones before stay where they were found.
    for ((a, b), _) in profiles(&t).into_iter().rev() {
        if let Some(with) = jsonc::set(&t[a..b], &OWN, &chosen) {
            t.replace_range(a..b, &with);
        }
    }
    jsonc::whole(&t).then_some(t)
}

/// The settings without them, and with what was chosen before. A choice the user made since stays. Pure.
pub fn plain(text: &str, was: &Was) -> Option<String> {
    if !jsonc::whole(text) {
        return None;
    }
    let back = |t: &str, path: &[&str], was: Option<&String>| -> Option<String> {
        if !ours(jsonc::get(t, path)) {
            return Some(t.to_string());
        }
        match was {
            Some(w) => jsonc::set(t, path, w),
            None => jsonc::remove(t, path),
        }
    };
    let t = back(text, &THEME, was.theme.as_ref())?;
    let mut t = back(&t, &SCHEME, was.scheme.as_ref())?;
    for ((a, b), id) in profiles(&t).into_iter().rev() {
        let with = back(&t[a..b], &OWN, was.profiles.get(&id).and_then(|w| w.as_ref()))?;
        t.replace_range(a..b, &with);
    }
    let t = jsonc::remove_named(&t, &["schemes"], NAME)?;
    let t = jsonc::remove_named(&t, &["themes"], NAME)?;
    jsonc::whole(&t).then_some(t)
}

/// Reads a settings file: what it says, and whether it begins with the mark some editors put there (kept as it was).
pub fn read(path: &std::path::Path) -> Option<(String, bool)> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(match text.strip_prefix('\u{feff}') {
        Some(t) => (t.to_string(), true),
        None => (text, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMES: &str = "{\n    \"$help\": \"https://aka.ms/terminal-documentation\",\n    \"defaultProfile\": \"{51855cb2-8cce-5362-8f54-464b92b32386}\",\n    \"profiles\": \n    {\n        \"defaults\": {},\n        \"list\": \n        [\n            {\n                \"guid\": \"{61c54bbd-c2c6-5271-96e7-009a87ff44bf}\",\n                \"name\": \"Windows PowerShell\"\n            },\n            {\n                \"guid\": \"{51855cb2-8cce-5362-8f54-464b92b32386}\",\n                \"hidden\": false,\n                \"name\": \"Ubuntu\",\n                \"source\": \"CanonicalGroupLimited.Ubuntu_79rhkp1fndgsc\"\n            }\n        ]\n    },\n    \"schemes\": [],\n    \"themes\": []\n}";

    fn harbour() -> Palette {
        Palette::of(0x0c1821, 0xdfebf1, 0x62c6e3)
    }

    fn noted(text: &str) -> Was {
        let mut was = Was::default();
        remember(text, &mut was);
        was
    }

    #[test]
    fn in_and_out_leaves_it_as_it_was() {
        let was = noted(COMES);
        assert_eq!((was.theme.as_ref(), was.scheme.as_ref(), was.profiles.len()), (None, None, 2));
        assert!(was.profiles.values().all(|v| v.is_none()));
        let t = themed(COMES, &harbour()).unwrap();
        assert_eq!(jsonc::get(&t, &["theme"]), Some("\"Hull\""));
        assert_eq!(jsonc::get(&t, &["profiles", "defaults", "colorScheme"]), Some("\"Hull\""));
        // Every profile: the one a program brought has a scheme of its own that the default does not reach.
        assert_eq!(t.matches("\"colorScheme\": \"Hull\"").count(), 3);
        assert!(t.contains("\"background\": \"#0C1821\"") && t.contains("\"cursorColor\": \"#62C6E3\"") && t.contains("\"applicationTheme\": \"dark\""));
        // Hull's own are not what "was chosen".
        let mut again = was.clone();
        remember(&t, &mut again);
        assert_eq!(again, was);
        // Another theme: the same two things, replaced.
        let t2 = themed(&t, &Palette::of(0xf7f8fa, 0x1b1e25, 0x2c67e0)).unwrap();
        assert_eq!(t2.matches("\"name\": \"Hull\"").count(), 2);
        assert!(t2.contains("\"applicationTheme\": \"light\"") && !t2.contains("#0C1821"));
        assert_eq!(themed(&t2, &harbour()).unwrap(), t);
        assert_eq!(plain(&t2, &was).unwrap(), COMES, "to the letter");
    }

    #[test]
    fn the_users_own_choices_come_back() {
        let mine = COMES
            .replace("\"defaults\": {}", "\"defaults\": { \"colorScheme\": \"One Half Dark\", \"font\": { \"size\": 11 } }")
            .replace("\"schemes\": []", "\"theme\": { \"dark\": \"mine\", \"light\": \"light\" },\n    \"schemes\": []")
            .replace("\"name\": \"Ubuntu\",", "\"name\": \"Ubuntu\",\n                \"colorScheme\": { \"dark\": \"Tango Dark\", \"light\": \"Tango Light\" },");
        let was = noted(&mine);
        assert_eq!(was.theme.as_deref(), Some("{ \"dark\": \"mine\", \"light\": \"light\" }"));
        assert_eq!(was.scheme.as_deref(), Some("\"One Half Dark\""));
        assert_eq!(was.profiles["{51855cb2-8cce-5362-8f54-464b92b32386}"].as_deref(), Some("{ \"dark\": \"Tango Dark\", \"light\": \"Tango Light\" }"));
        let t = themed(&mine, &harbour()).unwrap();
        assert!(t.contains("\"defaults\": { \"colorScheme\": \"Hull\", \"font\": { \"size\": 11 } }") && !t.contains("Tango"));
        assert_eq!(plain(&t, &was).unwrap(), mine);
        // One changed in Terminal while Hull's were on: the user's later choice stays, Hull's things still go.
        let later = t.replace("\"defaults\": { \"colorScheme\": \"Hull\"", "\"defaults\": { \"colorScheme\": \"Campbell\"");
        let back = plain(&later, &was).unwrap();
        assert!(back.contains("\"colorScheme\": \"Campbell\"") && back.contains("\"dark\": \"mine\"") && back.contains("Tango Dark") && !back.contains("\"Hull\""));
        // And is what is remembered from then on.
        let mut was = was;
        remember(&later, &mut was);
        assert_eq!(was.scheme.as_deref(), Some("\"Campbell\""));
        assert_eq!(was.theme.as_deref(), Some("{ \"dark\": \"mine\", \"light\": \"light\" }"));
    }

    #[test]
    fn what_is_not_understood_is_left() {
        let p = harbour();
        for bad in ["", "not json", "[]", "{ \"schemes\": 3 }", "{ \"themes\": { } }", "{ \"profiles\": "] {
            assert_eq!(themed(bad, &p), None, "{bad}");
        }
        // Profiles as a bare list: the scheme and the tabs' theme are there, nothing is chosen in a profile.
        let old = "{ \"profiles\": [ { \"name\": \"cmd\" } ] }";
        let t = themed(old, &p).unwrap();
        assert!(t.contains("\"theme\": \"Hull\"") && t.contains("\"profiles\": [ { \"name\": \"cmd\" } ]"));
        // The two lists Hull made stay behind, empty: Terminal reads them as nothing.
        assert_eq!(plain(&t, &Was::default()).unwrap().split_whitespace().collect::<String>(), "{\"themes\":[],\"schemes\":[],\"profiles\":[{\"name\":\"cmd\"}]}");
        // A profile nobody can name is not touched.
        let odd = "{ \"profiles\": { \"list\": [ { \"hidden\": true }, 3, { \"name\": \"a = b\" } ] } }";
        assert!(!themed(odd, &p).unwrap().contains("\"hidden\": true, \"colorScheme\"") && noted(odd).profiles.is_empty());
        assert_eq!(scheme(&p).matches("\"#").count(), 20);
    }
}
