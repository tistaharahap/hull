//! Another program's settings, kept as JSON with comments (Windows Terminal's), changed where they lie: only the value asked
//! for is touched, and every comment, space and line of the user's stays as it was. Nothing is read into a tree and written
//! out again, which would lose all of that.
//!
//! Every function is pure and gives `None` for a file it does not understand, so that such a file is left alone.

/// Where a value lies in the text.
type Span = (usize, usize);

struct Member {
    key: String,
    /// Where its name begins (the quote), and its value.
    at: usize,
    value: Span,
}

/// Past spaces and comments.
fn skip(s: &[u8], mut i: usize) -> usize {
    loop {
        while i < s.len() && s[i].is_ascii_whitespace() {
            i += 1;
        }
        if s[i..].starts_with(b"//") {
            while i < s.len() && s[i] != b'\n' {
                i += 1;
            }
        } else if s[i..].starts_with(b"/*") {
            i = s[i + 2..].windows(2).position(|w| w == b"*/").map_or(s.len(), |p| i + 2 + p + 2);
        } else {
            return i;
        }
    }
}

/// The end of the string that begins at `i`, and what it says.
fn string(s: &[u8], i: usize) -> Option<(usize, String)> {
    if s.get(i) != Some(&b'"') {
        return None;
    }
    let mut out = Vec::new();
    let mut j = i + 1;
    while j < s.len() {
        match s[j] {
            b'"' => return Some((j + 1, String::from_utf8(out).ok()?)),
            b'\\' => {
                // Names are plain: what is escaped is taken as it stands (a \u would not be a name Hull looks for).
                out.push(*s.get(j + 1)?);
                j += 2;
            }
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    None
}

/// The end of the value that begins at `i`.
fn value(s: &[u8], i: usize) -> Option<usize> {
    match *s.get(i)? {
        b'"' => string(s, i).map(|v| v.0),
        b'{' => {
            let mut j = skip(s, i + 1);
            while s.get(j) != Some(&b'}') {
                j = skip(s, string(s, j)?.0);
                if s.get(j) != Some(&b':') {
                    return None;
                }
                j = skip(s, value(s, skip(s, j + 1))?);
                match s.get(j) {
                    Some(b',') => j = skip(s, j + 1),
                    Some(b'}') => {}
                    _ => return None,
                }
            }
            Some(j + 1)
        }
        b'[' => {
            let mut j = skip(s, i + 1);
            while s.get(j) != Some(&b']') {
                j = skip(s, value(s, j)?);
                match s.get(j) {
                    Some(b',') => j = skip(s, j + 1),
                    Some(b']') => {}
                    _ => return None,
                }
            }
            Some(j + 1)
        }
        // A number, true, false or null: up to what ends it.
        c if c == b'-' || c.is_ascii_alphanumeric() => Some(i + s[i..].iter().position(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'-' | b'+' | b'.'))).unwrap_or(s.len() - i)),
        _ => None,
    }
}

/// What the object that begins at `i` holds.
fn members(s: &[u8], i: usize) -> Option<Vec<Member>> {
    if s.get(i) != Some(&b'{') {
        return None;
    }
    let mut out = Vec::new();
    let mut j = skip(s, i + 1);
    while s.get(j) != Some(&b'}') {
        let (after, key) = string(s, j)?;
        let colon = skip(s, after);
        if s.get(colon) != Some(&b':') {
            return None;
        }
        let from = skip(s, colon + 1);
        let to = value(s, from)?;
        out.push(Member { key, at: j, value: (from, to) });
        j = skip(s, to);
        if s.get(j) == Some(&b',') {
            j = skip(s, j + 1);
        } else if s.get(j) != Some(&b'}') {
            return None;
        }
    }
    Some(out)
}

/// What the list that begins at `i` holds.
fn items(s: &[u8], i: usize) -> Option<Vec<Span>> {
    if s.get(i) != Some(&b'[') {
        return None;
    }
    let mut out = Vec::new();
    let mut j = skip(s, i + 1);
    while s.get(j) != Some(&b']') {
        let to = value(s, j)?;
        out.push((j, to));
        j = skip(s, to);
        if s.get(j) == Some(&b',') {
            j = skip(s, j + 1);
        } else if s.get(j) != Some(&b']') {
            return None;
        }
    }
    Some(out)
}

/// Whether the text is one whole value and nothing after it.
pub fn whole(text: &str) -> bool {
    let s = text.as_bytes();
    let i = skip(s, 0);
    value(s, i).is_some_and(|end| skip(s, end) == s.len()) && s.get(i) == Some(&b'{')
}

/// Where the value at a path of names lies, from the outermost object in.
fn find(s: &[u8], path: &[&str]) -> Option<Span> {
    let mut at = skip(s, 0);
    let mut span = (at, value(s, at)?);
    for name in path {
        span = members(s, at)?.into_iter().find(|m| m.key == *name)?.value;
        at = span.0;
    }
    Some(span)
}

/// The value at a path, as it is written.
pub fn get<'a>(text: &'a str, path: &[&str]) -> Option<&'a str> {
    find(text.as_bytes(), path).map(|(a, b)| &text[a..b])
}

/// What a string value says, without its quotes (None for anything else).
pub fn said(written: &str) -> Option<String> {
    string(written.as_bytes(), 0).filter(|v| v.0 == written.len()).map(|v| v.1)
}

/// The spaces a line begins with, when `at` is the first thing on its line; else none.
fn indent(s: &[u8], at: usize) -> Option<&[u8]> {
    let line = s[..at].iter().rposition(|c| *c == b'\n').map_or(0, |p| p + 1);
    s[line..at].iter().all(|c| *c == b' ' || *c == b'\t').then_some(&s[line..at])
}

/// `what` put first into the object or list that begins at `open`, set as the things already there are.
fn put_first(text: &str, open: usize, first: Option<usize>, what: &str) -> String {
    let s = text.as_bytes();
    match first {
        // On a line of its own where they are.
        Some(at) => {
            let sep = match indent(s, at) {
                Some(i) => format!(",{}{}", if text.contains("\r\n") { "\r\n" } else { "\n" }, String::from_utf8_lossy(i)),
                None => ", ".to_string(),
            };
            format!("{}{what}{sep}{}", &text[..at], &text[at..])
        }
        None => format!("{} {what} {}", &text[..open + 1], text[open + 1..].trim_start_matches([' ', '\t'])),
    }
}

/// The value at a path set to `written` (JSON as it is to stand there). Objects on the way that are missing are made;
/// something on the way that is no object is a file Hull does not understand.
pub fn set(text: &str, path: &[&str], written: &str) -> Option<String> {
    let s = text.as_bytes();
    let (name, parents) = path.split_last()?;
    let mut at = skip(s, 0);
    for (depth, parent) in parents.iter().enumerate() {
        let all = members(s, at)?;
        match all.iter().find(|m| m.key == *parent) {
            Some(m) => at = m.value.0,
            None => {
                // The rest of the way, in one piece.
                let mut piece = format!("\"{name}\": {written}");
                for p in parents[depth + 1..].iter().rev() {
                    piece = format!("\"{p}\": {{ {piece} }}");
                }
                return Some(put_first(text, at, all.first().map(|m| m.at), &format!("\"{parent}\": {{ {piece} }}")));
            }
        }
    }
    let all = members(s, at)?;
    Some(match all.iter().find(|m| m.key == *name) {
        Some(m) => format!("{}{written}{}", &text[..m.value.0], &text[m.value.1..]),
        None => put_first(text, at, all.first().map(|m| m.at), &format!("\"{name}\": {written}")),
    })
}

/// The text without what lies from `from` to `to`, one of several things in a row whose neighbours begin and end at
/// `before` (the end of the one in front) and `after` (the beginning of the one behind): its comma goes with it.
fn cut(text: &str, (from, to): Span, before: Option<usize>, after: Option<usize>) -> String {
    match (before, after) {
        // Up to the next one: the comma between them and the space after it.
        (_, Some(next)) => format!("{}{}", &text[..from], &text[next..]),
        // The last of several: from the end of the one in front, its comma with it.
        (Some(prev), None) => format!("{}{}", &text[..prev], &text[to..]),
        // The only one: the list or object is as empty as one is written.
        (None, None) => {
            let (head, tail) = (text[..from].trim_end_matches([' ', '\t']), text[to..].trim_start_matches([' ', '\t']));
            if head.ends_with(['[', '{']) && tail.starts_with([']', '}']) { format!("{head}{tail}") } else { format!("{}{}", &text[..from], &text[to..]) }
        }
    }
}

/// The value at a path and its name taken out. A path that leads nowhere changes nothing.
pub fn remove(text: &str, path: &[&str]) -> Option<String> {
    let s = text.as_bytes();
    let Some((name, parents)) = path.split_last() else { return Some(text.to_string()) };
    let Some((at, _)) = find(s, parents) else { return Some(text.to_string()) };
    let Some(all) = members(s, at) else { return Some(text.to_string()) };
    let Some(i) = all.iter().position(|m| m.key == *name) else { return Some(text.to_string()) };
    Some(cut(text, (all[i].at, all[i].value.1), i.checked_sub(1).map(|p| all[p].value.1), all.get(i + 1).map(|m| m.at)))
}

/// Where each thing in the list at a path lies in the text. None: there is no list there.
pub fn list(text: &str, path: &[&str]) -> Option<Vec<(usize, usize)>> {
    let s = text.as_bytes();
    items(s, find(s, path)?.0)
}

/// Which thing in a list of objects has this `"name"`.
fn named(s: &[u8], list: &[Span], name: &str) -> Option<usize> {
    list.iter().position(|(a, _)| members(s, *a).is_some_and(|ms| ms.iter().any(|m| m.key == "name" && string(s, m.value.0).is_some_and(|v| v.1 == name))))
}

/// The object with this name, in the list at a path, replaced by `written`, or put there first. A list that is missing is
/// made.
pub fn put_named(text: &str, path: &[&str], name: &str, written: &str) -> Option<String> {
    let s = text.as_bytes();
    let Some((open, _)) = find(s, path) else { return set(text, path, &format!("[ {written} ]")) };
    let list = items(s, open)?;
    Some(match named(s, &list, name) {
        Some(i) => format!("{}{written}{}", &text[..list[i].0], &text[list[i].1..]),
        None => put_first(text, open, list.first().map(|l| l.0), written),
    })
}

/// The object with this name taken out of the list at a path. One that is not there changes nothing.
pub fn remove_named(text: &str, path: &[&str], name: &str) -> Option<String> {
    let s = text.as_bytes();
    let Some((open, _)) = find(s, path) else { return Some(text.to_string()) };
    let list = items(s, open)?;
    let Some(i) = named(s, &list, name) else { return Some(text.to_string()) };
    Some(cut(text, list[i], i.checked_sub(1).map(|p| list[p].1), list.get(i + 1).map(|l| l.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "// Mine.\n{\n    \"$schema\": \"https://aka.ms/terminal-profiles-schema\",\n    /* the look */\n    \"theme\": \"dark\", // as it comes\n    \"profiles\": {\n        \"defaults\": {},\n        \"list\": [\n            { \"name\": \"PowerShell\", \"colorScheme\": \"Campbell\" },\n            { \"name\": \"A \\\"quoted\\\" one\", \"hidden\": false }\n        ]\n    },\n    \"schemes\": [],\n    \"themes\": [\n        { \"name\": \"mine\", \"tab\": { \"background\": \"#112233\" } }\n    ],\n    \"actions\": [ { \"command\": \"paste\", \"keys\": \"ctrl+v\" }, ],\n}\n";

    #[test]
    fn reads_what_is_there() {
        assert!(whole(FILE));
        assert_eq!(get(FILE, &["theme"]), Some("\"dark\""));
        assert_eq!(get(FILE, &["profiles", "defaults"]), Some("{}"));
        assert_eq!(get(FILE, &["profiles", "defaults", "colorScheme"]), None);
        assert_eq!(get(FILE, &["schemes"]), Some("[]"));
        assert_eq!(said("\"dark\""), Some("dark".into()));
        assert_eq!(said("{ \"dark\": \"a\" }"), None);
        // Not ones Hull can change: half a file, a list where the settings should be, nothing.
        for bad in ["", "[1, 2]", "{ \"a\": ", "{ \"a\" 1 }", "{} {}", "{ \"a\": [1 2] }"] {
            assert!(!whole(bad), "{bad}");
        }
        assert!(whole("{}") && whole("\u{20}{ \"a\": -1.5e3, \"b\": [true, null,], } // done"));
    }

    #[test]
    fn sets_only_what_is_asked() {
        // A value that is there: only it changes.
        let t = set(FILE, &["theme"], "\"Hull\"").unwrap();
        assert_eq!(t, FILE.replace("\"theme\": \"dark\"", "\"theme\": \"Hull\""));
        // One that is not: first in its object, on a line of its own, and the comments stay.
        let t = set(FILE, &["launchMode"], "\"focus\"").unwrap();
        assert!(t.starts_with("// Mine.\n{\n    \"launchMode\": \"focus\",\n    \"$schema\""), "{t}");
        assert!(whole(&t) && t.contains("/* the look */") && t.contains("// as it comes"));
        // Into an empty object, and through objects that are not there yet.
        let t = set(FILE, &["profiles", "defaults", "colorScheme"], "\"Hull\"").unwrap();
        assert!(t.contains("\"defaults\": { \"colorScheme\": \"Hull\" }") && whole(&t), "{t}");
        let t = set("{}", &["a", "b", "c"], "1").unwrap();
        assert_eq!(get(&t, &["a", "b", "c"]), Some("1"));
        assert!(whole(&t), "{t}");
        // A list where an object should be: not understood.
        assert_eq!(set("{ \"profiles\": [] }", &["profiles", "defaults", "colorScheme"], "1"), None);
    }

    #[test]
    fn takes_out_with_its_comma() {
        // The first of several, one in the middle, the last, the only one.
        let t = "{ \"a\": 1, \"b\": [2], \"c\": 3 }";
        assert_eq!(remove(t, &["a"]).unwrap(), "{ \"b\": [2], \"c\": 3 }");
        assert_eq!(remove(t, &["b"]).unwrap(), "{ \"a\": 1, \"c\": 3 }");
        assert_eq!(remove(t, &["c"]).unwrap(), "{ \"a\": 1, \"b\": [2] }");
        assert_eq!(remove("{ \"a\": 1 }", &["a"]).unwrap(), "{}");
        assert_eq!(remove(t, &["nowhere", "x"]).unwrap(), t);
        let back = remove(&set(FILE, &["launchMode"], "\"focus\"").unwrap(), &["launchMode"]).unwrap();
        assert_eq!(back, FILE, "put in and taken out: as it was");
        let t = remove(FILE, &["theme"]).unwrap();
        assert!(whole(&t) && get(&t, &["theme"]).is_none() && t.contains("\"profiles\""));
    }

    #[test]
    fn named_things_in_a_list() {
        let scheme = "{ \"name\": \"Hull\", \"background\": \"#000000\" }";
        // Into an empty list, then again: replaced, not added.
        let t = put_named(FILE, &["schemes"], "Hull", scheme).unwrap();
        assert!(t.contains(&format!("\"schemes\": [ {scheme} ]")), "{t}");
        let other = scheme.replace("000000", "ffffff");
        let t2 = put_named(&t, &["schemes"], "Hull", &other).unwrap();
        assert_eq!(t2.matches("\"name\": \"Hull\"").count(), 1);
        assert!(t2.contains("#ffffff") && whole(&t2));
        // Beside the user's own, on its own line, and theirs stays.
        let t = put_named(FILE, &["themes"], "Hull", "{ \"name\": \"Hull\" }").unwrap();
        assert!(t.contains("\"themes\": [\n        { \"name\": \"Hull\" },\n        { \"name\": \"mine\","), "{t}");
        assert_eq!(remove_named(&t, &["themes"], "Hull").unwrap(), FILE);
        // A list that is not there is made; taking out of one changes nothing.
        let t = put_named("{}", &["schemes"], "Hull", scheme).unwrap();
        assert_eq!(get(&t, &["schemes"]), Some(format!("[ {scheme} ]").as_str()));
        assert_eq!(remove_named("{}", &["schemes"], "Hull").unwrap(), "{}");
        assert_eq!(remove_named(&t, &["schemes"], "Hull").unwrap().replace(' ', ""), "{\"schemes\":[]}");
        // A name inside quotes with quotes in it is still found.
        let t = remove_named(FILE, &["profiles", "list"], "A \"quoted\" one").unwrap();
        assert!(whole(&t) && !t.contains("hidden") && t.contains("PowerShell"), "{t}");
    }
}
