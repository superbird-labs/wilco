//! Your screen on Windows: the person's own screen through GDI pictures, SendInput clicks,
//! scrolls and keys, EnumWindows' windows and UI Automation's focused field. The tools (see
//! `computer`) ask before every action; this only sees and acts. The arithmetic and rules
//! are in `screen_win_math`, which every OS tests.

use super::screen_win_math::{may_act, never_reachable, to_absolute, utf16_inputs};
use crate::computer::{win_key, Button, Combo, Element, Seen, Window};
use crate::driver::{Aside, Driver, Field, FieldNow, StepAside};
use image::RgbaImage;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    SRCCOPY,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern,
    UIA_ValuePatternId,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SetForegroundWindow, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TOOLWINDOW,
};

const NOT_IN_FRONT: &str = "That window did not come to the front. Look again.";
const NO_CAPTURE: &str = "Windows did not give a picture of the screen. Try again.";
const BLOCKED: &str = "Windows did not take Wilco's input. Look again.";

/// A window as the screen lists it.
struct Win {
    id: i64,
    pid: i64,
    app: String,
    title: String,
    rect: [i64; 4],
}

/// The person's own screen on Windows, for one job.
pub struct WinScreen {
    last: Mutex<Option<Seen>>,
    aside: Box<StepAside>,
}

impl WinScreen {
    /// Whether Wilco is still in front or has a window showing.
    pub fn wilco_shown() -> bool {
        let me = std::process::id();
        pid_of(front()) == me
            || top_windows().into_iter().any(|h| unsafe {
                pid_of(h) == me && IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool()
            })
    }

    /// `aside(true)` steps Wilco's panel away and confirms it is hidden; `aside(false)` brings it back.
    pub fn new(aside: impl Fn(bool) -> Result<(), String> + Send + Sync + 'static) -> WinScreen {
        // pictures and input in the same pixels on every screen; a process set already says no
        let _ =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        WinScreen {
            last: Mutex::new(None),
            aside: Box::new(aside),
        }
    }
}

/// The virtual screen (all screens): `(x, y, width, height)`.
fn virtual_screen() -> (i32, i32, i32, i32) {
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

fn hwnd(id: i64) -> HWND {
    HWND(id as isize as *mut _)
}

fn text_of(f: impl FnOnce(&mut [u16]) -> i32) -> String {
    let mut buf = [0u16; 512];
    let n = f(&mut buf).clamp(0, 512) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn pid_of(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    pid
}

/// The program's name of process `pid`, as its file is called.
fn app_of(pid: u32) -> String {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            p,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut n,
        );
        let _ = CloseHandle(p);
        if ok.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        std::path::Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The integrity level of process `pid` (`None`: this one): medium 0x2000, administrator
/// 0x3000. `None` when Windows does not say.
fn integrity(pid: Option<u32>) -> Option<u32> {
    unsafe {
        let p = match pid {
            None => GetCurrentProcess(),
            Some(pid) => OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?,
        };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(p, TOKEN_QUERY, &mut token);
        if pid.is_some() {
            let _ = CloseHandle(p);
        }
        opened.ok()?;
        // u64s: the label holds a pointer
        let mut buf = [0u64; 64];
        let mut n = 0;
        let got = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            std::mem::size_of_val(&buf) as u32,
            &mut n,
        );
        let _ = CloseHandle(token);
        got.ok()?;
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        let count = *GetSidSubAuthorityCount(sid);
        Some(*GetSidSubAuthority(sid, count.checked_sub(1)? as u32))
    }
}

/// Whether Wilco may act on top-level window `h`: never Windows' security prompts, and never a
/// window above Wilco's integrity level (Windows would drop the input without a word).
fn reachable(h: HWND) -> Result<(), String> {
    let class = text_of(|b| unsafe { GetClassNameW(h, b) });
    let title = text_of(|b| unsafe { GetWindowTextW(h, b) });
    may_act(&class, &title, pid_of(h), integrity).map_err(String::from)
}

fn front() -> HWND {
    unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) }
}

/// Every top-level window, front to back.
fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, all: LPARAM) -> BOOL {
        let all = &mut *(all.0 as *mut Vec<HWND>);
        all.push(h);
        BOOL(1)
    }
    let mut all: Vec<HWND> = vec![];
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    all
}

/// The windows on screen, front to back: the person's apps only, never Wilco's own, minimized
/// ones or Windows' security prompts.
fn listed() -> Vec<Win> {
    let me = std::process::id();
    let all = top_windows();
    all.into_iter()
        .filter_map(|h| unsafe {
            let tool = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || tool {
                return None;
            }
            let title = text_of(|b| GetWindowTextW(h, b));
            let class = text_of(|b| GetClassNameW(h, b));
            let pid = pid_of(h);
            if title.is_empty() || pid == me || never_reachable(&class, &title) {
                return None;
            }
            let mut r = RECT::default();
            GetWindowRect(h, &mut r).ok()?;
            Some(Win {
                id: h.0 as isize as i64,
                pid: pid as i64,
                app: app_of(pid),
                title,
                rect: [r.left, r.top, r.right - r.left, r.bottom - r.top].map(i64::from),
            })
        })
        .collect()
}

fn capture() -> Result<RgbaImage, String> {
    let (x, y, w, h) = virtual_screen();
    if w <= 0 || h <= 0 {
        return Err(NO_CAPTURE.into());
    }
    let mut buf = vec![0u8; w as usize * h as usize * 4];
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let copied = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // top row first
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if copied.is_err() || rows != h {
            return Err(NO_CAPTURE.into());
        }
    }
    // shortcut: GDI only; a window that shows black here wants Windows Graphics Capture
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    RgbaImage::from_raw(w as u32, h as u32, buf).ok_or_else(|| NO_CAPTURE.to_string())
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    match n as usize == inputs.len() {
        true => Ok(()),
        false => Err(BLOCKED.into()),
    }
}

fn mouse(at: (i32, i32), flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: at.0,
                dy: at.1,
                mouseData: data as u32,
                // absolute, across the whole virtual desktop
                dwFlags: MOUSE_EVENT_FLAGS(flags | 0x8000 | 0x4000),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: KEYBD_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// `at` on a screen of `size`: its pixel on the virtual screen (counted from its top left).
fn pixel((x, y): (u32, u32), (w, h): (u32, u32)) -> (u32, u32) {
    let (_, _, vw, vh) = virtual_screen();
    let k = |v: u32, of: u32, to: i32| (v as u64 * to.max(0) as u64 / of.max(1) as u64) as u32;
    (k(x, w, vw), k(y, h, vh))
}

/// The top-level window under `p` (a virtual-screen pixel) may be acted on.
fn reachable_at(p: (u32, u32)) -> Result<(), String> {
    let (vx, vy, _, _) = virtual_screen();
    let at = POINT {
        x: vx + p.0 as i32,
        y: vy + p.1 as i32,
    };
    let h = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    reachable(h)
}

fn move_to(p: (u32, u32)) -> Result<(), String> {
    send(&[mouse(to_absolute(p, virtual_screen()), 0x0001, 0)])?;
    std::thread::sleep(Duration::from_millis(30));
    Ok(())
}

/// UI Automation, on this thread.
fn uia() -> Option<IUIAutomation> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
    }
}

fn focused() -> Option<IUIAutomationElement> {
    unsafe { uia()?.GetFocusedElement().ok() }
}

/// What tells one focused element from another without holding it: its window and place.
fn identity(e: &IUIAutomationElement) -> Option<(isize, [i32; 4])> {
    unsafe {
        let h = e.CurrentNativeWindowHandle().ok()?;
        let r = e.CurrentBoundingRectangle().ok()?;
        Some((h.0 as isize, [r.left, r.top, r.right, r.bottom]))
    }
}

fn role_of(e: &IUIAutomationElement) -> Option<String> {
    unsafe {
        if e.CurrentIsPassword().ok()?.as_bool() {
            return Some("password".into());
        }
        Some(format!("uia {}", e.CurrentControlType().ok()?.0))
    }
}

impl Driver for WinScreen {
    fn real(&self) -> bool {
        true
    }
    fn size(&self, _: &AtomicBool) -> Result<(u32, u32), String> {
        let (_, _, w, h) = virtual_screen();
        Ok((w.max(0) as u32, h.max(0) as u32))
    }
    fn shot(
        &self,
        area: Option<(u32, u32, u32, u32)>,
        _: &AtomicBool,
    ) -> Result<RgbaImage, String> {
        let img = capture()?;
        let Some((x, y, w, h)) = area else {
            return Ok(img);
        };
        let (iw, ih) = img.dimensions();
        let (x, y) = (x.min(iw), y.min(ih));
        Ok(image::imageops::crop_imm(&img, x, y, w.min(iw - x), h.min(ih - y)).to_image())
    }
    fn windows(&self, _: &AtomicBool) -> Result<Vec<Window>, String> {
        let f = front().0 as isize as i64;
        Ok(listed()
            .into_iter()
            .map(|w| Window {
                id: w.id,
                app: crate::docs::clean_name(&w.app),
                title: crate::docs::clean_name(&w.title),
                focused: w.id == f,
            })
            .collect())
    }
    fn focus(&self, id: i64, stop: &AtomicBool) -> Result<Window, String> {
        let ws = listed();
        let w = ws.iter().find(|w| w.id == id);
        let w = w.ok_or("That window is not open any more. List the windows again.")?;
        let h = hwnd(id);
        reachable(h)?;
        unsafe {
            // Windows lets the thread that has the keyboard hand the front on
            let theirs = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let me = GetCurrentThreadId();
            let joined =
                theirs != 0 && theirs != me && AttachThreadInput(me, theirs, true).as_bool();
            let _ = SetForegroundWindow(h);
            if joined {
                let _ = AttachThreadInput(me, theirs, false);
            }
        }
        let end = Instant::now() + Duration::from_millis(500);
        while front() != h {
            if stop.load(Ordering::SeqCst) {
                return Err("Stopped".into());
            }
            if Instant::now() >= end {
                return Err(NOT_IN_FRONT.into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(Window {
            id,
            app: crate::docs::clean_name(&w.app),
            title: crate::docs::clean_name(&w.title),
            focused: true,
        })
    }
    fn focused_role(&self) -> Option<String> {
        role_of(&focused()?)
    }
    fn click(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        button: Button,
        _: &AtomicBool,
    ) -> Result<(), String> {
        let p = pixel(at, size);
        reachable_at(p)?;
        move_to(p)?;
        let (down, up) = match button {
            Button::Left => (0x0002, 0x0004),
            Button::Right => (0x0008, 0x0010),
        };
        let abs = to_absolute(p, virtual_screen());
        send(&[mouse(abs, down, 0), mouse(abs, up, 0)])
    }
    fn scroll(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        down: bool,
        _: &AtomicBool,
    ) -> Result<(), String> {
        let p = pixel(at, size);
        reachable_at(p)?;
        move_to(p)?;
        // three notches; up is positive
        let by = if down { -360 } else { 360 };
        send(&[mouse(to_absolute(p, virtual_screen()), 0x0800, by)])
    }
    fn type_text(
        &self,
        text: &str,
        go: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        reachable(front())?;
        for (i, c) in text.chars().enumerate() {
            go(i)?;
            let inputs: Vec<INPUT> = utf16_inputs(&c.to_string())
                .into_iter()
                .flat_map(|u| [key(0, u, 0x0004), key(0, u, 0x0004 | 0x0002)])
                .collect();
            send(&inputs)?;
            // the app takes the key before the next check asks it about the focus
            std::thread::sleep(Duration::from_millis(15));
        }
        go(text.chars().count())
    }
    fn keys(&self, combo: &Combo, _: &AtomicBool) -> Result<(), String> {
        reachable(front())?;
        let (vk, mods) =
            win_key(combo).ok_or_else(|| format!("Windows has no key {}.", combo.said()))?;
        // arrows and the editing keys are the extended ones, not the number pad's
        let ext = if matches!(vk, 0x21..=0x28 | 0x2D | 0x2E) {
            0x0001
        } else {
            0
        };
        let mut inputs: Vec<INPUT> = mods.iter().map(|&m| key(m, 0, 0)).collect();
        inputs.push(key(vk, 0, ext));
        inputs.push(key(vk, 0, ext | 0x0002));
        inputs.extend(mods.iter().rev().map(|&m| key(m, 0, 0x0002)));
        send(&inputs)
    }
    fn aside(&self) -> Result<Aside<'_>, String> {
        let f = &self.aside;
        let guard = Aside(Some(Box::new(move || {
            let _ = f(false);
        })));
        f(true)?; // the guard brings it back
        Ok(guard)
    }
    fn last(&self) -> &Mutex<Option<Seen>> {
        &self.last
    }
    fn sway_json_until(&self, what: &str, _: &AtomicBool, _: Instant) -> Result<Value, String> {
        let (vx, vy, vw, vh) = virtual_screen();
        let rect = |[x, y, w, h]: [i64; 4]| json!({"x": x, "y": y, "width": w, "height": h});
        if what == "get_outputs" {
            let all = [0, 0, vw as i64, vh as i64];
            return Ok(json!([{"active": true, "rect": rect(all)}]));
        }
        // the shape the tools read: sway's tree, one node per window, from the screen's top left
        let f = front().0 as isize as i64;
        let nodes: Vec<Value> = listed()
            .iter()
            .map(|w| {
                let [x, y, ww, wh] = w.rect;
                json!({"id": w.id, "pid": w.pid, "type": "con", "focused": w.id == f,
                    "app_id": w.app, "name": w.title,
                    "rect": rect([x - vx as i64, y - vy as i64, ww, wh])})
            })
            .collect();
        Ok(json!({"nodes": nodes}))
    }
    fn controls(&self, _: i64, _: [i64; 4]) -> Vec<Element> {
        // shortcut: no numbered controls on Windows yet; cells still aim. Walk UIA when wanted
        vec![]
    }
    fn field(&self, _: i64) -> Option<Field> {
        // the field that has the keyboard, whichever process draws it (a Store app's is not
        // its frame's)
        let el = focused()?;
        let role = role_of(&el)?;
        let was = identity(&el);
        Some(Field {
            role,
            ask: Box::new(move || -> Option<FieldNow> {
                let now = focused()?;
                let same = was.is_some() && identity(&now) == was;
                // shortcut: the text's length stands in for the caret; read TextPattern2's
                // caret when typing in the middle of a field is wanted
                let typed = unsafe {
                    now.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        .and_then(|v| v.CurrentValue())
                        .ok()
                        .map(|v| {
                            let n = v.len() as i32;
                            (n, n)
                        })
                };
                Some((same, typed))
            }),
        })
    }
    fn clear_clipboard(&self, _: &str, _: &AtomicBool) -> Result<(), String> {
        // the person's clipboard is theirs: the tools never empty it on a real screen
        Ok(())
    }
}
