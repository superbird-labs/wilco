//! Your screen on a Mac: ScreenCaptureKit sees it, CGEvent clicks and types, Accessibility
//! names the window in front and its focused field. Every action asks first (the tools'
//! `always_asks` holds for a real screen), and a permission taken away mid-job ends the job
//! with [`WAITING`].
#![allow(non_upper_case_globals)]

use super::screen_perm::{Probe, WAITING};
use crate::computer::{mac_key, Button, Combo, Element, Seen, Window, SHOT};
use crate::driver::{Aside, Driver, Field, FieldNow, StepAside};
use block2::RcBlock;
use image::RgbaImage;
use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use serde_json::{json, Value};
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CFRange {
    location: isize,
    length: isize,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(x: Ref);
    fn CFRetain(x: Ref) -> Ref;
    fn CFEqual(a: Ref, b: Ref) -> bool;
    fn CFGetTypeID(x: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
    fn CFDictionaryGetValue(d: Ref, key: Ref) -> Ref;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        n: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> Ref;
    fn CFNumberGetValue(n: Ref, kind: isize, out: *mut c_void) -> bool;
    fn CFStringCreateWithBytes(alloc: Ref, b: *const u8, n: isize, enc: u32, bom: bool) -> Ref;
    fn CFStringGetLength(s: Ref) -> isize;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: isize, enc: u32) -> bool;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: Ref;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(d: u32) -> CGRect;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGEventCreateMouseEvent(src: Ref, kind: u32, at: CGPoint, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(src: Ref, key: u16, down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent2(
        src: Ref,
        units: u32,
        n: u32,
        w1: i32,
        w2: i32,
        w3: i32,
    ) -> Ref;
    fn CGEventKeyboardSetUnicodeString(e: Ref, n: usize, s: *const u16);
    fn CGEventSetFlags(e: Ref, flags: u64);
    fn CGEventPost(tap: u32, e: Ref);
    fn CGWindowListCopyWindowInfo(option: u32, relative: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(d: Ref, r: *mut CGRect) -> bool;
    fn CGImageGetWidth(i: Ref) -> usize;
    fn CGImageGetHeight(i: Ref) -> usize;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        w: usize,
        h: usize,
        bits: usize,
        row: usize,
        space: Ref,
        info: u32,
    ) -> Ref;
    fn CGContextDrawImage(c: Ref, r: CGRect, i: Ref);
    static kCGWindowLayer: Ref;
    static kCGWindowNumber: Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowOwnerName: Ref;
    static kCGWindowName: Ref;
    static kCGWindowBounds: Ref;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
    fn AXUIElementCreateSystemWide() -> Ref;
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(e: Ref, attr: Ref, out: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(e: Ref, attr: Ref, value: Ref) -> i32;
    fn AXUIElementPerformAction(e: Ref, action: Ref) -> i32;
    fn AXValueGetValue(v: Ref, kind: u32, out: *mut c_void) -> bool;
    static kAXTrustedCheckOptionPrompt: Ref;
}

// the classes ScreenCaptureKit and AppKit hold, found by name at run time
#[link(name = "ScreenCaptureKit", kind = "framework")]
extern "C" {}
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

const UTF8: u32 = 0x0800_0100;
const NUMBER_I64: isize = 4;
const RANGE: u32 = 4;
const HID: u32 = 0;
const NOT_IN_FRONT: &str =
    "The window you approved did not come to the front, so Wilco did nothing. Look again.";
const NO_CAPTURE: &str =
    "Wilco could not take a picture of your screen. It needs macOS 14 or later.";

/// A Core Foundation object this holds, released when it goes.
struct Cf(Ref);
// SAFETY: Core Foundation objects are thread-safe to retain, release and read
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}
impl Cf {
    fn new(r: Ref) -> Option<Cf> {
        (!r.is_null()).then_some(Cf(r))
    }
}

fn cf_str(s: &str) -> Cf {
    Cf(unsafe {
        CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, false)
    })
}

/// A CFString's text; `None` for anything else.
fn string_of(r: Ref) -> Option<String> {
    unsafe {
        if r.is_null() || CFGetTypeID(r) != CFStringGetTypeID() {
            return None;
        }
        let size = CFStringGetLength(r) * 4 + 1;
        let mut buf = vec![0 as c_char; size as usize];
        if !CFStringGetCString(r, buf.as_mut_ptr(), size, UTF8) {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

fn number_of(r: Ref) -> Option<i64> {
    unsafe {
        if r.is_null() || CFGetTypeID(r) != CFNumberGetTypeID() {
            return None;
        }
        let mut n = 0i64;
        CFNumberGetValue(r, NUMBER_I64, (&mut n as *mut i64).cast()).then_some(n)
    }
}

/// An accessibility attribute of `e`, owned.
fn attr(e: Ref, name: &str) -> Option<Cf> {
    let mut out: Ref = std::ptr::null();
    let key = cf_str(name);
    let ok = unsafe { AXUIElementCopyAttributeValue(e, key.0, &mut out) } == 0;
    if ok {
        Cf::new(out)
    } else {
        None
    }
}

/// A field's role as the password guard reads it: its subrole ("AXSecureTextField"), else its role.
fn role_of(e: Ref) -> Option<String> {
    attr(e, "AXSubrole")
        .and_then(|s| string_of(s.0))
        .or_else(|| attr(e, "AXRole").and_then(|s| string_of(s.0)))
}

/// Screen Recording and Accessibility, as macOS has them for Wilco.
pub struct MacProbe;

impl Probe for MacProbe {
    fn screen(&self) -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }
    fn input(&self) -> bool {
        unsafe { AXIsProcessTrusted() }
    }
    fn ask_screen(&self) {
        unsafe { CGRequestScreenCaptureAccess() };
    }
    fn ask_input(&self) {
        unsafe {
            let (k, v) = (kAXTrustedCheckOptionPrompt, kCFBooleanTrue);
            let opts = Cf(CFDictionaryCreate(
                std::ptr::null(),
                &k,
                &v,
                1,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            ));
            AXIsProcessTrustedWithOptions(opts.0);
        }
    }
}

pub fn probe() -> impl Probe {
    MacProbe
}

/// A window as the screen lists it.
struct Win {
    id: i64,
    pid: i64,
    app: String,
    title: String,
    rect: [i64; 4],
}

/// The person's own screen on a Mac, for one job.
pub struct MacScreen {
    last: Mutex<Option<Seen>>,
    aside: Box<StepAside>,
}

impl MacScreen {
    /// `aside(true)` steps Wilco's panel away and confirms it is hidden; `aside(false)` brings it back.
    pub fn new(aside: impl Fn(bool) -> Result<(), String> + Send + Sync + 'static) -> MacScreen {
        MacScreen {
            last: Mutex::new(None),
            aside: Box::new(aside),
        }
    }

    fn bounds() -> CGRect {
        unsafe { CGDisplayBounds(CGMainDisplayID()) }
    }

    fn can_act() -> Result<(), String> {
        match unsafe { AXIsProcessTrusted() } {
            true => Ok(()),
            false => Err(WAITING.into()),
        }
    }

    /// The app in front, by its process.
    fn front_pid() -> Option<i64> {
        let ws = AnyClass::get(c"NSWorkspace")?;
        unsafe {
            let shared: *mut AnyObject = msg_send![ws, sharedWorkspace];
            if shared.is_null() {
                return None;
            }
            let app: *mut AnyObject = msg_send![shared, frontmostApplication];
            if app.is_null() {
                return None;
            }
            let pid: i32 = msg_send![app, processIdentifier];
            Some(pid as i64)
        }
    }

    /// Whether Wilco is still in front or has a window on screen.
    pub fn wilco_shown() -> bool {
        let me = std::process::id() as i64;
        Self::front_pid() == Some(me) || Self::on_screen().iter().any(|w| w.pid == me)
    }

    /// The windows on screen, front to back: the person's apps only, never Wilco's own.
    fn listed() -> Vec<Win> {
        let me = std::process::id() as i64;
        let mut out = Self::on_screen();
        out.retain(|w| w.pid != me);
        out
    }

    /// Every app's normal windows on screen, front to back.
    fn on_screen() -> Vec<Win> {
        let mut out = vec![];
        unsafe {
            // on screen only, and no desktop elements
            let Some(list) = Cf::new(CGWindowListCopyWindowInfo(1 | 16, 0)) else {
                return out;
            };
            for i in 0..CFArrayGetCount(list.0) {
                let d = CFArrayGetValueAtIndex(list.0, i);
                let get = |k: Ref| CFDictionaryGetValue(d, k);
                if number_of(get(kCGWindowLayer)) != Some(0) {
                    continue;
                }
                let (Some(id), Some(pid)) = (
                    number_of(get(kCGWindowNumber)),
                    number_of(get(kCGWindowOwnerPID)),
                ) else {
                    continue;
                };
                let mut r = CGRect::default();
                let b = get(kCGWindowBounds);
                if b.is_null() || !CGRectMakeWithDictionaryRepresentation(b, &mut r) {
                    continue;
                }
                out.push(Win {
                    id,
                    pid,
                    app: string_of(get(kCGWindowOwnerName)).unwrap_or_default(),
                    title: string_of(get(kCGWindowName)).unwrap_or_default(),
                    rect: [r.origin.x, r.origin.y, r.size.width, r.size.height].map(|v| v as i64),
                });
            }
        }
        out
    }

    /// The window in front: the front app's first window.
    fn focused_id(ws: &[Win]) -> Option<i64> {
        let pid = Self::front_pid()?;
        ws.iter().find(|w| w.pid == pid).map(|w| w.id)
    }

    fn capture() -> Result<RgbaImage, String> {
        if !unsafe { CGPreflightScreenCaptureAccess() } {
            return Err(WAITING.into());
        }
        let class = |n: &CStr| AnyClass::get(n).ok_or_else(|| NO_CAPTURE.to_string());
        /// An object handed from ScreenCaptureKit's queue to this thread.
        struct Sent(Retained<AnyObject>);
        // SAFETY: only read on the receiving thread once the handler has given it up
        unsafe impl Send for Sent {}
        let (tx, rx) = mpsc::channel::<Option<Sent>>();
        let got = RcBlock::new(move |content: *mut AnyObject, _: *mut AnyObject| {
            let _ = tx.send(unsafe { Retained::retain(content) }.map(Sent));
        });
        unsafe {
            let _: () = msg_send![
                class(c"SCShareableContent")?,
                getShareableContentWithCompletionHandler: &*got
            ];
        }
        let content = rx
            .recv_timeout(SHOT)
            .map_err(|_| NO_CAPTURE.to_string())?
            .ok_or_else(|| WAITING.to_string())?;
        let main = unsafe { CGMainDisplayID() };
        let b = Self::bounds();
        let filter: Retained<AnyObject> = unsafe {
            let displays: *mut AnyObject = msg_send![&*content.0, displays];
            if displays.is_null() {
                return Err(NO_CAPTURE.into());
            }
            let n: usize = msg_send![displays, count];
            let mut display: *mut AnyObject = std::ptr::null_mut();
            for i in 0..n {
                let d: *mut AnyObject = msg_send![displays, objectAtIndex: i];
                let id: u32 = msg_send![d, displayID];
                if display.is_null() || id == main {
                    display = d;
                }
                if id == main {
                    break;
                }
            }
            if display.is_null() {
                return Err(NO_CAPTURE.into());
            }
            let none: Retained<AnyObject> = msg_send![class(c"NSArray")?, array];
            let a: Allocated<AnyObject> = msg_send![class(c"SCContentFilter")?, alloc];
            msg_send![a, initWithDisplay: display, excludingWindows: &*none]
        };
        let config: Retained<AnyObject> =
            unsafe { msg_send![class(c"SCStreamConfiguration")?, new] };
        // the picture in points, as clicks are given
        let (w, h) = (b.size.width as usize, b.size.height as usize);
        unsafe {
            let _: () = msg_send![&*config, setWidth: w];
            let _: () = msg_send![&*config, setHeight: h];
            let _: () = msg_send![&*config, setShowsCursor: false];
        }
        /// A CGImage handed over from ScreenCaptureKit's queue, retained.
        struct Img(Ref);
        // SAFETY: a CGImage is immutable
        unsafe impl Send for Img {}
        let (tx, rx) = mpsc::channel::<Img>();
        let shot = RcBlock::new(move |img: *const c_void, _: *mut AnyObject| {
            let img = if img.is_null() {
                img
            } else {
                unsafe { CFRetain(img) }
            };
            let _ = tx.send(Img(img));
        });
        unsafe {
            let _: () = msg_send![
                class(c"SCScreenshotManager")?,
                captureImageWithFilter: &*filter,
                configuration: &*config,
                completionHandler: &*shot
            ];
        }
        let img = rx.recv_timeout(SHOT).map_err(|_| NO_CAPTURE.to_string())?;
        let img = Cf::new(img.0).ok_or_else(|| WAITING.to_string())?;
        Ok(rgba(&img))
    }
}

/// A CGImage's pixels, top row first.
fn rgba(img: &Cf) -> RgbaImage {
    unsafe {
        let (w, h) = (CGImageGetWidth(img.0), CGImageGetHeight(img.0));
        let mut buf = vec![0u8; w * h * 4];
        let space = Cf(CGColorSpaceCreateDeviceRGB());
        // premultiplied RGBA, byte order big-endian: R, G, B, A in memory
        let ctx = Cf(CGBitmapContextCreate(
            buf.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            space.0,
            1 | (4 << 12),
        ));
        let all = CGRect {
            origin: CGPoint::default(),
            size: CGSize {
                width: w as f64,
                height: h as f64,
            },
        };
        CGContextDrawImage(ctx.0, all, img.0);
        drop(ctx);
        RgbaImage::from_raw(w as u32, h as u32, buf).unwrap_or_default()
    }
}

fn post(e: Ref) -> Result<(), String> {
    let e = Cf::new(e).ok_or("macOS would not make the input event.")?;
    unsafe { CGEventPost(HID, e.0) };
    Ok(())
}

/// `at` on a screen of `size`, in the screen's points now.
fn point((x, y): (u32, u32), (w, h): (u32, u32)) -> CGPoint {
    let b = MacScreen::bounds();
    CGPoint {
        x: b.origin.x + x as f64 * b.size.width / w.max(1) as f64,
        y: b.origin.y + y as f64 * b.size.height / h.max(1) as f64,
    }
}

fn pause() {
    std::thread::sleep(Duration::from_millis(30));
}

impl Driver for MacScreen {
    fn real(&self) -> bool {
        true
    }
    fn size(&self, _: &AtomicBool) -> Result<(u32, u32), String> {
        let b = Self::bounds();
        Ok((b.size.width as u32, b.size.height as u32))
    }
    fn shot(
        &self,
        area: Option<(u32, u32, u32, u32)>,
        stop: &AtomicBool,
    ) -> Result<RgbaImage, String> {
        let img = Self::capture()?;
        let Some((x, y, w, h)) = area else {
            return Ok(img);
        };
        // the area is in points; the picture is cut in proportion
        let (sw, sh) = self.size(stop)?;
        let (iw, ih) = img.dimensions();
        let k = |v: u32, of: u32, by: u32| (v as u64 * by as u64 / of.max(1) as u64) as u32;
        let (cx, cy) = (k(x, sw, iw).min(iw), k(y, sh, ih).min(ih));
        let (cw, ch) = (k(w, sw, iw).min(iw - cx), k(h, sh, ih).min(ih - cy));
        Ok(image::imageops::crop_imm(&img, cx, cy, cw, ch).to_image())
    }
    fn windows(&self, _: &AtomicBool) -> Result<Vec<Window>, String> {
        let ws = Self::listed();
        let front = Self::focused_id(&ws);
        Ok(ws
            .into_iter()
            .map(|w| Window {
                id: w.id,
                app: crate::docs::clean_name(&w.app),
                title: crate::docs::clean_name(&w.title),
                focused: Some(w.id) == front,
            })
            .collect())
    }
    fn focus(&self, id: i64, stop: &AtomicBool) -> Result<Window, String> {
        Self::can_act()?;
        let ws = Self::listed();
        let w = ws.iter().find(|w| w.id == id);
        let w = w.ok_or("That window is not open any more. List the windows again.")?;
        let app =
            Cf::new(unsafe { AXUIElementCreateApplication(w.pid as i32) }).ok_or(NOT_IN_FRONT)?;
        unsafe {
            let front = cf_str("AXFrontmost");
            AXUIElementSetAttributeValue(app.0, front.0, kCFBooleanTrue);
        }
        // the app's window with this title comes up; shortcut: two windows with one title
        // raise the first, and the check below then refuses. Match by frame if that is seen
        if let Some(list) = attr(app.0, "AXWindows") {
            unsafe {
                for i in 0..CFArrayGetCount(list.0) {
                    let win = CFArrayGetValueAtIndex(list.0, i);
                    let title = attr(win, "AXTitle").and_then(|t| string_of(t.0));
                    if title.unwrap_or_default() == w.title {
                        let raise = cf_str("AXRaise");
                        AXUIElementPerformAction(win, raise.0);
                        break;
                    }
                }
            }
        }
        let end = Instant::now() + Duration::from_millis(500);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err("Stopped".into());
            }
            if Self::focused_id(&Self::listed()) == Some(id) {
                break;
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
        let system = Cf::new(unsafe { AXUIElementCreateSystemWide() })?;
        let el = attr(system.0, "AXFocusedUIElement")?;
        role_of(el.0)
    }
    fn click(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        button: Button,
        _: &AtomicBool,
    ) -> Result<(), String> {
        Self::can_act()?;
        let p = point(at, size);
        let (down, up, b) = match button {
            Button::Left => (1, 2, 0),
            Button::Right => (3, 4, 1),
        };
        unsafe {
            post(CGEventCreateMouseEvent(std::ptr::null(), 5, p, 0))?;
            pause();
            post(CGEventCreateMouseEvent(std::ptr::null(), down, p, b))?;
            post(CGEventCreateMouseEvent(std::ptr::null(), up, p, b))?;
        }
        Ok(())
    }
    fn scroll(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        down: bool,
        _: &AtomicBool,
    ) -> Result<(), String> {
        Self::can_act()?;
        let p = point(at, size);
        // lines; up is positive
        let lines = if down { -5 } else { 5 };
        unsafe {
            post(CGEventCreateMouseEvent(std::ptr::null(), 5, p, 0))?;
            pause();
            post(CGEventCreateScrollWheelEvent2(
                std::ptr::null(),
                1,
                1,
                lines,
                0,
                0,
            ))?;
        }
        Ok(())
    }
    fn type_text(
        &self,
        text: &str,
        go: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        Self::can_act()?;
        for (i, c) in text.chars().enumerate() {
            go(i)?;
            let mut units = [0u16; 2];
            let units = c.encode_utf16(&mut units);
            for down in [true, false] {
                unsafe {
                    let e = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                    if !e.is_null() {
                        CGEventKeyboardSetUnicodeString(e, units.len(), units.as_ptr());
                    }
                    post(e)?;
                }
            }
            // the app takes the key before the next check asks it about the focus
            std::thread::sleep(Duration::from_millis(15));
        }
        go(text.chars().count())
    }
    fn keys(&self, combo: &Combo, _: &AtomicBool) -> Result<(), String> {
        Self::can_act()?;
        let (code, flags) =
            mac_key(combo).ok_or_else(|| format!("A Mac has no key {}.", combo.said()))?;
        for down in [true, false] {
            unsafe {
                let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                if !e.is_null() {
                    CGEventSetFlags(e, flags);
                }
                post(e)?;
            }
        }
        Ok(())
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
        let b = Self::bounds();
        let rect = |[x, y, w, h]: [i64; 4]| json!({"x": x, "y": y, "width": w, "height": h});
        if what == "get_outputs" {
            let all = [0, 0, b.size.width as i64, b.size.height as i64];
            return Ok(json!([{"active": true, "rect": rect(all)}]));
        }
        // the shape the tools read: sway's tree, one node per window
        let ws = Self::listed();
        let front = Self::focused_id(&ws);
        let nodes: Vec<Value> = ws
            .iter()
            .map(|w| {
                json!({"id": w.id, "pid": w.pid, "type": "con", "focused": Some(w.id) == front,
                    "app_id": w.app, "name": w.title, "rect": rect(w.rect)})
            })
            .collect();
        Ok(json!({"nodes": nodes}))
    }
    fn controls(&self, _: i64, _: [i64; 4]) -> Vec<Element> {
        // shortcut: no numbered controls on a Mac yet; cells still aim. Walk AXChildren when wanted
        vec![]
    }
    fn field(&self, pid: i64) -> Option<Field> {
        let app = Cf::new(unsafe { AXUIElementCreateApplication(pid as i32) })?;
        let el = attr(app.0, "AXFocusedUIElement")?;
        let role = role_of(el.0)?;
        Some(Field {
            role,
            ask: Box::new(move || -> Option<FieldNow> {
                // the whole holders, not their pointers: they release what they hold
                let (app, el) = (&app, &el);
                let now = attr(app.0, "AXFocusedUIElement")?;
                let focused = unsafe { CFEqual(now.0, el.0) };
                let n = attr(el.0, "AXNumberOfCharacters").and_then(|n| number_of(n.0));
                let caret = attr(el.0, "AXSelectedTextRange").and_then(|v| {
                    let mut r = CFRange::default();
                    unsafe { AXValueGetValue(v.0, RANGE, (&mut r as *mut CFRange).cast()) }
                        .then_some(r.location)
                });
                let typed = n.zip(caret).map(|(n, at)| (n as i32, at as i32));
                Some((focused, typed))
            }),
        })
    }
    fn clear_clipboard(&self, _: &str, _: &AtomicBool) -> Result<(), String> {
        // the person's clipboard is theirs: the tools never empty it on a real screen
        Ok(())
    }
}
