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

/// A screen in physical pixels, as the OS lays them all out: the whole of it, the part windows
/// may use, and how many pixels one point is there.
pub struct Screen {
    pub bounds: Rect,
    pub work: Rect,
    pub scale: f64,
}

/// [`place`] across screens of different scales: `icon` and the result are physical pixels, on
/// the screen holding the icon's centre, and `panel` is in points, so it is as big on any screen.
pub fn place_on(os: Os, icon: Rect, screens: &[Screen], panel: (f64, f64)) -> Option<(f64, f64)> {
    let (cx, cy) = (icon.x + icon.w / 2.0, icon.y + icon.h / 2.0);
    let inside = |r: &Rect| cx >= r.x && cx < r.x + r.w && cy >= r.y && cy < r.y + r.h;
    let s = screens
        .iter()
        .find(|s| inside(&s.bounds))
        .or(screens.first())?;
    // in that screen's points, from its own corner, then back to pixels
    let (ox, oy, k) = (s.bounds.x, s.bounds.y, s.scale);
    let points = |r: Rect| Rect {
        x: (r.x - ox) / k,
        y: (r.y - oy) / k,
        w: r.w / k,
        h: r.h / k,
    };
    let (x, y) = place(os, points(icon), points(s.work), panel);
    Some((ox + x * k, oy + y * k))
}

/// Binds the ask and talk shortcuts each on its own, so one that cannot be set does not cost
/// the other; what failed is all said.
pub fn each_bound(
    keys: [Option<&str>; 2],
    mut bind: impl FnMut(usize, &str) -> Result<(), String>,
) -> Result<(), String> {
    let failed: Vec<String> = keys
        .iter()
        .enumerate()
        .filter_map(|(i, k)| k.and_then(|k| bind(i, k).err()))
        .collect();
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join(" "))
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

    #[test]
    fn on_two_screens_of_different_scales_the_panel_opens_on_the_icons_own() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        // a 100% screen on the left, a 200% 4K one on its right with the taskbar's icons
        let screens = [
            Screen {
                bounds: r(0.0, 0.0, 1920.0, 1080.0),
                work: r(0.0, 0.0, 1920.0, 1040.0),
                scale: 1.0,
            },
            Screen {
                bounds: r(1920.0, 0.0, 3840.0, 2160.0),
                work: r(1920.0, 0.0, 3840.0, 2080.0),
                scale: 2.0,
            },
        ];
        // the icon sits on the taskbar, outside the work area: its screen is still known
        let icon = r(5600.0, 2096.0, 48.0, 48.0);
        // the 420x600 panel is 840x1200 pixels there, 16 pixels in from the corner
        assert_eq!(
            place_on(Os::Windows, icon, &screens, (420.0, 600.0)),
            Some((1920.0 + 3840.0 - 16.0 - 840.0, 2080.0 - 16.0 - 1200.0))
        );
        // the same icon on the left screen is placed in that screen's own pixels
        let icon = r(1800.0, 1048.0, 24.0, 24.0);
        assert_eq!(
            place_on(Os::Windows, icon, &screens, (420.0, 600.0)),
            Some((1492.0, 432.0))
        );
        // a Mac's menu bar icon on the 200% screen: 8 pixels under it, centred
        let icon = r(3000.0, 0.0, 44.0, 48.0);
        assert_eq!(
            place_on(Os::Macos, icon, &screens, (420.0, 600.0)),
            Some((3022.0 - 420.0, 56.0))
        );
        assert_eq!(place_on(Os::Windows, icon, &[], (420.0, 600.0)), None);
    }

    #[test]
    fn one_shortcut_that_cannot_be_set_does_not_cost_the_other() {
        let mut bound = vec![];
        let r = each_bound([Some("A"), Some("B")], |i, k| {
            bound.push(i);
            if k == "A" {
                Err("A is taken.".into())
            } else {
                Ok(())
            }
        });
        assert_eq!(r, Err("A is taken.".into()));
        assert_eq!(bound, [0, 1], "B is still bound");
        let r = each_bound([Some("A"), Some("B")], |_, k| Err(format!("{k} is taken.")));
        assert_eq!(r, Err("A is taken. B is taken.".into()));
        assert_eq!(each_bound([None, Some("B")], |_, _| Ok(())), Ok(()));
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
