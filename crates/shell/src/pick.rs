//! Picking a file, and picking a colour from the screen.
use crate::jobs::{Link, Msg};
use smooth_core::color::Color;
use smooth_core::i18n::tr;
use smooth_platform::{image, util::hwnd, wins};
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering::SeqCst};
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Blocks, so call it on its own thread.
fn ask(kind: &GUID, name: &str, pattern: PCWSTR, suggest: PCWSTR) -> Option<String> {
    unsafe {
        CoUninitialize();
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let d: IFileDialog = CoCreateInstance(kind, None, CLSCTX_ALL).ok()?;
        let name = HSTRING::from(name);
        d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: pattern }]).ok()?;
        if !suggest.is_null() {
            d.SetFileName(suggest).ok()?;
            d.SetDefaultExtension(w!("toml")).ok()?;
        }
        d.Show(None).ok()?;
        d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok().map(smooth_platform::util::take)
    }
}
pub fn picture() -> Option<String> {
    ask(&FileOpenDialog, tr("Picture"), w!("*.png;*.ico;*.jpg;*.jpeg;*.webp;*.bmp"), PCWSTR::null())
}
pub fn program() -> Option<String> {
    ask(&FileOpenDialog, tr("Programs"), w!("*.exe"), PCWSTR::null())
}
/// A file with settings, to write into or to read from.
pub fn settings(save: bool) -> Option<String> {
    let (kind, suggest) = if save { (&FileSaveDialog, w!("Smooth.toml")) } else { (&FileOpenDialog, PCWSTR::null()) };
    ask(kind, tr("Settings"), w!("*.toml"), suggest)
}

/// Where the pointer is while a colour is being picked: x above, y below.
static AT: AtomicI64 = AtomicI64::new(0);
static STATE: AtomicU8 = AtomicU8::new(IDLE);
const IDLE: u8 = 0;
const LOOKING: u8 = 1;
const TAKEN: u8 = 2;
const DROPPED: u8 = 3;

// A single downsample on activation. Only the three colours leave this worker.
fn window_sample(h: isize) -> Option<image::Pixels> {
    let w = hwnd(h);
    unsafe {
        let mut r = RECT::default();
        GetClientRect(w, &mut r).ok()?;
        if r.right < 48 || r.bottom < 12 || IsIconic(w).as_bool() || !IsWindowVisible(w).as_bool() || wins::root_owner(wins::foreground()) != h {
            return None;
        }
        // GPU-backed windows often have a black window DC. Read only the visible
        // client area on its monitor, without layered windows or a full-size copy.
        let mut origin = POINT::default();
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !ClientToScreen(w, &mut origin).as_bool() || !GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONULL), &mut info).as_bool() {
            return None;
        }
        let x = origin.x.max(info.rcMonitor.left);
        let y = origin.y.max(info.rcMonitor.top);
        let width = (origin.x + r.right).min(info.rcMonitor.right) - x;
        let height = (origin.y + r.bottom).min(info.rcMonitor.bottom) - y;
        if width < 48 || height < 12 {
            return None;
        }
        let src = GetDC(None);
        if src.is_invalid() {
            return None;
        }
        let dst = CreateCompatibleDC(Some(src));
        let bitmap = CreateCompatibleBitmap(src, 48, 12);
        let sampled = if dst.is_invalid() || bitmap.is_invalid() {
            None
        } else {
            let old = SelectObject(dst, bitmap.into());
            let ok = StretchBlt(dst, 0, 0, 48, 12, Some(src), x, y, width, height, SRCCOPY).as_bool();
            SelectObject(dst, old);
            if ok {
                image::from_hbitmap(bitmap)
            } else {
                None
            }
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dst);
        ReleaseDC(None, src);
        sampled
    }
}

fn thirds(sample: &image::Pixels) -> Option<[Color; 3]> {
    let mut zones: [_; 3] = std::array::from_fn(|_| Vec::with_capacity(sample.bgra.len() / 3));
    for row in sample.bgra.chunks_exact(sample.w as usize * 4) {
        for (i, &[b, g, r, _]) in row.as_chunks::<4>().0.iter().enumerate() {
            // Screen DCs do not supply alpha. Ignore near-neutral chrome.
            if r.max(g).max(b) - r.min(g).min(b) >= 18 {
                zones[3 * i / sample.w as usize].extend_from_slice(&[r, g, b, 255]);
            }
        }
    }
    let colors = zones.map(|zone| if zone.len() >= 4 * 3 { smooth_core::color::accent(&zone) } else { None });
    let center = colors[1].or_else(|| match (colors[0], colors[2]) {
        (Some(a), Some(b)) => Some(a.mix(b, 0.5)),
        (a, b) => a.or(b),
    })?;
    Some([colors[0].unwrap_or(center), center, colors[2].unwrap_or(center)])
}

pub fn icon_tint(bgra: &[u8]) -> Option<[Color; 3]> {
    let stride = (bgra.len() / (4 * 1024)).max(1);
    let rgba: Vec<_> = bgra.as_chunks::<4>().0.iter().step_by(stride).flat_map(|&[b, g, r, a]| [r, g, b, a]).collect();
    let color = smooth_core::color::accent(&rgba)?;
    Some([color; 3])
}

pub fn reflection(h: isize, cached: bool) -> Option<[Color; 3]> {
    let colors = window_sample(h).as_ref().and_then(thirds);
    if cached || colors.is_some() {
        return colors;
    }
    icon_tint(&wins::icon(h)?.bgra)
}

fn under(x: i32, y: i32) -> Color {
    unsafe {
        let dc = GetDC(None);
        let c = GetPixel(dc, x, y).0;
        ReleaseDC(None, dc);
        smooth_core::color::rgb((c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff))
    }
}
fn finish(state: u8) -> LRESULT {
    STATE.store(state, SeqCst);
    unsafe { PostQuitMessage(0) };
    LRESULT(1)
}
// Reading a pixel can take a whole frame, and every movement of the mouse waits for this
// function. So it only writes down where the pointer is.
unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && STATE.load(SeqCst) == LOOKING {
            let p = (*(l.0 as *const MSLLHOOKSTRUCT)).pt;
            AT.store((p.x as i64) << 32 | p.y as u32 as i64, SeqCst);
            match w.0 as u32 {
                // Both the press and the release are ours, so nothing under the pointer is clicked.
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => return LRESULT(1),
                WM_LBUTTONUP => return finish(TAKEN),
                WM_RBUTTONUP => return finish(DROPPED),
                _ => {}
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}
unsafe extern "system" fn keys(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode == VK_ESCAPE.0 as u32 {
            return finish(DROPPED);
        }
        CallNextHookEx(None, code, w, l)
    }
}

/// Follow the pointer until a click, Esc or the right button.
pub fn colour(link: &Link) {
    if STATE.compare_exchange(IDLE, LOOKING, SeqCst, SeqCst).is_err() {
        return;
    }
    let (x, y) = smooth_platform::util::cursor();
    AT.store((x as i64) << 32 | y as u32 as i64, SeqCst);
    smooth_platform::util::thread("colour hook", || unsafe {
        let hooks = [SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), None, 0), SetWindowsHookExW(WH_KEYBOARD_LL, Some(keys), None, 0)];
        if hooks.iter().all(|h| h.is_ok()) {
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {}
        } else {
            STATE.store(DROPPED, SeqCst);
        }
        for h in hooks.into_iter().flatten() {
            let _ = UnhookWindowsHookEx(h);
        }
    });
    let link = link.clone();
    smooth_platform::util::thread("colour", move || {
        let mut last = None;
        loop {
            let state = STATE.load(SeqCst);
            let at = AT.load(SeqCst);
            let (x, y) = ((at >> 32) as i32, at as i32);
            if state == DROPPED {
                link.send(Msg::Picked(None));
                break;
            }
            // What is under a resting pointer may change as well.
            let now = (under(x, y), x, y, state == TAKEN);
            if last != Some(now) {
                last = Some(now);
                link.send(Msg::Picked(last));
            }
            if state == TAKEN {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        STATE.store(IDLE, SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflection_reads_three_zones_and_ignores_neutral_pixels() {
        let sample = |zones: [[u8; 4]; 3]| image::Pixels { w: 3, h: 12, bgra: zones.concat().repeat(12) };
        let (red, green, blue, gray) = ([0, 0, 255, 0], [0, 255, 0, 0], [255, 0, 0, 0], [80, 80, 80, 0]);
        let [a, b, c] = thirds(&sample([red, green, blue])).unwrap();
        assert!(a.r > a.g && b.g > b.b && c.b > c.r);
        assert_eq!(thirds(&sample([gray; 3])), None);
        assert_eq!(thirds(&sample([gray, green, gray])), Some([b; 3]));
        assert_eq!(thirds(&sample([red, gray, blue])), Some([a, a.mix(c, 0.5), c]));
        assert_eq!(icon_tint(&[0, 0, 255, 255].repeat(12)), Some([a; 3]));
        assert_eq!(icon_tint(&[255, 0, 0, 0]), None);
    }

    #[test]
    #[ignore = "samples the foreground window on an interactive desktop"]
    fn reflection_desktop() {
        let h = wins::root_owner(wins::foreground());
        let start = std::time::Instant::now();
        let sample = window_sample(h).unwrap();
        assert_eq!((sample.w, sample.h), (48, 12));
        let palette = thirds(&sample);
        println!("Window sample: {:?}, chromatic: {}", start.elapsed(), palette.is_some());
        assert!(sample.bgra.as_chunks::<4>().0.iter().any(|p| p[..3] != [0; 3]), "use a visible non-black window");
    }
}
