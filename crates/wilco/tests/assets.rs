//! The wing frames and tray icons are generated once (tools/wing/tray.sh) and committed.
use std::path::PathBuf;

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/wing")
}

#[test]
fn frames_json_has_eight_flight_frames() {
    let text = std::fs::read_to_string(assets().join("frames.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    for k in 1..=8 {
        let f = &v[k.to_string()];
        assert!(
            f["dy"].is_number() && f["rot"].is_number(),
            "frame {k} missing"
        );
    }
}

#[test]
fn tray_icons_exist_at_44_pixels() {
    let mut names = vec!["still".to_string()];
    names.extend((1..=8).map(|k| k.to_string()));
    for n in names {
        for variant in ["", "-dark"] {
            let p = assets().join(format!("tray-{n}{variant}.png"));
            let b = std::fs::read(&p).unwrap_or_else(|_| panic!("{} missing", p.display()));
            assert_eq!(&b[1..4], b"PNG");
            let w = u32::from_be_bytes(b[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(b[20..24].try_into().unwrap());
            assert_eq!((w, h), (44, 44), "{}", p.display());
        }
    }
}
