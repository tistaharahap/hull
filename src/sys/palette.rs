//! The colours other programs are given. Hull is drawn in three (background, foreground, accent); a terminal wants sixteen,
//! a window a border, a browser one to start from. They are worked out here from the three, so that any mix of the user's
//! own has them too, and each can be read on the background it is given with.
//!
//! Nothing here asks Windows anything: it is arithmetic, and tested as such.

/// A colour as Hull keeps them: 0xrrggbb.
type Rgb = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: Rgb,
    pub foreground: Rgb,
    pub accent: Rgb,
    /// What a terminal counts from 0 to 15: black, red, green, yellow, blue, purple, cyan, white, then the bright ones.
    pub ansi: [Rgb; 16],
    /// Behind selected text.
    pub selection: Rgb,
    /// A step off the background, as Hull's bars are: a row of tabs.
    pub bar: Rgb,
    /// The line round a window that is not in front (the one in front has the accent).
    pub border: Rgb,
}

/// The names a terminal's colours go by, in their order.
pub const ANSI: [&str; 16] = ["black", "red", "green", "yellow", "blue", "purple", "cyan", "white", "bright_black", "bright_red", "bright_green", "bright_yellow", "bright_blue", "bright_purple", "bright_cyan", "bright_white"];

/// Where red, green, yellow, blue, purple and cyan are on the colour wheel, in degrees. They stay what they are called
/// whatever the theme: red is what went wrong in every program.
const HUES: [f64; 6] = [4.0, 135.0, 44.0, 216.0, 282.0, 186.0];

fn parts(c: Rgb) -> [f64; 3] {
    [(c >> 16 & 255) as f64 / 255.0, (c >> 8 & 255) as f64 / 255.0, (c & 255) as f64 / 255.0]
}

fn whole(p: [f64; 3]) -> Rgb {
    let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    b(p[0]) << 16 | b(p[1]) << 8 | b(p[2])
}

/// How bright a colour is to the eye, 0 to 1 (as the contrast of text is measured).
pub fn luminance(c: Rgb) -> f64 {
    let lin = |v: f64| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let [r, g, b] = parts(c);
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// How far apart two colours are to the eye: 1 (the same) to 21 (black on white).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Whether a background is a light one, as Hull decides it for its own panels.
pub fn light(background: Rgb) -> bool {
    let [r, g, b] = parts(background);
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5
}

/// `a` on its way to `b`: 0 is `a`, 1 is `b`.
pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let (a, b) = (parts(a), parts(b));
    whole([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t])
}

/// A colour of the wheel: where on it (degrees), how strong (0 to 1) and how light (0 to 1).
fn wheel(hue: f64, strength: f64, lightness: f64) -> Rgb {
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * strength;
    let h = hue.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lightness - c / 2.0;
    whole([r + m, g + m, b + m])
}

/// The colour of that hue that stands off the background by this much (or as near to it as the hue gets): its lightness
/// is looked for, since yellow is bright and blue dark at the same one.
fn standing(hue: f64, strength: f64, background: Rgb, by: f64) -> Rgb {
    let dark = !light(background);
    // On a dark background lighter is further from it, on a light one darker is.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        let far = contrast(wheel(hue, strength, mid), background) >= by;
        match (dark, far) {
            (true, true) | (false, false) => hi = mid,
            _ => lo = mid,
        }
    }
    // Never so light or so dark that the hue is gone.
    wheel(hue, strength, if dark { hi.min(0.86) } else { lo.max(0.2) })
}

impl Palette {
    /// Pure.
    pub fn of(background: Rgb, foreground: Rgb, accent: Rgb) -> Palette {
        let (bg, fg) = (background, foreground);
        let dark = !light(bg);
        // The six colours, then the six bright ones: on a dark background brighter is lighter, on a light one it is the
        // lighter of two that both still read.
        let (strength, usual, bright) = if dark { (0.62, 6.5, 9.0) } else { (0.7, 5.6, 4.6) };
        let c = |i: usize, by: f64| standing(HUES[i], strength, bg, by);
        // Black and white are the two ends of the theme's own greys, so a program's "white on black" is the theme's. On a light
        // background "white" is a grey that still reads: what a program writes in white is meant to be read.
        let (black, bright_black, white, bright_white) = if dark { (mix(bg, fg, 0.14), mix(bg, fg, 0.5), mix(fg, bg, 0.14), fg) } else { (fg, mix(fg, bg, 0.18), mix(fg, bg, 0.26), mix(fg, bg, 0.34)) };
        let ansi = [black, c(0, usual), c(1, usual), c(2, usual), c(3, usual), c(4, usual), c(5, usual), white, bright_black, c(0, bright), c(1, bright), c(2, bright), c(3, bright), c(4, bright), c(5, bright), bright_white];
        Palette { background, foreground, accent, ansi, selection: mix(bg, accent, 0.32), bar: mix(bg, 0x000000, if dark { 0.45 } else { 0.06 }), border: mix(bg, fg, 0.18) }
    }

    pub fn light(&self) -> bool {
        light(self.background)
    }

    /// As a file other programs read: the three, what is worked out from them, and the terminal's sixteen. `theme` is the
    /// theme that is on ("" for a mix of the user's own). Pure.
    pub fn to_toml(&self, theme: &str) -> String {
        let h = |c: Rgb| format!("\"#{c:06x}\"");
        let mut o = String::from("# The colours Hull is drawn in now, for other programs. Hull writes this file whenever they change:\n# what is changed here is lost. Change them in Hull's settings.\n\n");
        o += &format!("theme = \"{theme}\"   # \"\" = a mix of your own\nlight = {}\n", self.light());
        o += &format!("background = {}\nforeground = {}\naccent = {}\n", h(self.background), h(self.foreground), h(self.accent));
        o += "\n# Worked out from those three.\n";
        o += &format!("selection = {}   # behind selected text\nbar = {}   # a row of tabs, a title bar\nborder = {}   # round a window that is not in front\n", h(self.selection), h(self.bar), h(self.border));
        o += "\n[terminal]\n";
        for (name, c) in ANSI.iter().zip(self.ansi) {
            o += &format!("{name} = {}\n", h(c));
        }
        o
    }

    /// What a command run after a change is told, as its environment. Pure.
    pub fn env(&self, theme: &str) -> Vec<(String, String)> {
        let h = |c: Rgb| format!("#{c:06x}");
        let mut v = vec![
            ("HULL_THEME".to_string(), theme.to_string()),
            ("HULL_LIGHT".to_string(), if self.light() { "1" } else { "0" }.to_string()),
            ("HULL_BACKGROUND".to_string(), h(self.background)),
            ("HULL_FOREGROUND".to_string(), h(self.foreground)),
            ("HULL_ACCENT".to_string(), h(self.accent)),
            ("HULL_SELECTION".to_string(), h(self.selection)),
            ("HULL_BAR".to_string(), h(self.bar)),
            ("HULL_BORDER".to_string(), h(self.border)),
        ];
        v.extend(ANSI.iter().zip(self.ansi).map(|(n, c)| (format!("HULL_{}", n.to_uppercase()), h(c))));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing_and_the_wheel() {
        assert_eq!(mix(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 1.0), 0xffffff);
        assert_eq!(mix(0x102030, 0x302010, 0.5), 0x202020);
        assert_eq!(wheel(0.0, 1.0, 0.5), 0xff0000);
        assert_eq!(wheel(120.0, 1.0, 0.5), 0x00ff00);
        assert_eq!(wheel(240.0, 1.0, 0.5), 0x0000ff);
        assert_eq!(wheel(77.0, 0.0, 1.0), 0xffffff);
        assert!((contrast(0x000000, 0xffffff) - 21.0).abs() < 0.01);
        assert!(light(0xf7f8fa) && !light(0x141417));
    }

    #[test]
    fn a_colour_stands_off_as_far_as_asked() {
        for bg in [0x141417, 0x0c1821, 0x000000, 0xf7f8fa, 0xfcf2f3] {
            for hue in HUES {
                let c = standing(hue, 0.65, bg, 5.0);
                let got = contrast(c, bg);
                assert!((4.9..6.2).contains(&got), "{bg:06x} at {hue}: #{c:06x} stands off {got:.2}");
            }
        }
    }

    #[test]
    fn red_stays_red() {
        // Whatever the theme: more red than anything else, and so on round the wheel.
        for (bg, fg) in [(0x141417, 0xfafafa), (0xf5f0e6, 0x231f1a)] {
            let p = Palette::of(bg, fg, 0x7c8cff);
            for bright in [0, 8] {
                let [r, g, b] = parts(p.ansi[1 + bright]);
                assert!(r > g && r > b, "red");
                let [r, g, b] = parts(p.ansi[2 + bright]);
                assert!(g > r && g > b, "green");
                let [r, g, b] = parts(p.ansi[4 + bright]);
                assert!(b > r && b > g, "blue");
            }
        }
    }

    #[test]
    fn the_file_says_all_of_it() {
        let p = Palette::of(0x0c1821, 0xdfebf1, 0x62c6e3);
        let t = p.to_toml("harbour");
        assert!(t.contains("theme = \"harbour\"") && t.contains("light = false") && t.contains("accent = \"#62c6e3\""));
        assert_eq!(t.lines().filter(|l| l.contains(" = \"#")).count(), 3 + 3 + 16);
        assert!(t.contains("[terminal]\nblack = "));
        let e = p.env("");
        assert_eq!(e.len(), 8 + 16);
        assert!(e.contains(&("HULL_BRIGHT_WHITE".to_string(), "#dfebf1".to_string())));
        assert!(e.contains(&("HULL_LIGHT".to_string(), "0".to_string())));
    }
}
