//! Live window previews: DWM thumbnails, which the compositor draws into one of our windows and keeps up to date (what
//! Windows' own Alt+Tab and Task View use). They are drawn above the window's own picture, at a rectangle in its pixels.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;

/// The thumbnails one window of ours shows, by source window.
#[derive(Default)]
pub struct Thumbs {
    live: Vec<(isize, isize)>,
}

impl Thumbs {
    fn get(&mut self, dest: HWND, src: HWND) -> Option<isize> {
        let k = src.0 as isize;
        if let Some((_, t)) = self.live.iter().find(|(s, _)| *s == k) {
            return Some(*t);
        }
        let t = unsafe { DwmRegisterThumbnail(dest, src) }.ok()?;
        self.live.push((k, t));
        Some(t)
    }

    /// The source window's size in pixels, as DWM will draw it (registers the thumbnail, hidden until `sync`).
    pub fn source_size(&mut self, dest: HWND, src: HWND) -> Option<(i32, i32)> {
        if crate::ui::film::on() {
            let r = crate::ui::gdi::window_rect(src);
            return Some((r.right - r.left, r.bottom - r.top));
        }
        let t = self.get(dest, src)?;
        let s = unsafe { DwmQueryThumbnailSourceSize(t) }.ok()?;
        (s.cx > 0 && s.cy > 0).then_some((s.cx, s.cy))
    }

    /// Shows exactly these previews, each at its rectangle (pixels in `dest`); any other is removed.
    pub fn sync(&mut self, dest: HWND, want: &[(HWND, RECT)]) {
        if crate::ui::film::on() {
            return crate::ui::film::previews(dest, want);
        }
        let keep: Vec<isize> = want.iter().map(|(h, _)| h.0 as isize).collect();
        self.live.retain(|(s, t)| {
            let k = keep.contains(s);
            if !k {
                unsafe {
                    let _ = DwmUnregisterThumbnail(*t);
                }
            }
            k
        });
        for (src, r) in want {
            let Some(t) = self.get(dest, *src) else { continue };
            let p = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: *r,
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(t, &p);
            }
        }
    }

    pub fn clear(&mut self) {
        for (_, t) in self.live.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.clear();
    }
}

/// One live picture: a key of the caller's, the window it is of, where it lies in the window that shows it (pixels), the
/// part of the source it shows (None: all of it) and how strong it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub key: u64,
    pub of: HWND,
    pub at: RECT,
    pub part: Option<RECT>,
    pub strength: u8,
}

/// Live pictures in one window of ours, by a key of the caller's, so that a window can be shown more than once (large, and
/// small on its desktop). They lie over each other in the order they are asked for, the last one on top: DWM draws them in
/// the order they were made, so one that is to lie higher than it does is made again, with all that are to lie over it.
/// One that is made again is there twice for a moment, never not at all: the old one goes when the new one is placed, so
/// that no frame of Windows' own shows the window missing.
#[derive(Default)]
pub struct Stack {
    live: Vec<(Shown, isize)>,
    /// Those Windows gave no picture of: not asked for again each frame.
    failed: Vec<u64>,
}

impl Stack {
    /// Shows exactly these, each as it is asked for. Only what changed is told to Windows.
    pub fn sync(&mut self, dest: HWND, want: &[Shown]) {
        if crate::ui::film::on() {
            return;
        }
        let want: Vec<Shown> = want.iter().filter(|w| !self.failed.contains(&w.key)).copied().collect();
        let id = |s: &Shown| (s.key, s.of.0 as isize);
        let stay = kept(&self.live.iter().map(|l| id(&l.0)).collect::<Vec<_>>(), &want.iter().map(id).collect::<Vec<_>>());
        let (keep, go): (Vec<_>, Vec<_>) = std::mem::take(&mut self.live).into_iter().partition(|(l, _)| want[..stay].iter().any(|w| id(w) == id(l)));
        self.live = keep;
        for w in &want {
            let i = match self.live.iter().position(|l| l.0.key == w.key) {
                Some(i) => i,
                None => {
                    let Ok(t) = (unsafe { DwmRegisterThumbnail(dest, w.of) }) else {
                        self.failed.push(w.key);
                        continue;
                    };
                    // Not yet as it is asked for: told below.
                    self.live.push((Shown { strength: 0, at: RECT::default(), ..*w }, t));
                    self.live.len() - 1
                }
            };
            if self.live[i].0 == *w {
                continue;
            }
            let p = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY | if w.part.is_some() { DWM_TNP_RECTSOURCE } else { 0 },
                rcDestination: w.at,
                rcSource: w.part.unwrap_or_default(),
                opacity: w.strength,
                fVisible: (w.strength > 0 && w.at.right > w.at.left && w.at.bottom > w.at.top).into(),
                fSourceClientAreaOnly: false.into(),
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(self.live[i].1, &p);
            }
            self.live[i].0 = *w;
        }
        for (_, t) in go {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
    }

    pub fn clear(&mut self) {
        self.failed.clear();
        for (_, t) in self.live.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(t);
            }
        }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.clear();
    }
}

/// How many of `want`, from the one behind all others, can stay as they are among the pictures there are (`live`, in the
/// order they were made): they lie in the order asked for. The rest are made again, in that order, and so lie over them.
/// Pure.
fn kept<T: PartialEq>(live: &[T], want: &[T]) -> usize {
    let mut at = 0;
    for (n, w) in want.iter().enumerate() {
        match live[at..].iter().position(|l| l == w) {
            Some(p) => at += p + 1,
            None => return n,
        }
    }
    want.len()
}

/// `src` (w x h) scaled to fit inside `box_` and centred in it. Pure.
pub fn fit(w: f32, h: f32, bx: f32, by: f32, bw: f32, bh: f32) -> (f32, f32, f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (bx, by, bw, bh);
    }
    let k = (bw / w).min(bh / h);
    let (fw, fh) = (w * k, h * k);
    (bx + (bw - fw) / 2.0, by + (bh - fh) / 2.0, fw, fh)
}

#[cfg(test)]
mod tests {
    #[test]
    fn pictures_lie_in_the_order_asked_for() {
        use super::kept;
        assert_eq!(kept::<u64>(&[], &[1, 2]), 0);
        assert_eq!(kept(&[1, 2], &[1, 2, 3]), 2, "a new one on top: the others stay");
        assert_eq!(kept(&[1, 2], &[3, 1, 2]), 0, "a new one under them: all again");
        assert_eq!(kept(&[1, 2, 3, 4], &[1, 2, 4, 3]), 3, "one comes to the top: it alone again");
        assert_eq!(kept(&[1, 2, 3, 4], &[1, 4, 2, 3]), 2, "one goes down: those over it again");
        assert_eq!(kept(&[1, 2, 3], &[1, 3]), 2, "one that went from between them");
        assert_eq!(kept(&[1, 2, 3], &[1, 2, 5, 3]), 2, "a new one between: it and those over it");
        // Task View: three small pictures under three large ones, and the window gone to comes to the top.
        assert_eq!(kept(&[11, 12, 13, 21, 22, 23], &[11, 12, 13, 21, 23, 22]), 5, "its large picture alone is made again");
        assert_eq!(kept(&[11, 12, 13, 21, 22, 23], &[11, 13, 12, 21, 23, 22]), 2, "its small one moved too: every large one again");
    }

    #[test]
    fn fits_and_centres() {
        assert_eq!(super::fit(200.0, 100.0, 0.0, 0.0, 100.0, 100.0), (0.0, 25.0, 100.0, 50.0));
        assert_eq!(super::fit(100.0, 200.0, 10.0, 0.0, 100.0, 100.0), (35.0, 0.0, 50.0, 100.0));
    }
}
