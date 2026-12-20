//! Where the panel opens off Linux: under its menu bar icon on a Mac, in the taskbar's corner on
//! Windows. Plain maths in the screen's own units, so it is tested on every OS.
#![cfg_attr(target_os = "linux", allow(dead_code))]
use wilco_core::platform::Os;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The panel's top left for a panel of `panel` (width, height) opened from `icon`, inside the
/// screen's work area `work`. Mac: 4 px under the icon, centred on it. Windows (and anything
/// else): the corner of `work` nearest the icon, 8 px in, as the taskbar can be on any edge.
pub fn place(os: Os, icon: Rect, work: Rect, panel: (f64, f64)) -> (f64, f64) {
    let (pw, ph) = panel;
    let clamp = |v: f64, lo: f64, len: f64, size: f64| v.min(lo + len - size).max(lo);
    match os {
        Os::Macos => (
            clamp(icon.x + icon.w / 2.0 - pw / 2.0, work.x, work.w, pw),
            clamp(icon.y + icon.h + 4.0, work.y, work.h, ph),
        ),
        _ => {
            let right = icon.x + icon.w / 2.0 > work.x + work.w / 2.0;
            let bottom = icon.y + icon.h / 2.0 > work.y + work.h / 2.0;
            (
                if right {
                    work.x + work.w - 8.0 - pw
                } else {
                    work.x + 8.0
                },
                if bottom {
                    work.y + work.h - 8.0 - ph
                } else {
                    work.y + 8.0
                },
            )
        }
    }
}

/// The shortcuts until the person sets their own in Settings.
#[cfg(target_os = "macos")]
pub const ASK_KEYS: &str = "Cmd+Shift+Space";
#[cfg(target_os = "macos")]
pub const TALK_KEYS: &str = "Cmd+Shift+Alt+Space";
#[cfg(windows)]
pub const ASK_KEYS: &str = "Ctrl+Alt+Space";
#[cfg(windows)]
pub const TALK_KEYS: &str = "Ctrl+Alt+Shift+Space";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_a_mac_the_panel_hangs_under_its_icon_inside_the_screen() {
        let work = Rect {
            x: 0.0,
            y: 25.0,
            w: 1512.0,
            h: 957.0,
        };
        let icon = |x, w| Rect {
            x,
            y: 0.0,
            w,
            h: 24.0,
        };
        assert_eq!(
            place(Os::Macos, icon(1200.0, 24.0), work, (420.0, 600.0)),
            (1002.0, 28.0)
        );
        // clamped right
        assert_eq!(
            place(Os::Macos, icon(1490.0, 22.0), work, (420.0, 600.0)),
            (1092.0, 28.0)
        );
    }

    #[test]
    fn on_windows_the_panel_sits_in_the_corner_by_the_taskbar() {
        // taskbar at the bottom
        let work = Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1032.0,
        };
        let icon = Rect {
            x: 1800.0,
            y: 1040.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(
            place(Os::Windows, icon, work, (420.0, 600.0)),
            (1492.0, 424.0)
        );
        // taskbar on the left
        let left = Rect {
            x: 48.0,
            y: 0.0,
            w: 1872.0,
            h: 1080.0,
        };
        let icon = Rect {
            x: 12.0,
            y: 1000.0,
            w: 24.0,
            h: 24.0,
        };
        assert_eq!(
            place(Os::Windows, icon, left, (420.0, 600.0)),
            (56.0, 472.0)
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn shortcuts_parse_for_the_plugin() {
        for k in [ASK_KEYS, TALK_KEYS] {
            assert!(
                k.parse::<tauri_plugin_global_shortcut::Shortcut>().is_ok(),
                "{k}"
            );
        }
    }
}
