//! What each platform Wilco runs on can do.

use serde::Serialize;

pub mod fs;
#[cfg(windows)]
pub mod job;
#[cfg(target_os = "macos")]
pub mod machine_mac;
#[cfg(windows)]
pub mod machine_win;
pub mod process;
#[cfg(target_os = "macos")]
pub mod screen_mac;
pub mod screen_perm;
#[cfg(windows)]
pub mod screen_win;
pub mod screen_win_math;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub os: Os,
    pub arch: Arch,
}

impl Target {
    /// The platform this build runs on.
    pub const HERE: Target = Target {
        os: if cfg!(target_os = "macos") {
            Os::Macos
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        },
        arch: if cfg!(target_arch = "aarch64") {
            Arch::Aarch64
        } else {
            Arch::X86_64
        },
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sandbox {
    Bwrap,
    SandboxExec,
    None,
}

/// None: works here (runtime checks such as `desk_missing` still apply). Some: the one line shown in its place.
pub type Line = Option<&'static str>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Can {
    pub draw: Line,
    pub voice: Line,
    pub browse: Line,
    pub get_browser: Line,
    pub saved_logins: Line,
    pub code: Line,
    pub private_desk: Line,
    pub your_screen: Line,
    pub start_with_computer: Line,
    pub sandbox: Sandbox,
    /// None: an echo canceller lets the person cut in; Some: only on headphones, and this line says so.
    pub talk_over: Line,
    pub stop_keys: &'static str,
}

/// What platform `t` can do.
pub fn can_on(t: Target) -> Can {
    let linux = Can {
        draw: None,
        voice: None,
        browse: None,
        get_browser: None,
        saved_logins: None,
        code: None,
        private_desk: None,
        your_screen: None,
        start_with_computer: None,
        sandbox: Sandbox::Bwrap,
        talk_over: None,
        stop_keys: "Super+Esc",
    };
    match (t.os, t.arch) {
        (Os::Linux, Arch::X86_64) => linux,
        (Os::Linux, Arch::Aarch64) => Can {
            draw: Some(crate::engines::NO_DRAW),
            get_browser: Some(crate::browse::fetch::INSTALL_CHROMIUM),
            ..linux
        },
        // Intel Macs are not a target: their row is Apple silicon's
        (Os::Macos, _) => Can {
            draw: None,
            voice: None,
            browse: None,
            get_browser: None,
            saved_logins: None,
            code: None,
            private_desk: Some(
                "There is no private desk on macOS: Use this computer works on your screen.",
            ),
            your_screen: None,
            start_with_computer: Some("Starting with the computer is not on macOS yet."),
            sandbox: Sandbox::SandboxExec,
            talk_over: None,
            stop_keys: "Cmd+Esc",
        },
        // ARM64 Windows is not a target: its row is x64's
        (Os::Windows, _) => Can {
            draw: None,
            voice: None,
            browse: None,
            get_browser: None,
            saved_logins: None,
            code: None,
            private_desk: Some(
                "There is no private desk on Windows: Use this computer works on your screen.",
            ),
            your_screen: None,
            start_with_computer: Some("Starting with the computer is not on Windows yet."),
            sandbox: Sandbox::None,
            talk_over: Some("Talking over an answer needs headphones on Windows."),
            stop_keys: "Ctrl+Alt+Esc",
        },
    }
}

/// Whether Wilco can set its own shortcuts here: on Linux only in Hyprland's config, so only
/// inside a Hyprland session (`hypr`); on macOS and Windows its own global shortcuts. Elsewhere
/// the person sets them in the desktop's own settings.
pub fn shortcuts(t: Target, hypr: bool) -> bool {
    t.os != Os::Linux || hypr
}

/// What this computer can do.
pub fn can() -> Can {
    can_on(Target::HERE)
}

static HELPER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Wilco's own program, which stands in for tools a platform lacks (`wilco play`, `wilco
/// record`). The app sets it at start; tests leave it unset.
pub fn set_helper(exe: std::path::PathBuf) {
    let _ = HELPER.set(exe);
}

pub fn helper_exe() -> Option<std::path::PathBuf> {
    HELPER.get().cloned()
}

/// Wilco's own program with `verb`; None when it is not set.
pub fn helper(verb: &str) -> Option<std::process::Command> {
    let mut c = process::command(HELPER.get()?);
    c.arg(verb);
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: Target = Target {
        os: Os::Linux,
        arch: Arch::X86_64,
    };
    const ALL: [Target; 4] = [
        LINUX,
        Target {
            os: Os::Linux,
            arch: Arch::Aarch64,
        },
        Target {
            os: Os::Macos,
            arch: Arch::Aarch64,
        },
        Target {
            os: Os::Windows,
            arch: Arch::X86_64,
        },
    ];

    #[test]
    fn linux_x86_64_does_everything_it_does_today() {
        assert_eq!(
            can_on(LINUX),
            Can {
                draw: None,
                voice: None,
                browse: None,
                get_browser: None,
                saved_logins: None,
                code: None,
                private_desk: None,
                your_screen: None,
                start_with_computer: None,
                sandbox: Sandbox::Bwrap,
                talk_over: None,
                stop_keys: "Super+Esc",
            }
        );
    }

    #[test]
    fn shortcuts_are_on_off_linux_and_in_hyprland() {
        assert!(!shortcuts(ALL[0], false) && !shortcuts(ALL[1], false));
        assert!(shortcuts(ALL[0], true) && shortcuts(ALL[1], true));
        for hypr in [false, true] {
            assert!(shortcuts(ALL[2], hypr) && shortcuts(ALL[3], hypr));
        }
    }

    #[test]
    fn linux_arm_draws_nothing_and_fetches_no_browser() {
        let c = can_on(ALL[1]);
        assert_eq!(c.draw, Some("Draw is not on Linux ARM yet."));
        assert_eq!(
            c.get_browser,
            Some("Install Chromium from your package manager.")
        );
        assert_eq!(
            Can {
                draw: None,
                get_browser: None,
                ..c
            },
            can_on(LINUX)
        );
    }

    /// One truth: the table says what the engine table and the browser fetch already do.
    #[test]
    fn linux_rows_agree_with_the_engines_and_the_browser_fetch() {
        use crate::browse::fetch;
        use crate::engines::{sd_asset, variant_on, NO_DRAW};
        let m = crate::machine::Machine {
            ram: 8 << 30,
            cards: vec![],
            nvidia_driver: None,
            class: crate::machine::MachineClass::Cpu8,
            board: None,
            soc_vulkan: false,
        };
        for (t, arch) in [(ALL[0], "x86_64"), (ALL[1], "aarch64")] {
            let c = can_on(t);
            let has_sd = sd_asset(variant_on(&m, arch, t.os), arch, t.os).is_some();
            assert_eq!(c.draw.is_none(), has_sd, "{arch}");
            assert_eq!(c.get_browser.is_none(), fetch::get_offered(t), "{arch}");
        }
        assert_eq!(can_on(ALL[1]).draw, Some(NO_DRAW));
        assert_eq!(can_on(ALL[1]).get_browser, Some(fetch::INSTALL_CHROMIUM));
        assert_eq!(
            fetch::no_browser_line(ALL[1], None),
            fetch::INSTALL_CHROMIUM
        );
    }

    #[test]
    fn mac_and_windows_rows_are_the_final_table() {
        assert_eq!(
            can_on(ALL[2]),
            Can {
                draw: None,
                voice: None,
                browse: None,
                get_browser: None,
                saved_logins: None,
                code: None,
                private_desk: Some(
                    "There is no private desk on macOS: Use this computer works on your screen."
                ),
                your_screen: None,
                start_with_computer: Some("Starting with the computer is not on macOS yet."),
                sandbox: Sandbox::SandboxExec,
                talk_over: None,
                stop_keys: "Cmd+Esc",
            }
        );
        assert_eq!(
            can_on(ALL[3]),
            Can {
                draw: None,
                voice: None,
                browse: None,
                get_browser: None,
                saved_logins: None,
                code: None,
                private_desk: Some(
                    "There is no private desk on Windows: Use this computer works on your screen."
                ),
                your_screen: None,
                start_with_computer: Some("Starting with the computer is not on Windows yet."),
                sandbox: Sandbox::None,
                talk_over: Some("Talking over an answer needs headphones on Windows."),
                stop_keys: "Ctrl+Alt+Esc",
            }
        );
    }

    #[test]
    fn draw_works_on_mac_and_windows_now() {
        for os in [Os::Macos, Os::Windows] {
            let t = Target {
                os,
                arch: Arch::X86_64,
            };
            assert_eq!(can_on(t).draw, None);
        }
    }

    #[test]
    fn every_line_is_one_plain_sentence() {
        for t in ALL {
            let c = can_on(t);
            for l in [
                c.draw,
                c.voice,
                c.browse,
                c.get_browser,
                c.saved_logins,
                c.code,
                c.private_desk,
                c.your_screen,
                c.start_with_computer,
                c.talk_over,
            ]
            .into_iter()
            .flatten()
            {
                assert!(
                    l.ends_with('.') && !l.contains('\n') && l.len() < 120,
                    "{l}"
                );
                assert_eq!(
                    l.chars().next().unwrap().to_uppercase().next(),
                    l.chars().next()
                );
            }
        }
    }

    #[test]
    fn the_ui_reads_null_for_works_and_words_for_the_rest() {
        let v = serde_json::to_value(can_on(LINUX)).unwrap();
        assert_eq!(v["draw"], serde_json::Value::Null);
        assert_eq!(v["sandbox"], "bwrap");
        assert_eq!(v["talk_over"], serde_json::Value::Null);
        assert_eq!(
            serde_json::to_value(can_on(ALL[3])).unwrap()["sandbox"],
            "none"
        );
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn here_is_this_build() {
        assert_eq!(Target::HERE, LINUX);
    }
}
