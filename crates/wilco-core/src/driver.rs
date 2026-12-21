//! The seam between Use this computer's tools and a screen: the private desk on Linux, and
//! later the person's own screen on macOS and Windows. The tools (see `computer`) ask, aim,
//! refuse and approve; a driver only sees and acts.

use crate::computer::{Button, Combo, Element, Seen, Window};
use image::RgbaImage;
use serde_json::Value;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Instant;

/// What a field shows now: whether it has the focus and shows, and its text's length and
/// caret, when it has text.
pub type FieldNow = (bool, Option<(i32, i32)>);

/// The focused field of an app, followed while this lives.
pub struct Field {
    /// Its accessibility role ("password text", "AXSecureTextField", "password", "text"...).
    pub role: String,
    /// Asks the field how it is now; `None` when it does not say.
    pub ask: Box<dyn Fn() -> Option<FieldNow> + Send>,
}

impl Field {
    /// The field now, or `None` when it does not say.
    pub fn now(&self) -> Option<FieldNow> {
        (self.ask)()
    }
}

/// Wilco's panel away (true) or back; an error when it is not known to be away.
pub type StepAside = dyn Fn(bool) -> Result<(), String> + Send + Sync;

/// Wilco's panel out of the way while it lives: its closure brings the panel back on drop.
pub struct Aside<'a>(pub Option<Box<dyn FnOnce() + Send + 'a>>);

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        if let Some(back) = self.0.take() {
            back();
        }
    }
}

/// A screen the tools look at and act on. Places and sizes are in the screen's own logical
/// units, as the last look measured them.
pub trait Driver: Send + Sync {
    /// The person's own screen, where every action asks (see `Tool::always_asks`).
    fn real(&self) -> bool;
    /// The screen's size now.
    fn size(&self, stop: &AtomicBool) -> Result<(u32, u32), String>;
    /// A picture of the screen, or of `(x, y, width, height)` of it.
    fn shot(
        &self,
        area: Option<(u32, u32, u32, u32)>,
        stop: &AtomicBool,
    ) -> Result<RgbaImage, String>;
    /// The windows on the screen: apps and titles only.
    fn windows(&self, stop: &AtomicBool) -> Result<Vec<Window>, String>;
    /// Gives window `id` the focus; it must still be open.
    fn focus(&self, id: i64, stop: &AtomicBool) -> Result<Window, String>;
    /// The role of the focused field in the window in front (see [`is_secret_role`]).
    fn focused_role(&self) -> Option<String>;
    /// Clicks at `at` on a screen of `size` (the size the aim was made for).
    fn click(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        button: Button,
        stop: &AtomicBool,
    ) -> Result<(), String>;
    /// Scrolls at `at` on a screen of `size`, down or up.
    fn scroll(
        &self,
        at: (u32, u32),
        size: (u32, u32),
        down: bool,
        stop: &AtomicBool,
    ) -> Result<(), String>;
    /// Types `text` one character at a time; `go(i)` is asked before character `i`, and once
    /// more after the last, and stops the typing with its error.
    fn type_text(
        &self,
        text: &str,
        go: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String>;
    /// Presses `combo` in the window in front.
    fn keys(&self, combo: &Combo, stop: &AtomicBool) -> Result<(), String>;
    /// Steps Wilco's panel aside until the guard drops; an error when it is not known to be
    /// away, and then nothing may act.
    fn aside(&self) -> Result<Aside<'_>, String>;
    /// The last look, for the next action's approval: in memory only, never kept.
    fn last(&self) -> &Mutex<Option<Seen>>;
    /// The screen's windows (`get_tree`) or screens (`get_outputs`), as sway's IPC gives
    /// them, asked until `until`.
    fn sway_json_until(
        &self,
        what: &str,
        stop: &AtomicBool,
        until: Instant,
    ) -> Result<Value, String>;
    /// The numbered controls of the app with process `pid`, whose content is at `window`.
    fn controls(&self, pid: i64, window: [i64; 4]) -> Vec<Element>;
    /// The focused field of the app with process `pid`.
    fn field(&self, pid: i64) -> Option<Field>;
    /// Empties the screen's clipboard; `doing` names what is not done if it cannot ("click").
    fn clear_clipboard(&self, doing: &str, stop: &AtomicBool) -> Result<(), String>;

    /// [`Driver::sway_json_until`] within `computer::SHOT`.
    fn sway_json(&self, what: &str, stop: &AtomicBool) -> Result<Value, String> {
        self.sway_json_until(what, stop, Instant::now() + crate::computer::SHOT)
    }
    /// No place is planned any more: the tray's picture loses its outline.
    fn unplan(&self) {
        if let Some(s) = self.last().lock().unwrap().as_mut() {
            s.planned = None;
        }
    }
}

/// A password field's role, as AT-SPI ("password text"), macOS ("AXSecureTextField") and
/// UI Automation's IsPassword ("password") name it.
pub fn is_secret_role(role: &str) -> bool {
    matches!(role, "password text" | "AXSecureTextField" | "password")
}
