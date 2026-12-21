//! The unknowns under the tools: page breaks from pdftotext, and on a private
//! desk the virtual pointer, the virtual keyboard and AT-SPI. The desk tests
//! are ignored: only tools/check-desk.sh runs them, inside its own headless sway.
#![cfg(target_os = "linux")]
use std::process::Command;
use wilco_core::platform::process::HeldStart;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_pointer::ButtonState, wl_registry};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

const DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/docs");

#[test]
fn pdftotext_keeps_page_breaks() {
    let out = Command::new("pdftotext")
        .args(["-layout", "-f", "1", "-l", "20"])
        .arg(format!("{DOCS}/three-pages.pdf"))
        .arg("-")
        .output_held()
        .expect("pdftotext (poppler) is installed");
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.matches('\u{c}').count(), 3, "{text:?}");
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert!(pages[1].contains("terminate"), "{pages:?}");
    assert!(!pages[0].contains("terminate") && !pages[2].contains("terminate"));
}

/// Stops at once unless this runs on the check's private desk.
fn private_desk() {
    assert!(
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none(),
        "the real desktop leaked in: run this through tools/check-desk.sh"
    );
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    assert!(
        !dir.is_empty() && !dir.starts_with("/run/user/"),
        "XDG_RUNTIME_DIR is the real one: run this through tools/check-desk.sh"
    );
    // a path, absolute or not, could name a socket outside this desk's runtime folder
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    assert!(
        !display.is_empty() && !display.contains('/'),
        "WAYLAND_DISPLAY {display:?} is not this desk's own socket: run this through tools/check-desk.sh"
    );
}

struct Desk;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Desk {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Desk: ZwlrVirtualPointerManagerV1);
delegate_noop!(Desk: ignore ZwlrVirtualPointerV1);

#[test]
#[ignore]
fn desk_offers_pointer_and_keyboard() {
    private_desk();
    let conn = Connection::connect_to_env().unwrap();
    let (globals, _q) = registry_queue_init::<Desk>(&conn).unwrap();
    let names: Vec<String> = globals
        .contents()
        .clone_list()
        .into_iter()
        .map(|g| g.interface)
        .collect();
    for want in [
        "zwlr_virtual_pointer_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
    ] {
        assert!(names.iter().any(|n| n == want), "{want} not in {names:?}");
    }
}

/// Only sends the click: tools/check-desk.sh proves it landed, by the test app printing "clicked".
#[test]
#[ignore]
fn pointer_click_lands() {
    private_desk();
    let target = std::env::var("WILCO_DESK_TARGET").expect("WILCO_DESK_TARGET=x,y");
    let (x, y) = target.split_once(',').unwrap();
    let (x, y): (u32, u32) = (x.parse().unwrap(), y.parse().unwrap());
    let conn = Connection::connect_to_env().unwrap();
    let (globals, mut q) = registry_queue_init::<Desk>(&conn).unwrap();
    let qh = q.handle();
    let manager: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ()).unwrap();
    let pointer = manager.create_virtual_pointer(None, &qh, ());
    q.roundtrip(&mut Desk).unwrap();
    let pause = || std::thread::sleep(std::time::Duration::from_millis(100));
    // extents are the whole desk: one 1280x800 output at 0,0
    pointer.motion_absolute(10, x, y, 1280, 800);
    pointer.frame();
    q.roundtrip(&mut Desk).unwrap();
    pause();
    const BTN_LEFT: u32 = 0x110;
    pointer.button(120, BTN_LEFT, ButtonState::Pressed);
    pointer.frame();
    q.roundtrip(&mut Desk).unwrap();
    pause();
    pointer.button(230, BTN_LEFT, ButtonState::Released);
    pointer.frame();
    q.roundtrip(&mut Desk).unwrap();
    pause();
    pointer.destroy();
    q.roundtrip(&mut Desk).unwrap();
}

#[test]
#[ignore]
fn focused_password_field_is_seen() {
    use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
    use atspi::State;
    private_desk();
    // every object seen as "role [states]", so a miss shows what was there
    let (role, seen) = atspi::zbus::block_on(async {
        let a11y = atspi::AccessibilityConnection::new().await.unwrap();
        let conn = a11y.connection();
        let root = a11y.root_accessible_on_registry().await.unwrap();
        let mut todo: Vec<AccessibleProxy> = vec![root];
        let mut seen = Vec::new();
        while let Some(node) = todo.pop() {
            assert!(seen.len() < 5000, "the tree never ended");
            let role = node.get_role_name().await.unwrap_or_default();
            let state = node.get_state().await.unwrap_or_default();
            seen.push(format!("{role} {state:?}"));
            if state.contains(State::Focused) {
                return (Some(role), seen);
            }
            for child in node.get_children().await.unwrap_or_default() {
                if let Ok(p) = child.into_accessible_proxy(conn).await {
                    todo.push(p);
                }
            }
        }
        (None, seen)
    });
    assert_eq!(role.as_deref(), Some("password text"), "seen: {seen:#?}");
}

/// Keyboards the desk has, by `swaymsg -t get_inputs`.
fn keyboards(swaysock: &std::path::Path) -> usize {
    let out = Command::new("swaymsg")
        .arg("-s")
        .arg(swaysock)
        .args(["-r", "-t", "get_inputs"])
        .output_held()
        .unwrap();
    let inputs: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    inputs
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "keyboard")
        .count()
}

#[test]
#[ignore]
fn look_works_on_the_desk() {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use wilco_core::computer::{look, look_closer, windows, Desk};
    private_desk();
    let png = |b: &[u8]| image::load_from_memory(b).unwrap();
    let no = AtomicBool::new(false);
    let rt = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap());
    let display = rt.join(std::env::var("WAYLAND_DISPLAY").unwrap());
    let swaysock = PathBuf::from(std::env::var("SWAYSOCK").unwrap());
    // the sway named in SWAYSOCK counts as the person's own desktop and is refused;
    // here it stands in for a desk once it is no longer named
    assert!(Desk::attach(display.clone(), swaysock.clone()).is_err());
    std::env::remove_var("SWAYSOCK");

    // the check's headless sway, with the test app on it
    let before = keyboards(&swaysock);
    let desk = Desk::attach(display, swaysock.clone()).unwrap();
    assert_eq!(desk.size, (1280, 800));
    assert_eq!(
        keyboards(&swaysock),
        before + 1,
        "the desk keeps one virtual keyboard"
    );
    let (shot, summary) = look(&desk, &no).unwrap();
    assert_eq!((png(&shot).width(), png(&shot).height()), (1280, 800));
    let ws = windows(&desk, &no).unwrap();
    let titles: Vec<&str> = ws.iter().map(|w| w.title.as_str()).collect();
    assert!(
        titles.contains(&"Fields") && titles.contains(&"Send"),
        "{ws:?}"
    );
    match ws.iter().find(|w| w.focused) {
        Some(w) => assert!(summary.ends_with(&w.title), "{summary}"),
        None => assert_eq!(summary, "looked at the screen"),
    }
    let closer = png(&look_closer(&desk, "F4", &no).unwrap());
    assert_eq!(closer.width().max(closer.height()), 800, "enlarged");
    assert!(look_closer(&desk, "Q1", &no).is_err());
    desk.stop();
    assert_eq!(
        keyboards(&swaysock),
        before,
        "the keyboard goes with the desk"
    );

    // the private desk: a nested sway with its own runtime folder
    let desk = Desk::start(&rt.join("wilco/desk")).unwrap();
    assert!(desk.display.starts_with(rt.join("wilco/desk")));
    // its size is the window the outer desk gives it (tiled here beside the test app)
    let (shot, summary) = look(&desk, &no).unwrap();
    assert_eq!((png(&shot).width(), png(&shot).height()), desk.size);
    assert_eq!(summary, "looked at the screen");
    assert!(windows(&desk, &no).unwrap().is_empty());
    let socket = desk.display.clone();
    desk.stop();
    assert!(
        std::os::unix::net::UnixStream::connect(&socket).is_err(),
        "the desk is gone"
    );
}

/// The check's headless sway as a desk (its SWAYSOCK no longer named, as in
/// `look_works_on_the_desk`), and its acting tools by name.
fn desk_tools() -> (
    std::sync::Arc<wilco_core::computer::Desk>,
    Vec<Box<dyn wilco_core::work::Tool>>,
) {
    use std::path::PathBuf;
    private_desk();
    let rt = PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap());
    let display = rt.join(std::env::var("WAYLAND_DISPLAY").unwrap());
    let swaysock = PathBuf::from(std::env::var("SWAYSOCK").unwrap());
    std::env::remove_var("SWAYSOCK");
    let desk = std::sync::Arc::new(wilco_core::computer::Desk::attach(display, swaysock).unwrap());
    let tools = wilco_core::computer::tools(desk.clone(), Default::default());
    (desk, tools)
}

fn tool<'a>(
    tools: &'a [Box<dyn wilco_core::work::Tool>],
    name: &str,
) -> &'a dyn wilco_core::work::Tool {
    tools.iter().find(|t| t.name() == name).unwrap().as_ref()
}

/// A cell whose middle is well inside the window titled `title`, on the desk now.
fn cell_in(desk: &wilco_core::computer::Desk, title: &str) -> String {
    use wilco_core::computer::{centre, COLS, ROWS};
    let out = Command::new("swaymsg")
        .arg("-s")
        .arg(&desk.swaysock)
        .args(["-r", "-t", "get_tree"])
        .output_held()
        .unwrap();
    let tree: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut todo = vec![&tree];
    let rect = loop {
        let n = todo.pop().expect("no such window");
        if n["name"] == title && n["pid"].is_i64() {
            break &n["rect"];
        }
        todo.extend(n["nodes"].as_array().unwrap().iter());
    };
    let r = |k: &str| rect[k].as_u64().unwrap() as u32;
    let size = desk
        .screen(&std::sync::atomic::AtomicBool::new(false))
        .unwrap();
    for c in 0..COLS {
        for row in 0..ROWS {
            let (x, y) = centre((c, row), size);
            if x > r("x") + 20
                && x + 20 < r("x") + r("width")
                && y > r("y") + 20
                && y + 20 < r("y") + r("height")
            {
                return format!("{}{}", char::from(b'A' + c as u8), row + 1);
            }
        }
    }
    panic!("no cell inside {title}: {rect}")
}

fn window_id(desk: &wilco_core::computer::Desk, title: &str) -> i64 {
    let no = std::sync::atomic::AtomicBool::new(false);
    let ws = wilco_core::computer::windows(desk, &no).unwrap();
    ws.iter().find(|w| w.title == title).unwrap().id
}

/// Only clicks: tools/check-desk.sh proves it landed, by the test app printing "clicked" again.
#[test]
#[ignore]
fn click_lands() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    let click = tool(&tools, "click");
    let args = json!({"cell": cell_in(&desk, "Send")});
    // never a click without a look first
    assert!(click
        .asks(&args, &wilco_core::work::Asked { approved: &[] })
        .is_none());
    assert!(click
        .run(&args, &no)
        .err()
        .unwrap()
        .starts_with("Look at the screen first"));
    tool(&tools, "look").run(&json!({}), &no).unwrap();
    let a = click
        .asks(&args, &wilco_core::work::Asked { approved: &[] })
        .expect("a click asks");
    assert!(
        a.what
            .starts_with(&format!("Click {}", args["cell"].as_str().unwrap())),
        "{}",
        a.what
    );
    assert!(a.picture.is_some(), "the approval shows the place");
    click.run(&args, &no).unwrap();
}

#[test]
#[ignore]
fn stop_mid_job_acts_no_more() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    tool(&tools, "look").run(&json!({}), &no).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(true);
    let send = json!({"cell": cell_in(&desk, "Send")});
    assert_eq!(
        tool(&tools, "click").run(&send, &stop).err().as_deref(),
        Some("Stopped")
    );
    assert_eq!(
        tool(&tools, "scroll")
            .run(&json!({"cell": send["cell"], "direction": "down"}), &stop)
            .err()
            .as_deref(),
        Some("Stopped")
    );
    assert_eq!(
        tool(&tools, "keys")
            .run(&json!({"keys": "Return"}), &stop)
            .err()
            .as_deref(),
        Some("Stopped")
    );
    let fid = window_id(&desk, "Notes");
    assert_eq!(
        tool(&tools, "focus")
            .run(&json!({"window": fid}), &stop)
            .err()
            .as_deref(),
        Some("Stopped")
    );
}

/// Focuses the window titled `title` through the focus tool, with its approval.
fn bring(
    desk: &wilco_core::computer::Desk,
    tools: &[Box<dyn wilco_core::work::Tool>],
    title: &str,
) {
    use serde_json::json;
    let id = json!({"window": window_id(desk, title)});
    assert_eq!(
        tool(tools, "focus")
            .asks(&id, &wilco_core::work::Asked { approved: &[] })
            .unwrap()
            .what,
        format!("Switch to {title}")
    );
    tool(tools, "focus")
        .run(&id, &std::sync::atomic::AtomicBool::new(false))
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
}

/// Looks at the Send window, finds its button among the numbered controls and clicks it by
/// number: tools/check-desk.sh proves it landed, by the test app printing "clicked" again.
#[test]
#[ignore]
fn a_numbered_control_is_clicked() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Fields");
    let text = tool(&tools, "look").run(&json!({}), &no).unwrap().text;
    assert!(text.contains(" password field ("), "{text}");
    bring(&desk, &tools, "Send");
    let text = tool(&tools, "look").run(&json!({}), &no).unwrap().text;
    let controls = text.split("Controls: ").nth(1).expect("numbered controls");
    let n = controls
        .split(", ")
        .find(|c| c.contains("button \"Send\""))
        .and_then(|c| c.split(' ').next())
        .unwrap_or_else(|| panic!("no Send button in {controls}"))
        .to_string();
    let click = tool(&tools, "click");
    assert_eq!(
        click.run(&json!({"cell": "31"}), &no).err().as_deref(),
        Some("There is no control 31 in the last look. Look again.")
    );
    assert!(click
        .asks(
            &json!({"cell": "31"}),
            &wilco_core::work::Asked { approved: &[] }
        )
        .is_none());
    // refused the same way each time, so the loop's repeat guard stops a model stuck on it
    for _ in 0..2 {
        assert_eq!(
            click.why_not(&json!({"cell": "31"})),
            "There is no control 31 in the last look. Look again."
        );
    }
    let args = json!({"cell": n});
    let a = click
        .asks(&args, &wilco_core::work::Asked { approved: &[] })
        .expect("a click by number asks");
    assert_eq!(a.what, format!("Click control {n} in Send"));
    assert!(a.picture.is_some(), "the approval shows the control");
    click.run(&args, &no).unwrap();
}

#[test]
#[ignore]
fn typing_works() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Notes");
    assert_eq!(
        wilco_core::computer::focused_role(&desk).as_deref(),
        Some("text")
    );
    let typing = tool(&tools, "type");
    let text = json!({"text": "linia"});
    let a = typing
        .asks(&text, &wilco_core::work::Asked { approved: &[] })
        .expect("typing asks");
    assert_eq!(
        (a.what.as_str(), a.typed.as_deref(), a.note.as_deref()),
        ("Type in Notes", Some("linia"), None)
    );
    typing.run(&text, &no).unwrap();
    // Return and Tab are keys, never text
    let tab = json!({"text": "linia\thunter2"});
    assert!(typing
        .asks(&tab, &wilco_core::work::Asked { approved: &[] })
        .is_none());
    assert!(
        typing.why_not(&tab).starts_with("Type plain text only"),
        "{}",
        typing.why_not(&tab)
    );
    assert!(typing.run(&tab, &no).is_err());
    // AltGr and a letter is text too
    assert!(tool(&tools, "keys")
        .asks(
            &json!({"keys": "altgr+q"}),
            &wilco_core::work::Asked { approved: &[] }
        )
        .is_none());
}

/// Stop while typing: tools/check-desk.sh proves only part of the text arrived.
#[test]
#[ignore]
fn stop_mid_typing_types_no_more() {
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (desk, tools) = desk_tools();
    bring(&desk, &tools, "Notes");
    let typing = tool(&tools, "type");
    let text = json!({"text": "0123456789".repeat(9)});
    typing
        .asks(&text, &wilco_core::work::Asked { approved: &[] })
        .expect("typing asks");
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let raise = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        raise.store(true, Ordering::SeqCst);
    });
    let t = std::time::Instant::now();
    assert_eq!(typing.run(&text, &stop).err().as_deref(), Some("Stopped"));
    assert!(
        t.elapsed() < std::time::Duration::from_millis(1000),
        "{:?}",
        t.elapsed()
    );
}

#[test]
#[ignore]
fn password_field_is_refused() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Secret");
    assert_eq!(
        wilco_core::computer::focused_role(&desk).as_deref(),
        Some("password text")
    );
    let refused = "Wilco does not type into password fields.";
    let typing = tool(&tools, "type");
    let secret = json!({"text": "hunter2"});
    assert!(
        typing
            .asks(&secret, &wilco_core::work::Asked { approved: &[] })
            .is_none(),
        "never asked: refused"
    );
    assert_eq!(typing.why_not(&secret), refused);
    assert!(typing.run(&secret, &no).is_err());
    // no key either, and no paste
    let keys = tool(&tools, "keys");
    for k in ["Return", "ctrl+v", "shift+Insert"] {
        let k = json!({"keys": k});
        assert!(
            keys.asks(&k, &wilco_core::work::Asked { approved: &[] })
                .is_none(),
            "{k}"
        );
        assert_eq!(keys.why_not(&k), refused);
        assert!(keys.run(&k, &no).is_err());
    }
    // a middle click pastes into the field under the pointer: never made, anywhere
    tool(&tools, "look").run(&json!({}), &no).unwrap();
    for title in ["Secret", "Notes"] {
        let middle = json!({"cell": cell_in(&desk, title), "button": "middle"});
        let click = tool(&tools, "click");
        assert!(
            click
                .asks(&middle, &wilco_core::work::Asked { approved: &[] })
                .is_none(),
            "{title}"
        );
        assert_eq!(
            click.why_not(&middle),
            "Wilco does not middle-click: it pastes into the field under the pointer."
        );
        assert!(click.run(&middle, &no).is_err());
    }
}

/// The app hands the focus to its password field mid-text: typing stops there.
#[test]
#[ignore]
fn typing_stops_where_the_focus_moves() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Form");
    let typing = tool(&tools, "type");
    let text = json!({"text": "hellohunter2"});
    typing
        .asks(&text, &wilco_core::work::Asked { approved: &[] })
        .expect("typing asks: a text field");
    let e = typing.run(&text, &no).err().unwrap();
    assert!(
        e.starts_with("Stopped typing after 5 of 12 characters"),
        "{e}"
    );
}

/// A field that takes three characters: the fourth never shows up, so typing stops there.
#[test]
#[ignore]
fn typing_stops_when_a_character_does_not_arrive() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Short");
    let typing = tool(&tools, "type");
    let text = json!({"text": "abcdef"});
    typing
        .asks(&text, &wilco_core::work::Asked { approved: &[] })
        .expect("typing asks: a text field");
    let e = typing.run(&text, &no).err().unwrap();
    assert!(
        e.starts_with("Stopped typing: character 4 of 6 did not show up in the field."),
        "{e}"
    );
}

/// Something copied, then Paste from the right-click menu: every click empties the
/// clipboard first, so tools/check-desk.sh sees nothing pasted.
#[test]
#[ignore]
fn menu_paste_after_a_click_pastes_nothing() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Paste");
    let typing = tool(&tools, "type");
    let text = json!({"text": "abc"});
    typing
        .asks(&text, &wilco_core::work::Asked { approved: &[] })
        .expect("typing asks");
    typing.run(&text, &no).unwrap();
    // copied by another app, on this desk
    for primary in [false, true] {
        let mut copy = Command::new("wl-copy");
        if primary {
            copy.arg("--primary");
        }
        assert!(copy.arg("xyz").status_held().unwrap().success());
    }
    let pasted = Command::new("wl-paste").arg("-n").output_held().unwrap();
    assert_eq!(pasted.stdout, b"xyz", "the clipboard holds the copy");
    tool(&tools, "look").run(&json!({}), &no).unwrap();
    let right = json!({"cell": cell_in(&desk, "Paste"), "button": "right"});
    let click = tool(&tools, "click");
    click
        .asks(&right, &wilco_core::work::Asked { approved: &[] })
        .expect("a right click asks");
    click.run(&right, &no).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    // the menu's Paste, chosen through AT-SPI, past every check of Wilco's own
    let did = atspi::zbus::block_on(async {
        use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
        use atspi::proxy::proxy_ext::ProxyExt;
        let a11y = atspi::AccessibilityConnection::new().await.unwrap();
        let conn = a11y.connection();
        let root = a11y.root_accessible_on_registry().await.unwrap();
        let mut todo: Vec<AccessibleProxy> = vec![root];
        for _ in 0..5000 {
            let node = todo.pop().expect("no Paste in the menu");
            if node.get_role_name().await.unwrap_or_default() == "menu item"
                && node.name().await.unwrap_or_default() == "Paste"
            {
                let action = node.proxies().await.unwrap().action().await.unwrap();
                return action.do_action(0).await.unwrap_or(false);
            }
            for child in node.get_children().await.unwrap_or_default() {
                if let Ok(p) = child.into_accessible_proxy(conn).await {
                    todo.push(p);
                }
            }
        }
        panic!("the tree never ended")
    });
    eprintln!("Paste chosen: {did}");
}

/// shift+F10 opens a menu whose Paste the keys could then pick, where AT-SPI cannot tell
/// the field: every key empties the clipboard first, but a paste key keeps what it pastes.
#[test]
#[ignore]
fn keys_empty_the_clipboard_first() {
    use serde_json::json;
    let (desk, tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    bring(&desk, &tools, "Notes");
    let clip = || {
        let out = Command::new("wl-paste").arg("-n").output_held().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let copy = || {
        assert!(Command::new("wl-copy")
            .arg("xyz")
            .status_held()
            .unwrap()
            .success())
    };
    let keys = tool(&tools, "keys");
    copy();
    assert_eq!(clip(), "xyz");
    let end = json!({"keys": "End"});
    keys.asks(&end, &wilco_core::work::Asked { approved: &[] })
        .expect("keys ask");
    keys.run(&end, &no).unwrap();
    assert_eq!(clip(), "", "emptied before the key");
    copy();
    let paste = json!({"keys": "ctrl+v"});
    keys.asks(&paste, &wilco_core::work::Asked { approved: &[] })
        .expect("a paste into a text field asks");
    keys.run(&paste, &no).unwrap();
    assert_eq!(clip(), "xyz", "a paste key keeps what it pastes");
}

/// Open an app: an installed app's desktop entry, split without a shell, starts on the desk
/// (with the desk's environment) and its window is among the desk's windows.
#[test]
#[ignore]
fn an_app_opened_from_its_entry_shows_on_the_desk() {
    let (desk, _tools) = desk_tools();
    let no = std::sync::atomic::AtomicBool::new(false);
    let d = tempfile::tempdir().unwrap();
    let apps = d.path().join("applications");
    std::fs::create_dir(&apps).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/desk-test-app.py");
    std::fs::write(
        apps.join("linia-one.desktop"),
        format!("[Desktop Entry]\nType=Application\nName=Linia One\nExec=python3 -I {script} --one \"Opened by Wilco\" %U\n"),
    )
    .unwrap();
    let found = wilco_core::apps::installed_in(&[apps], &[]);
    assert_eq!(found.len(), 1);
    desk.open(&found[0].argv).unwrap();
    let shown = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        wilco_core::computer::windows(&desk, &no)
            .unwrap()
            .iter()
            .any(|w| w.title == "Opened by Wilco")
    });
    let _ = Command::new("swaymsg")
        .arg("-s")
        .arg(&desk.swaysock)
        .arg("[title=\"Opened by Wilco\"] kill")
        .status_held();
    assert!(shown, "the opened app's window is on the desk");
    assert!(desk.open(&[]).is_err());
    assert!(desk.open(&["/no/such/linia-app".into()]).is_err());
}
