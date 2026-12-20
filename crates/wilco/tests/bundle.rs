//! The installers' config: what macOS and Windows get, read from the files Tauri merges.
use serde_json::Value;

fn conf(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn the_bundle_makes_a_dmg_an_msi_and_an_exe_with_no_dock_icon() {
    let mac = conf(include_str!("../tauri.macos.conf.json"));
    let win = conf(include_str!("../tauri.windows.conf.json"));
    for (c, wants) in [(&mac, &["dmg", "app"][..]), (&win, &["msi", "nsis"][..])] {
        assert_eq!(c["bundle"]["active"], true);
        let t = c["bundle"]["targets"].as_array().unwrap();
        for want in wants {
            assert!(t.iter().any(|x| x == want), "{want}");
        }
    }
    assert_eq!(mac["bundle"]["macOS"]["minimumSystemVersion"], "14.0");
    assert_eq!(mac["bundle"]["macOS"]["entitlements"], "entitlements.plist");
    assert_eq!(mac["bundle"]["macOS"]["infoPlist"], "Info.plist");
    // Linux keeps branch 1's bundle: the shared file bundles nothing
    assert_eq!(
        conf(include_str!("../tauri.conf.json"))["bundle"]["active"],
        false
    );
    // a Windows checkout may have turned the line ends into CRLF
    let plist = include_str!("../Info.plist").replace("\r\n", "\n");
    assert!(plist.contains("<key>LSUIElement</key>\n\t<true/>"));
    for key in [
        "NSMicrophoneUsageDescription",
        "NSScreenCaptureUsageDescription",
        "NSAccessibilityUsageDescription",
    ] {
        assert!(plist.contains(&format!("<key>{key}</key>")), "{key}");
    }
    let ent = include_str!("../entitlements.plist").replace("\r\n", "\n");
    assert!(ent.contains("<key>com.apple.security.device.audio-input</key>\n\t<true/>"));
}

#[test]
fn the_icons_are_256_pixels_or_more() {
    // .ico: a directory of entries, each with a width byte where 0 means 256
    let ico = include_bytes!("../icons/icon.ico");
    let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!((0..n).any(|i| ico[6 + 16 * i] == 0), "a 256 px image");
    // .icns: ic08 is the 256 px PNG
    let icns = include_bytes!("../icons/icon.icns");
    assert_eq!(&icns[..4], b"icns");
    // ic08 256 px, ic09 512, ic10 1024 (both scaled up from the 256 px wing)
    for kind in [b"ic08", b"ic09", b"ic10"] {
        assert!(icns.windows(4).any(|w| w == kind), "{kind:?}");
    }
    let mac = conf(include_str!("../tauri.macos.conf.json"));
    assert!(mac["bundle"]["icon"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i == "icons/icon.icns"));
    let win = conf(include_str!("../tauri.windows.conf.json"));
    assert!(win["bundle"]["icon"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i == "icons/icon.ico"));
}

#[test]
fn tauri_reads_each_platform_bundle() {
    for s in [
        include_str!("../tauri.macos.conf.json"),
        include_str!("../tauri.windows.conf.json"),
    ] {
        let b = conf(s)["bundle"].clone();
        serde_json::from_value::<tauri_utils::config::BundleConfig>(b).unwrap();
    }
}

/// Only the job that adds the installers to a tag's release may write to the repository; the
/// jobs that build them read only.
#[test]
fn only_the_release_job_may_write() {
    let w = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.github/workflows/installers.yml"
    ))
    .unwrap()
    .replace("\r\n", "\n");
    // a job's lines: from "  name:" to the next line indented by two spaces only
    let job = |name: &str| -> String {
        let mut lines = w.lines().skip_while(|l| *l != format!("  {name}:"));
        let head = lines.next().unwrap_or_else(|| panic!("no job {name}"));
        let body = lines.take_while(|l| !(l.starts_with("  ") && !l.starts_with("   ")));
        std::iter::once(head)
            .chain(body)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(!w[..w.find("\njobs:\n").unwrap()].contains("contents: write"));
    assert!(!job("package").contains("contents: write"));
    assert!(!job("package").contains("gh release"));
    let release = job("release");
    assert!(release.contains("contents: write"), "{release}");
    assert!(release.contains("gh release upload"), "{release}");
}
