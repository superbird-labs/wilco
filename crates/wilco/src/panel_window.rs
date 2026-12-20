//! The panel off Linux: Tauri's own "panel" window, shown and hidden, opened by the menu bar or
//! tray icon (under it on a Mac, in the taskbar's corner on Windows) or a global shortcut. Same
//! items as `panel.rs` (the layer-shell panel).
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::OnceLock;
use tauri::{Emitter, Manager};

static APP: OnceLock<tauri::AppHandle> = OnceLock::new();

fn window() -> Option<tauri::WebviewWindow> {
    APP.get()?.get_webview_window("panel")
}

pub fn install(tw: &tauri::WebviewWindow) -> tauri::Result<()> {
    let _ = APP.set(tw.app_handle().clone());
    // clicking anywhere else closes it, as on Linux; not while it is aside on purpose
    tw.on_window_event(|e| {
        if let tauri::WindowEvent::Focused(false) = e {
            if OPEN.load(SeqCst) && !ASIDE.load(SeqCst) {
                *BLURRED.lock().unwrap() = Some(std::time::Instant::now());
                set_open(false);
            }
        }
    });
    Ok(())
}

/// When the panel last closed because it lost focus: a click on the icon takes the focus first,
/// and that click must not open it again at once.
static BLURRED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// The icon was clicked: the panel opens by it (`icon` in physical pixels), or closes.
pub fn toggle_at(icon: tauri::Rect) {
    let just_closed = BLURRED
        .lock()
        .unwrap()
        .take()
        .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400));
    if just_closed {
        return;
    }
    if !is_open() {
        if let Some(w) = window() {
            let _ = put_by(&w, icon);
        }
    }
    toggle();
}

fn put_by(w: &tauri::WebviewWindow, icon: tauri::Rect) -> Option<()> {
    use crate::placement::{place, Rect};
    let scale = w.scale_factor().ok()?;
    let pos = icon.position.to_logical::<f64>(scale);
    let size = icon.size.to_logical::<f64>(scale);
    let icon = Rect {
        x: pos.x,
        y: pos.y,
        w: size.width,
        h: size.height,
    };
    let m = w.monitor_from_point(icon.x, icon.y).ok().flatten()?;
    let s = m.scale_factor();
    let area = m.work_area();
    let work = Rect {
        x: area.position.x as f64 / s,
        y: area.position.y as f64 / s,
        w: area.size.width as f64 / s,
        h: area.size.height as f64 / s,
    };
    let panel = w.outer_size().ok()?.to_logical::<f64>(s);
    let os = wilco_core::platform::Target::HERE.os;
    let (x, y) = place(os, icon, work, (panel.width, panel.height));
    w.set_position(tauri::LogicalPosition::new(x, y)).ok()
}

/// The ask and talk shortcuts now: the person's own, else the defaults.
pub fn keys() -> (Option<String>, Option<String>) {
    use crate::placement::{ASK_KEYS, TALK_KEYS};
    match wilco_core::config::load_or_create()
        .ok()
        .and_then(|c| c.shortcuts)
    {
        Some(k) => (k.ask, k.talk),
        None => (Some(ASK_KEYS.into()), Some(TALK_KEYS.into())),
    }
}

/// Binds the shortcuts again, from the settings file: ask opens or closes the panel, talk
/// starts talking out loud.
pub fn bind_keys(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
    let g = app.global_shortcut();
    g.unregister_all().map_err(|e| e.to_string())?;
    let (ask_keys, talk_keys) = keys();
    let taken = |k: &str, e: tauri_plugin_global_shortcut::Error| {
        format!("{k} could not be set ({e}). Another app may use it: try other keys.")
    };
    if let Some(k) = ask_keys.as_deref() {
        g.on_shortcut(k, |app, _, e| {
            if e.state == ShortcutState::Pressed {
                let _ = app.run_on_main_thread(toggle);
            }
        })
        .map_err(|e| taken(k, e))?;
    }
    if let Some(k) = talk_keys.as_deref() {
        g.on_shortcut(k, |app, _, e| {
            if e.state == ShortcutState::Pressed {
                let _ = app.run_on_main_thread(talk);
            }
        })
        .map_err(|e| taken(k, e))?;
    }
    Ok(())
}

/// The panel is open, for threads that do not hold the window.
pub static OPEN: AtomicBool = AtomicBool::new(false);

/// The panel is aside for a look or an action on the person's own screen: opening it then only
/// marks it open, and it shows when the action is done.
static ASIDE: AtomicBool = AtomicBool::new(false);

pub fn set_open(open: bool) {
    OPEN.store(open, SeqCst);
    if open && ASIDE.load(SeqCst) {
        return;
    }
    let Some(w) = window() else { return };
    if !open {
        // every way the panel goes says no to a waiting step
        crate::working::say_no(&w.state::<crate::app::Shared>().working);
    }
    wilco_core::status::board().poke();
    if open {
        let _ = w.show();
        let _ = w.set_focus();
    } else {
        let _ = w.hide();
        let _ = w.emit("panel-hidden", ());
    }
}

/// The panel steps aside (`away`) for a look or an action on the person's own screen, and comes
/// back after, as `panel.rs` does; `fade` is the desktop's own fade-out time.
// shortcut: nothing steps the panel aside off Linux until Your screen comes here (Tasks 16, 17)
#[allow(dead_code)]
pub fn aside(app: &tauri::AppHandle, away: bool, fade: std::time::Duration) -> Result<(), String> {
    ASIDE.store(away, SeqCst);
    let Some(w) = app.get_webview_window("panel") else {
        return Ok(());
    };
    if !away {
        if OPEN.load(SeqCst) {
            let _ = w.show();
            let _ = w.set_focus();
        }
        return Ok(());
    }
    w.hide().map_err(|_| NOT_ASIDE.to_string())?;
    if w.is_visible().unwrap_or(true) {
        return Err(NOT_ASIDE.into());
    }
    std::thread::sleep(fade + std::time::Duration::from_millis(50));
    Ok(())
}

#[allow(dead_code)]
pub const NOT_ASIDE: &str =
    "Wilco's panel did not step aside, so Wilco did nothing: keys or clicks could reach it.";

/// A Talk out loud asked for and not yet taken by the panel's page.
pub static TALK: AtomicBool = AtomicBool::new(false);

/// The page takes the request once, when it is ready (or told by `talk-now`).
#[tauri::command]
pub fn take_talk() -> bool {
    TALK.swap(false, SeqCst)
}

/// Opens the panel and tells its page to listen. The request is kept until the page takes it.
pub fn talk() {
    TALK.store(true, SeqCst);
    set_open(true);
    if let Some(w) = window() {
        let _ = w.emit("talk-now", ());
    }
}

/// A call is going on in the page, panel open or not.
pub static CALL: AtomicBool = AtomicBool::new(false);

/// The page says who is on the call and whether it is muted (`who` None: no call), kept in
/// `wilco.call` in the runtime folder as on Linux.
#[tauri::command]
pub fn call_state(who: Option<String>, muted: bool) {
    CALL.store(who.is_some(), SeqCst);
    let Some(p) = wilco_core::platform::fs::runtime_dir().map(|d| d.join("wilco.call")) else {
        return;
    };
    match who {
        Some(who) => wilco_core::status::write_whole(
            &p,
            &serde_json::json!({ "who": who, "muted": muted }).to_string(),
        ),
        None => {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// `wilco call mute|unmute|hangup`: the page does it, open or not.
pub fn call(what: &'static str) {
    if let Some(w) = window() {
        let _ = w.emit("call", what);
    }
}

/// Opens the panel and tells its page Sessions handed it something.
pub fn pick_up() {
    set_open(true);
    if let Some(w) = window() {
        let _ = w.emit("pick-up", ());
    }
}

pub fn is_open() -> bool {
    window().is_some_and(|w| w.is_visible().unwrap_or(false))
}

pub fn toggle() {
    set_open(!is_open());
}

/// Where the card goes, in the screen's own points.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Place {
    /// The bar's height; 0 when unknown.
    pub bar: f64,
    /// The pointer's x on its screen, when it is on the bar.
    pub x: Option<f64>,
}

/// Asked by the page each time it opens: no place yet, so the page keeps its own guess.
#[tauri::command]
pub fn panel_place() -> Place {
    Place { bar: 0.0, x: None }
}
