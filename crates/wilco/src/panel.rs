//! The panel under the bar: a Wayland layer surface that holds Tauri's web view. Where there is no
//! layer shell (GNOME, X11) it is an always-on-top window at the top right of the pointer's
//! screen instead (`Shell::Window`).
//! Three rules learned in spikes/layer-shell:
//! 1. Tauri's window is realized before setup runs and cannot become a layer,
//!    so its contents move into a fresh GTK window that is a layer from the start.
//! 2. Hyprland moves keyboard focus with the pointer, so the panel covers the
//!    output, holds the keyboard, and the page closes it on Esc or a click
//!    outside the card.
//! 3. GTK is touched only on the main thread.
use gtk::prelude::*;
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use wilco_core::platform::process::HeldStart;
use wilco_core::shell::Shell;

thread_local! {
    static PANEL: RefCell<Option<gtk::Window>> = const { RefCell::new(None) };
    static PAGE: RefCell<Option<tauri::WebviewWindow>> = const { RefCell::new(None) };
}

/// The panel window's size when it is a window, in logical pixels.
pub const WINDOW_SIZE: (f64, f64) = (432.0, 640.0);

static WINDOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn set_shell(shell: Shell) {
    WINDOWED.store(shell == Shell::Window, std::sync::atomic::Ordering::SeqCst);
}

fn windowed() -> bool {
    WINDOWED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Where a window of `size` goes: the top right of `area` (x, y, width, height), `margin` in from
/// the edges, its left edge kept on the screen when the screen is narrower. Physical pixels.
fn corner(area: (i32, i32, u32, u32), size: (u32, u32), margin: u32) -> (i32, i32) {
    let (ax, ay, aw, _) = area;
    let right = ax + aw as i32 - size.0 as i32 - margin as i32;
    (right.max(ax), ay + margin as i32)
}

pub fn install(tw: &tauri::WebviewWindow, shell: Shell) -> tauri::Result<()> {
    set_shell(shell);
    PAGE.with(|p| *p.borrow_mut() = Some(tw.clone()));
    if shell == Shell::Window {
        return install_window(tw);
    }
    let vbox = tw.default_vbox()?;
    tw.gtk_window()?.remove(&vbox);
    let gw = gtk::Window::new(gtk::WindowType::Toplevel);
    if let Some(v) = GtkWindowExt::screen(&gw).and_then(|s| s.rgba_visual()) {
        gw.set_visual(Some(&v));
    }
    gw.set_app_paintable(true);
    gw.init_layer_shell();
    gw.set_namespace("wilco");
    gw.set_layer(Layer::Overlay);
    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        gw.set_anchor(e, true);
    }
    gw.set_exclusive_zone(-1);
    gw.set_keyboard_mode(KeyboardMode::Exclusive);
    gw.add(&vbox);
    PANEL.with(|p| *p.borrow_mut() = Some(gw));
    Ok(())
}

/// Tauri's own window, undecorated and on top, closing itself when the person goes elsewhere.
fn install_window(tw: &tauri::WebviewWindow) -> tauri::Result<()> {
    tw.set_decorations(false)?;
    tw.set_always_on_top(true)?;
    tw.set_skip_taskbar(true)?;
    tw.set_resizable(false)?;
    tw.set_size(tauri::LogicalSize::new(WINDOW_SIZE.0, WINDOW_SIZE.1))?;
    let gw = tw.gtk_window()?;
    gw.connect_focus_out_event(|_, _| {
        // stepping aside hides the panel, which loses focus: that is not leaving
        let aside_then = ASIDE.load(std::sync::atomic::Ordering::SeqCst);
        // a moment later: focus moving to one of Wilco's own windows (a file chooser the panel
        // opened) is not leaving
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            let ours = gtk::Window::list_toplevels().iter().any(|w| {
                w.downcast_ref::<gtk::Window>()
                    .is_some_and(|w| w.is_active())
            });
            let (open, aside) = (
                OPEN.load(std::sync::atomic::Ordering::SeqCst),
                aside_then || ASIDE.load(std::sync::atomic::Ordering::SeqCst),
            );
            if closes_on_focus_out(ours, open, aside) {
                set_open(false);
            }
        });
        gtk::glib::Propagation::Proceed
    });
    PANEL.with(|p| *p.borrow_mut() = Some(gw.upcast::<gtk::Window>()));
    Ok(())
}

/// Focus left the window: it closes only when the person went elsewhere, not to one of Wilco's
/// own windows, and not because the panel stepped aside for a look or an action.
fn closes_on_focus_out(ours: bool, open: bool, aside: bool) -> bool {
    open && !ours && !aside
}

/// Moves the window to the top right of the screen the pointer is on.
/// Shows the window and asks for the keyboard. On X a bare `present()` carries no time, and some
/// window managers (GNOME's among them) then leave the panel without focus, so it never sees the
/// click-away that closes it: the X server's own time is sent.
fn present(w: &gtk::Window) {
    use gtk::glib::Cast;
    let time = w
        .window()
        .and_then(|g| g.downcast::<gdkx11::X11Window>().ok())
        .map(|x| gdkx11::functions::x11_get_server_time(&x));
    match time {
        Some(t) => w.present_with_time(t),
        None => w.present(),
    }
}

fn place_window(w: &gtk::Window) {
    PAGE.with(|p| {
        let Some(page) = p.borrow().clone() else {
            return;
        };
        let Ok(c) = page.cursor_position() else {
            return;
        };
        let Ok(Some(m)) = page.monitor_from_point(c.x, c.y) else {
            return;
        };
        let (a, scale) = (m.work_area(), m.scale_factor());
        let size = (
            (WINDOW_SIZE.0 * scale).round() as u32,
            (WINDOW_SIZE.1 * scale).round() as u32,
        );
        let at = corner(
            (a.position.x, a.position.y, a.size.width, a.size.height),
            size,
            (8.0 * scale).round() as u32,
        );
        if std::env::var_os("WILCO_SELFTEST").is_some() {
            eprintln!(
                "selftest: panel asked for {} {} size {} {}",
                at.0, at.1, size.0, size.1
            );
        }
        let _ = page.set_position(tauri::PhysicalPosition::new(at.0, at.1));
        // GTK thinks it is there already and sends nothing once the window is up: ask X itself
        if let (true, Some(g)) = (w.is_visible(), w.window()) {
            g.move_(
                (f64::from(at.0) / scale) as i32,
                (f64::from(at.1) / scale) as i32,
            );
        }
    });
}

/// The panel is open, for threads that cannot touch GTK.
pub static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The panel is aside for a look or an action on the person's own screen: opening it then only
/// marks it open, and it shows when the action is done. Keys and clicks would reach it.
static ASIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_open(open: bool) {
    OPEN.store(open, std::sync::atomic::Ordering::SeqCst);
    if open && ASIDE.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    if !open {
        // every way the panel goes (Esc, the bar, the tray, the full app) says no to a waiting step
        PAGE.with(|p| {
            if let Some(page) = p.borrow().as_ref() {
                use tauri::Manager;
                let shared = page.state::<crate::app::Shared>();
                crate::working::say_no(&shared.working);
                crate::browse::say_no(&shared);
            }
        });
    }
    wilco_core::status::board().poke();
    PANEL.with(|p| {
        if let Some(w) = p.borrow().as_ref() {
            if open {
                if windowed() {
                    place_window(w);
                }
                w.show_all();
                present(w);
                if windowed() {
                    // some window managers centre a window as it appears: once more when it is up
                    place_window(w);
                }
            } else {
                w.hide();
                // the page cannot see a layer surface hide: it turns its microphone off on this
                PAGE.with(|p| {
                    if let Some(page) = p.borrow().as_ref() {
                        let _ = tauri::Emitter::emit(page, "panel-hidden", ());
                    }
                });
            }
        }
    });
}

/// The panel steps aside (`away`) for a look or an action on the person's own screen, so the
/// picture and the input reach their windows, and comes back after. Not a close: a step waiting
/// keeps waiting, and a panel the person closed meanwhile stays closed; one opened meanwhile
/// waits until it comes back. Returns once the desktop has taken the panel off the screen: a
/// roundtrip with it (it has unmapped the surface then), and its own fade-out time `fade` (see
/// `wilco_core::screen::fade_time`); an error when that is not known.
pub fn aside(app: &tauri::AppHandle, away: bool, fade: std::time::Duration) -> Result<(), String> {
    step_aside(away, fade, |f| {
        app.run_on_main_thread(f).map_err(|e| e.to_string())
    })
}

/// [`aside`], with `on_main` running a closure on GTK's thread.
fn step_aside(
    away: bool,
    fade: std::time::Duration,
    on_main: impl FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), String>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering::SeqCst;
    // here, not on GTK's thread: a back that never runs there must not keep the panel shut
    ASIDE.store(away, SeqCst);
    let (done, gone) = std::sync::mpsc::channel();
    let asked = on_main(Box::new(move || {
        let hidden = PANEL.with(|p| match p.borrow().as_ref() {
            Some(w) if away => {
                w.hide();
                // the desktop has the unmap once this returns
                WidgetExt::display(w).sync();
                !w.is_visible()
            }
            Some(w) => {
                if OPEN.load(SeqCst) {
                    w.show_all();
                    present(w);
                }
                true
            }
            None => true,
        });
        let _ = done.send(hidden);
    }));
    let hidden = asked.is_ok() && gone.recv_timeout(std::time::Duration::from_secs(2)) == Ok(true);
    if !away {
        return Ok(());
    }
    if !hidden {
        return Err(NOT_ASIDE.into());
    }
    // and a frame drawn without it
    std::thread::sleep(fade + std::time::Duration::from_millis(50));
    Ok(())
}

pub const NOT_ASIDE: &str =
    "Wilco's panel did not step aside, so Wilco did nothing: keys or clicks could reach it.";

/// A Talk out loud asked for and not yet taken by the panel's page.
pub static TALK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The page takes the request once, when it is ready (or told by `talk-now`).
#[tauri::command]
pub fn take_talk() -> bool {
    TALK.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Opens the panel and tells its page to listen: `wilco talk`, the menu's Talk out loud.
/// The request is kept until the page takes it, so a page not loaded yet still gets it.
pub fn talk() {
    TALK.store(true, std::sync::atomic::Ordering::SeqCst);
    set_open(true);
    PAGE.with(|p| {
        if let Some(page) = p.borrow().as_ref() {
            let _ = tauri::Emitter::emit(page, "talk-now", ());
        }
    });
}

/// A call is going on in the page, panel open or not: the bar shows it.
pub static CALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The page says who is on the call and whether it is muted (`who` None: no call). The bar
/// reads who and muted from `$XDG_RUNTIME_DIR/wilco.call`; `wilco.state` says `call`.
#[tauri::command]
pub fn call_state(who: Option<String>, muted: bool) {
    CALL.store(who.is_some(), std::sync::atomic::Ordering::SeqCst);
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

/// The wing's menu, `wilco call mute|unmute|hangup`: the page does it, open or not.
pub fn call(what: &'static str) {
    PAGE.with(|p| {
        if let Some(page) = p.borrow().as_ref() {
            let _ = tauri::Emitter::emit(page, "call", what);
        }
    });
}

/// Opens the panel and tells its page Sessions handed it something (see `take_pick_up`).
pub fn pick_up() {
    set_open(true);
    PAGE.with(|p| {
        if let Some(page) = p.borrow().as_ref() {
            let _ = tauri::Emitter::emit(page, "pick-up", ());
        }
    });
}

pub fn is_open() -> bool {
    PANEL.with(|p| p.borrow().as_ref().is_some_and(|w| w.is_visible()))
}

pub fn toggle() {
    set_open(!is_open());
}

/// Where the card goes, in the screen's own points: just under the bar, and
/// under the pointer when the panel was opened from the bar.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Place {
    /// The bar's height; 0 when unknown.
    pub bar: f64,
    /// The pointer's x on its screen, when it is on the bar.
    pub x: Option<f64>,
}

/// From `hyprctl -j cursorpos` and `hyprctl -j monitors`.
fn place_from(cursor: &str, monitors: &str) -> Place {
    let none = Place { bar: 0.0, x: None };
    let (Ok(c), Ok(serde_json::Value::Array(ms))) = (
        serde_json::from_str::<serde_json::Value>(cursor),
        serde_json::from_str::<serde_json::Value>(monitors),
    ) else {
        return none;
    };
    let (cx, cy) = (
        c["x"].as_f64().unwrap_or(0.0),
        c["y"].as_f64().unwrap_or(0.0),
    );
    let f = |m: &serde_json::Value, k: &str| m[k].as_f64().unwrap_or(0.0);
    let holds = |m: &&serde_json::Value| {
        let scale = f(m, "scale").max(0.1);
        cx >= f(m, "x")
            && cx < f(m, "x") + f(m, "width") / scale
            && cy >= f(m, "y")
            && cy < f(m, "y") + f(m, "height") / scale
    };
    let Some(m) = ms
        .iter()
        .find(holds)
        .or(ms.iter().find(|m| m["focused"] == true))
    else {
        return none;
    };
    let bar = m["reserved"][1].as_f64().unwrap_or(0.0);
    let on_bar = cy - f(m, "y") <= bar + 4.0;
    Place {
        bar,
        x: on_bar.then(|| cx - f(m, "x")),
    }
}

/// Asked by the page each time it opens. Best effort: other desktops get no place.
#[tauri::command]
pub fn panel_place() -> Place {
    if windowed() {
        // the card fills the window's top right
        return Place { bar: 0.0, x: None };
    }
    let run = |what: &str| {
        std::process::Command::new("hyprctl")
            .args(["-j", what])
            .output_held()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default()
    };
    place_from(&run("cursorpos"), &run("monitors"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_aside_is_not_leaving() {
        assert!(closes_on_focus_out(false, true, false));
        assert!(!closes_on_focus_out(false, true, true), "aside hid it");
        assert!(!closes_on_focus_out(true, true, false), "our own window");
        assert!(!closes_on_focus_out(false, false, false), "already closed");
    }

    #[test]
    fn the_panel_is_never_left_aside_when_the_main_thread_fails() {
        use std::sync::atomic::Ordering::SeqCst;
        let fails = |_: Box<dyn FnOnce() + Send>| Err("no main thread".to_string());
        let no_fade = std::time::Duration::ZERO;
        assert_eq!(step_aside(true, no_fade, fails), Err(NOT_ASIDE.into()));
        assert!(ASIDE.load(SeqCst), "opening waits while an action may run");
        assert_eq!(step_aside(false, no_fade, fails), Ok(()));
        assert!(!ASIDE.load(SeqCst), "the panel can open again");
    }

    #[test]
    fn the_window_opens_at_the_top_right_of_the_pointers_screen() {
        assert_eq!(corner((0, 0, 1920, 1080), (648, 960), 12), (1260, 12));
        // a second screen to the right, below a top bar of 32
        assert_eq!(corner((1920, 32, 2560, 1408), (432, 640), 8), (4040, 40));
        // a screen narrower than the window keeps its left edge on screen
        assert_eq!(corner((0, 0, 400, 800), (432, 640), 8), (0, 8));
    }

    #[test]
    fn in_window_mode_the_page_gets_no_place_to_follow() {
        set_shell(Shell::Window);
        assert_eq!(panel_place(), Place { bar: 0.0, x: None });
        set_shell(Shell::Layer);
    }

    #[test]
    fn a_talk_request_is_taken_once() {
        TALK.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(take_talk());
        assert!(!take_talk());
    }

    const MONITORS: &str = r#"[{"name":"eDP-1","x":0,"y":0,"width":1920,"height":1080,"scale":1.5,"reserved":[0,22,0,0],"focused":true}]"#;

    #[test]
    fn opens_under_the_bar_where_it_was_clicked() {
        let p = place_from(r#"{"x":1210,"y":10}"#, MONITORS);
        assert_eq!(
            p,
            Place {
                bar: 22.0,
                x: Some(1210.0)
            }
        );
    }

    #[test]
    fn opened_from_a_key_it_has_no_place_to_follow() {
        let p = place_from(r#"{"x":484,"y":265}"#, MONITORS);
        assert_eq!(p, Place { bar: 22.0, x: None });
    }

    #[test]
    fn a_second_screen_counts_from_its_own_corner() {
        let two = r#"[{"x":0,"y":0,"width":1920,"height":1080,"scale":1.5,"reserved":[0,22,0,0],"focused":false},
                      {"x":1280,"y":0,"width":2560,"height":1440,"scale":1.0,"reserved":[0,30,0,0],"focused":true}]"#;
        assert_eq!(
            place_from(r#"{"x":1500,"y":12}"#, two),
            Place {
                bar: 30.0,
                x: Some(220.0)
            }
        );
    }

    #[test]
    fn without_hyprland_the_page_keeps_its_own_guess() {
        assert_eq!(place_from("", ""), Place { bar: 0.0, x: None });
    }
}
