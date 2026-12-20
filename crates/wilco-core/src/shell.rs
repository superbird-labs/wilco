//! Whether the panel can be a layer surface (wlroots-style compositors) or must be a plain window
//! (GNOME, KDE without the protocol, X11).

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Layer,
    Window,
}

/// Layer surface only on a Wayland session GTK will really use, where the compositor lists the protocol.
pub fn choose(
    wayland_display: Option<&str>,
    gdk_backend: Option<&str>,
    globals: &[String],
) -> Shell {
    let wayland = wayland_display.is_some_and(|d| !d.is_empty())
        && !gdk_backend.is_some_and(|b| b.trim_start().to_ascii_lowercase().starts_with("x11"));
    if wayland && globals.iter().any(|g| g == "zwlr_layer_shell_v1") {
        Shell::Layer
    } else {
        Shell::Window
    }
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

/// Interface names the compositor offers, from one registry roundtrip; empty on any error or
/// when it does not answer in two seconds.
// shortcut: a compositor that never answers leaves one parked thread, which dies with the process
pub fn globals() -> Vec<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(roundtrip());
    });
    rx.recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_default()
}

fn roundtrip() -> Vec<String> {
    let Ok(conn) = Connection::connect_to_env() else {
        return Vec::new();
    };
    match registry_queue_init::<State>(&conn) {
        Ok((list, _)) => list
            .contents()
            .with_list(|l| l.iter().map(|g| g.interface.clone()).collect()),
        Err(_) => Vec::new(),
    }
}

pub fn detect() -> Shell {
    let display = std::env::var("WAYLAND_DISPLAY").ok();
    let backend = std::env::var("GDK_BACKEND").ok();
    // Skip the connection when it cannot matter.
    if display.as_deref().is_none_or(str::is_empty) {
        return Shell::Window;
    }
    choose(display.as_deref(), backend.as_deref(), &globals())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &str) -> Vec<String> {
        t.lines().map(String::from).collect()
    }

    #[test]
    fn layer_shell_only_where_the_compositor_has_it() {
        let hypr = lines(include_str!("../tests/fixtures/shell/hyprland-globals.txt"));
        let gnome = lines(include_str!("../tests/fixtures/shell/gnome-globals.txt"));
        assert_eq!(choose(Some("wayland-1"), None, &hypr), Shell::Layer);
        assert_eq!(choose(Some("wayland-0"), None, &gnome), Shell::Window);
        assert_eq!(choose(None, None, &[]), Shell::Window); // X11
        assert_eq!(choose(Some("wayland-1"), Some("x11"), &hypr), Shell::Window); // GTK forced onto X
        assert_eq!(
            choose(Some("wayland-1"), Some("x11,wayland"), &hypr),
            Shell::Window
        );
        assert_eq!(
            choose(Some("wayland-1"), Some("wayland"), &hypr),
            Shell::Layer
        );
        assert_eq!(choose(Some(""), None, &hypr), Shell::Window);
        assert_eq!(choose(Some("wayland-1"), None, &[]), Shell::Window); // could not ask
    }
}
