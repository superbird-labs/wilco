//! The models we recommend, shipped with the app in `catalog.json`: what each
//! does in plain words, its files with their sizes and SHA-256 (as Hugging Face
//! publishes them), its licence, and the machine classes it suits. A class's
//! starter pack is every model recommended for it.
use crate::hub;
use crate::machine::{Machine, MachineClass};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct File {
    pub repo: String,
    /// The path inside the repo.
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// The repo commit the size and checksum were taken at.
    #[serde(default = "main")]
    pub revision: String,
}

fn main() -> String {
    "main".into()
}

/// Where a file is fetched from: its pinned commit, never whatever `main` is today.
fn url(base: &str, f: &File) -> String {
    format!("{base}/{}/resolve/{}/{}", f.repo, f.revision, f.path)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub does: String,
    /// talk, talk-careful, see, quick, listen, draw, speak
    pub roles: Vec<String>,
    pub licence: String,
    /// Machine classes (`gpu4`...) it is recommended for.
    pub recommended: Vec<String>,
    pub files: Vec<File>,
    /// Not yet tried with the pinned engines: offered, never recommended.
    #[serde(default)]
    pub untested: bool,
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<Entry>,
}

pub fn parse(json: &str) -> Result<Vec<Entry>, String> {
    serde_json::from_str::<Catalog>(json)
        .map(|c| c.models)
        .map_err(|e| format!("The model catalog is damaged: {e}"))
}

/// The catalog shipped with the app.
pub fn catalog() -> &'static [Entry] {
    static CATALOG: std::sync::OnceLock<Vec<Entry>> = std::sync::OnceLock::new();
    CATALOG
        .get_or_init(|| parse(include_str!("../catalog.json")).expect("the shipped catalog parses"))
}

/// Where a file is saved, inside the models folder: Draw's in `image/`,
/// Speak's in `voices/<repo>/`, the rest in `<repo>/` as Get more does, so
/// each model keeps its picture or sound file beside it.
pub fn save_path(entry: &Entry, file: &File) -> PathBuf {
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let (name, repo) = (base(&file.path), base(&file.repo));
    let has = |r: &str| entry.roles.iter().any(|x| x == r);
    if has("draw") {
        Path::new("image").join(name)
    } else if has("speak") {
        Path::new("voices").join(repo).join(name)
    } else {
        Path::new(&repo).join(name)
    }
}

/// The engine runs it: anything but a voice or a drawing model, which run on their own.
pub fn in_engine(e: &Entry) -> bool {
    e.roles.iter().any(|r| r != "speak" && r != "draw")
}

/// Everything recommended for this class.
pub fn starter(class: MachineClass) -> Vec<&'static Entry> {
    catalog()
        .iter()
        .filter(|e| e.recommended.iter().any(|c| c == class.as_str()))
        .collect()
}

/// Where the platform has no Draw (`no_draw` is its line), no drawing model is offered.
pub fn without_draw(v: Vec<&'static Entry>, no_draw: Option<&str>) -> Vec<&'static Entry> {
    v.into_iter()
        .filter(|e| no_draw.is_none() || !e.roles.iter().any(|r| r == "draw"))
        .collect()
}

/// The smaller choice: only the quick model, enough to talk.
pub fn just_talk(class: MachineClass) -> Vec<&'static Entry> {
    starter(class)
        .into_iter()
        .filter(|e| e.roles.iter().any(|r| r == "quick"))
        .take(1)
        .collect()
}

/// What `wilco get NAME` fetches: `starter` (the class's pack, without Draw where there is none),
/// `talk` (the quick model) or `listen` (the listening model, whatever the class).
pub fn target(
    what: &str,
    class: MachineClass,
    no_draw: Option<&str>,
) -> Result<Vec<&'static Entry>, String> {
    match what {
        "starter" => Ok(without_draw(starter(class), no_draw)),
        "talk" => Ok(just_talk(class)),
        "listen" => Ok(listen_model().into_iter().collect()),
        _ => Err("Say what to get: starter, talk or listen.".into()),
    }
}

fn listen_model() -> Option<&'static Entry> {
    catalog()
        .iter()
        .find(|e| !e.untested && e.roles.iter().any(|r| r == "listen"))
}

/// "451 MB" or "1.7 GB".
pub fn size_words(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
    } else {
        format!("{} MB", (bytes + (1 << 19)) >> 20)
    }
}

/// The plain line for a recording asked to be listened to where there is no listening model.
pub fn no_listen_line() -> String {
    let size = listen_model().map_or(0, |e| e.files.iter().map(|f| f.size).sum());
    format!(
        "The listening model is not here yet ({}). Get it with: wilco get listen",
        size_words(size)
    )
}

/// What a download will fetch, one line per model with its size and licence, then the total.
pub fn describe(entries: &[&Entry], models_dir: &Path) -> Vec<String> {
    let p = pack(entries, models_dir);
    let mut v: Vec<String> = p
        .models
        .iter()
        .map(|m| {
            format!(
                "{}, {}: {} {}",
                m.name,
                size_words(m.size),
                m.does,
                m.licence
            )
        })
        .collect();
    v.push(if p.left == 0 {
        "Everything is already here.".into()
    } else {
        format!("{} to download.", size_words(p.left))
    });
    v
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PackModel {
    pub name: String,
    pub does: String,
    pub licence: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pack {
    pub models: Vec<PackModel>,
    /// All its files.
    pub size: u64,
    /// What is still to download: files already there, and parts already
    /// fetched, do not count.
    pub left: u64,
}

pub fn pack(entries: &[&Entry], models_dir: &Path) -> Pack {
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let left = |e: &Entry, f: &File| {
        let dest = models_dir.join(save_path(e, f));
        if len(&dest) == f.size {
            return 0;
        }
        let mut part = dest.into_os_string();
        part.push(".part");
        f.size - len(Path::new(&part)).min(f.size)
    };
    Pack {
        models: entries
            .iter()
            .map(|e| PackModel {
                name: e.name.clone(),
                does: e.does.clone(),
                licence: e.licence.clone(),
                size: e.files.iter().map(|f| f.size).sum(),
            })
            .collect(),
        size: entries.iter().flat_map(|e| &e.files).map(|f| f.size).sum(),
        left: entries
            .iter()
            .flat_map(|e| e.files.iter().map(move |f| left(e, f)))
            .sum(),
    }
}

/// One line of what this computer can do with its starter pack, in plain words.
/// `no_draw` is the platform's line when it cannot draw: it replaces the drawing words.
pub fn can_do(m: &Machine, no_draw: Option<&str>) -> String {
    let roles: Vec<&str> = starter(m.class)
        .iter()
        .flat_map(|e| e.roles.iter().map(String::as_str))
        .map(|r| if r == "quick" { "talk" } else { r })
        .collect();
    let words: Vec<&str> = [
        ("talk", "talk"),
        ("see", "read pictures"),
        ("listen", "listen"),
        ("speak", "speak"),
        ("draw", "draw"),
    ]
    .iter()
    .filter(|(r, _)| roles.contains(r) && !(no_draw.is_some() && *r == "draw"))
    .map(|(_, w)| *w)
    .collect();
    let list = match words.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => "talk".into(),
    };
    let card = m
        .cards
        .iter()
        .filter(|c| c.vendor.holds_models() && c.vram > 0)
        .max_by_key(|c| c.vram);
    let off = no_draw.map(|l| format!(" {l}")).unwrap_or_default();
    if m.class == MachineClass::Pi5 {
        return format!(
            "This computer can {list}, on its processor. Answers will be slow on a Raspberry Pi 5.{off}"
        );
    }
    if m.soc_vulkan {
        return format!("This computer can {list}, on its Apple graphics.{off}");
    }
    match card {
        Some(c) => format!(
            "This computer can {list}, on its {} ({} GB).{off}",
            c.name,
            (c.vram + (1 << 29)) >> 30
        ),
        None if no_draw.is_some() => format!("This computer can {list}, on its processor.{off}"),
        None => {
            format!("This computer can {list}, on its processor. Drawing needs a graphics card.")
        }
    }
}

pub fn download(
    entries: &[&Entry],
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    download_from(hub::HUB, entries, models_dir, on, stop)
}

/// Fetches every file of `entries` into its place in the models folder,
/// resumable and checked. A file already there at the right size is kept; one
/// of the same name and another size is the user's, and nothing is fetched.
pub fn download_from(
    base: &str,
    entries: &[&Entry],
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    hub::check_dir(models_dir)?;
    let named = |n: &str| !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\\']);
    let mut files = vec![];
    for e in entries {
        for f in &e.files {
            let rel = save_path(e, f);
            if !rel.iter().all(|c| named(&c.to_string_lossy())) {
                return Err(format!("\"{}\" is not a model name.", f.repo));
            }
            files.push((f, models_dir.join(rel)));
        }
    }
    // a file of that name that is not this download is the user's: never replace it
    for (f, dest) in &files {
        if std::fs::metadata(dest).is_ok_and(|m| m.len() != f.size) {
            return Err(format!(
                "{} is already there and is a different file. Nothing was changed.",
                dest.display()
            ));
        }
    }
    let total = files.iter().map(|(f, _)| f.size).sum();
    let mut done = 0;
    for (f, dest) in &files {
        if stop.load(Ordering::SeqCst) {
            return Err("Stopped.".into());
        }
        if std::fs::metadata(dest).is_ok_and(|m| m.len() == f.size) {
            done += f.size;
            on(done, total);
            continue;
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)
                .map_err(|e| format!("Could not make {}: {e}", d.display()))?;
        }
        hub::fetch(
            &url(base, f),
            f.size,
            Some(&f.sha256),
            dest,
            &mut done,
            total,
            on,
            stop,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::machine::Vendor;
    #[test]
    fn a_mac_says_what_it_can_do_on_its_chip() {
        let m = crate::machine::apple_machine(16 << 30, "Apple M2 Pro");
        assert!(
            can_do(&m, None).contains("on its Apple M2 Pro (11 GB)"),
            "{}",
            can_do(&m, None)
        );
    }

    #[test]
    fn only_models_the_engine_runs_need_it_restarted() {
        let by = |id: &str| super::catalog().iter().find(|e| e.id == id).unwrap();
        assert!(super::in_engine(by("lfm3-1.7b")));
        assert!(super::in_engine(by("cohere-transcribe-2.0-nano")));
        assert!(
            !super::in_engine(by("kokoro-82m")),
            "a voice is not in the engine"
        );
        assert!(
            !super::in_engine(by("flux3-image-klein")),
            "nor is a drawing model"
        );
    }

    use super::*;
    use crate::hub::fake;
    use crate::machine::Card;
    use sha2::{Digest, Sha256};

    const GIB: u64 = 1 << 30;

    #[test]
    fn an_empty_or_relative_models_folder_is_refused_before_anything_is_written() {
        let entries = starter(MachineClass::Cpu8);
        // stopped already: a regression ends in "Stopped." before writing anything
        let stop = AtomicBool::new(true);
        let first = save_path(entries[0], &entries[0].files[0]);
        for dir in ["", "models"] {
            let err = download_from(
                "http://127.0.0.1:1",
                &entries,
                Path::new(dir),
                &mut |_, _| {},
                &stop,
            )
            .unwrap_err();
            assert_eq!(
                err,
                "Wilco is not ready to get models yet. Try again in a moment."
            );
        }
        assert!(!first.exists() && !first.parent().unwrap().exists());
    }

    #[test]
    fn get_targets_and_their_plain_words() {
        let c = MachineClass::Pi5;
        assert_eq!(ids(&target("talk", c, None).unwrap()), ["lfm3-1.7b"]);
        assert_eq!(ids(&target("starter", c, None).unwrap()), ids(&starter(c)));
        // listen is the same model whatever the class: the Pi has none recommended
        let l = target("listen", c, None).unwrap();
        assert_eq!(l.len(), 1);
        assert!(l[0].roles.iter().any(|r| r == "listen"));
        // no drawing model in a pack where Draw is off
        for c in [MachineClass::Gpu12Plus, MachineClass::Gpu4] {
            let v = target("starter", c, Some("Draw is not on Linux ARM yet.")).unwrap();
            assert!(v.iter().all(|e| !e.roles.iter().any(|r| r == "draw")));
        }
        assert!(target("everything", c, None).is_err());
        assert_eq!(size_words(451 << 20), "451 MB");
        assert_eq!(size_words(1760 << 20), "1.7 GB");
        let line = no_listen_line();
        assert!(
            line.contains("not here yet")
                && line.contains(" MB")
                && line.contains("wilco get listen")
        );
        let t = tempfile::tempdir().unwrap();
        let d = describe(&target("talk", c, None).unwrap(), t.path());
        assert!(
            d[0].starts_with("LFM3") || d[0].contains(", 1.7 GB: "),
            "{d:?}"
        );
        assert!(d[0].contains("LFM Open License"), "{d:?}");
        assert!(d.last().unwrap().ends_with("to download."), "{d:?}");
    }

    fn ids(v: &[&Entry]) -> Vec<String> {
        v.iter().map(|e| e.id.clone()).collect()
    }

    fn laptop() -> Machine {
        Machine {
            ram: 31 * GIB,
            cards: vec![
                Card {
                    vendor: Vendor::Nvidia,
                    name: "NVIDIA RTX A1000 Laptop GPU".into(),
                    vram: 4096 << 20,
                },
                Card {
                    vendor: Vendor::Intel,
                    name: "Intel graphics".into(),
                    vram: 0,
                },
            ],
            nvidia_driver: Some("620.85.02".into()),
            class: MachineClass::Gpu4,
            board: None,
            soc_vulkan: false,
        }
    }

    #[test]
    fn the_shipped_catalog_is_whole() {
        let c = catalog();
        assert_eq!(c.len(), 7);
        for e in c {
            assert!(!e.does.is_empty() && !e.licence.is_empty(), "{}", e.id);
            for f in &e.files {
                assert_eq!(f.sha256.len(), 64, "{} {}", e.id, f.path);
                assert!(f.size > 0 && f.repo.contains('/'), "{} {}", e.id, f.path);
                // the checksums were taken at this commit, so a re-upload upstream cannot break them
                assert_eq!(f.revision.len(), 40, "{} {}", e.id, f.path);
                assert_eq!(
                    url("H", f),
                    format!("H/{}/resolve/{}/{}", f.repo, f.revision, f.path)
                );
            }
        }
    }

    #[test]
    fn the_default_decoder_is_not_for_business_and_the_open_one_is_offered_untried() {
        let c = catalog();
        let klein = c.iter().find(|e| e.id == "flux3-image-klein").unwrap();
        assert!(klein.licence.contains("not for business use"));
        assert!(klein
            .files
            .iter()
            .any(|f| f.path.ends_with("flux2-vae.safetensors")));
        let open = c
            .iter()
            .find(|e| e.id == "flux3-image-klein-open-decoder")
            .unwrap();
        let dec = open.files.last().unwrap();
        assert_eq!(dec.repo, "black-forest-labs/FLUX.2-small-decoder");
        assert_eq!(dec.path, "full_encoder_small_decoder.safetensors");
        assert!(open.licence.contains("Apache 2.0"));
        assert!(!open.licence.contains("not for business"));
        // the same drawing and text model files, only the decoder differs
        assert_eq!(open.files[..2], klein.files[..2]);
        // untried with the pinned drawing engine: never in a starter pack until it is
        assert!(open.untested && open.recommended.is_empty());
        assert!(c
            .iter()
            .filter(|e| e.untested)
            .all(|e| e.recommended.is_empty()));
    }

    #[test]
    fn a_broken_catalog_says_so() {
        assert!(parse("{").is_err());
        assert!(parse(r#"{"models":[{"id":"x"}]}"#).is_err());
    }

    #[test]
    fn this_laptops_starter_pack_is_the_one_in_the_spec() {
        let roles: Vec<String> = starter(MachineClass::Gpu4)
            .iter()
            .flat_map(|e| e.roles.clone())
            .collect();
        for r in [
            "talk",
            "talk-careful",
            "see",
            "quick",
            "listen",
            "draw",
            "speak",
        ] {
            assert!(roles.iter().any(|x| x == r), "no {r}");
        }
        assert_eq!(
            ids(&starter(MachineClass::Gpu4)),
            [
                "minicpm5-15b-a2.5b",
                "qwen3.6-35b-a3b",
                "lfm3-1.7b",
                "cohere-transcribe-2.0-nano",
                "flux3-image-klein",
                "kokoro-82m"
            ]
        );
    }

    #[test]
    fn without_a_card_there_is_no_drawing_and_small_memory_gets_small_models() {
        let cpu16 = ids(&starter(MachineClass::Cpu16Plus));
        assert_eq!(
            cpu16,
            [
                "minicpm5-15b-a2.5b",
                "lfm3-1.7b",
                "cohere-transcribe-2.0-nano",
                "kokoro-82m"
            ]
        );
        let cpu8 = ids(&starter(MachineClass::Cpu8));
        assert_eq!(
            cpu8,
            ["lfm3-1.7b", "cohere-transcribe-2.0-nano", "kokoro-82m"]
        );
    }

    #[test]
    fn just_talk_is_the_quick_model_everywhere() {
        for c in [
            MachineClass::Gpu4,
            MachineClass::Gpu8,
            MachineClass::Gpu12Plus,
            MachineClass::Cpu8,
            MachineClass::Cpu16Plus,
            MachineClass::Pi5,
        ] {
            assert_eq!(ids(&just_talk(c)), ["lfm3-1.7b"], "{c:?}");
            assert!(just_talk(c)
                .iter()
                .all(|e| !e.roles.iter().any(|r| r == "draw")));
        }
    }

    #[test]
    fn files_go_where_the_app_looks_for_them() {
        let c = catalog();
        let at = |id: &str| {
            let e = c.iter().find(|e| e.id == id).unwrap();
            e.files.iter().map(|f| save_path(e, f)).collect::<Vec<_>>()
        };
        assert_eq!(
            at("flux3-image-klein"),
            [
                PathBuf::from("image/flux3-image-klein-Q4_K.gguf"),
                PathBuf::from("image/Qwen3VL-4B-Instruct-Q4_K_M.gguf"),
                PathBuf::from("image/flux2-vae.safetensors")
            ]
        );
        assert_eq!(
            at("kokoro-82m")[0],
            PathBuf::from("voices/Kokoro-82M-GGUF/Kokoro-82M-F32.gguf")
        );
        assert_eq!(
            at("qwen3.6-35b-a3b")[1],
            PathBuf::from("Qwen3.6-35B-A3B-GGUF/mmproj-F16.gguf")
        );
    }

    #[test]
    fn the_voice_is_the_one_speak_fetches() {
        let e = catalog().iter().find(|e| e.id == "kokoro-82m").unwrap();
        for (f, (path, size, sha)) in e.files.iter().zip(crate::speak::VOICE_FILES) {
            assert_eq!(
                (f.path.as_str(), f.size, f.sha256.as_str()),
                (path, size, sha)
            );
        }
    }

    #[test]
    fn pack_totals_count_only_what_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let s = starter(MachineClass::Gpu4);
        let p = pack(&s, dir.path());
        let all: u64 = s.iter().flat_map(|e| &e.files).map(|f| f.size).sum();
        assert_eq!(p.size, all);
        assert_eq!(p.left, all);
        assert_eq!(p.models.len(), 6);
        assert_eq!(p.models[0].name, "MiniCPM 5");
        assert_eq!(p.models[0].size, 9115883936);
        assert!(p.models[2].licence.contains("10 million"));
        // the voice already there, and half of the quick model fetched
        let voice = dir.path().join("voices/Kokoro-82M-GGUF");
        std::fs::create_dir_all(&voice).unwrap();
        for (name, size, _) in crate::speak::VOICE_FILES {
            std::fs::File::create(voice.join(name))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let lfm = dir.path().join("LFM3-1.7B-GGUF");
        std::fs::create_dir_all(&lfm).unwrap();
        std::fs::File::create(lfm.join("LFM3-1.7B-Q8_0.gguf.part"))
            .unwrap()
            .set_len(1000)
            .unwrap();
        let p = pack(&s, dir.path());
        assert_eq!(p.left, all - 61_774_240 - 208_456_512 - 1000);
    }

    #[test]
    fn says_what_this_laptop_can_do() {
        assert_eq!(
            can_do(&laptop(), None),
            "This computer can talk, read pictures, listen, speak and draw, on its NVIDIA RTX A1000 Laptop GPU (4 GB)."
        );
        let cpu = Machine {
            ram: 8 * GIB,
            cards: vec![],
            nvidia_driver: None,
            class: MachineClass::Cpu8,
            board: None,
            soc_vulkan: false,
        };
        assert_eq!(
            can_do(&cpu, None),
            "This computer can talk, listen and speak, on its processor. Drawing needs a graphics card."
        );
    }

    #[test]
    fn a_platform_without_draw_says_so_in_place_of_the_card_line() {
        let off = Some("Draw is not on Linux ARM yet.");
        assert_eq!(
            can_do(&laptop(), off),
            "This computer can talk, read pictures, listen and speak, on its NVIDIA RTX A1000 Laptop GPU (4 GB). Draw is not on Linux ARM yet."
        );
        let cpu = Machine {
            ram: 8 * GIB,
            cards: vec![],
            nvidia_driver: None,
            class: MachineClass::Cpu8,
            board: None,
            soc_vulkan: false,
        };
        assert_eq!(
            can_do(&cpu, off),
            "This computer can talk, listen and speak, on its processor. Draw is not on Linux ARM yet."
        );
    }

    #[test]
    fn the_starter_offers_no_drawing_model_where_the_platform_cannot_draw() {
        let all = starter(MachineClass::Gpu4);
        assert!(all.iter().any(|e| e.roles.iter().any(|r| r == "draw")));
        let kept = without_draw(all.clone(), Some("Draw is not on Linux ARM yet."));
        assert!(kept.iter().all(|e| !e.roles.iter().any(|r| r == "draw")));
        assert_eq!(kept.len() + 1, all.len());
        assert_eq!(ids(&without_draw(all.clone(), None)), ids(&all));
    }

    #[test]
    fn the_pi5_is_offered_only_the_small_talk_model_and_told_it_is_slow() {
        assert_eq!(ids(&starter(MachineClass::Pi5)), ["lfm3-1.7b"]);
        let pi = Machine {
            ram: 8 * GIB,
            cards: vec![],
            nvidia_driver: None,
            class: MachineClass::Pi5,
            board: Some("Raspberry Pi 5 Model B Rev 1.0".into()),
            soc_vulkan: false,
        };
        assert_eq!(
            can_do(&pi, None),
            "This computer can talk, on its processor. Answers will be slow on a Raspberry Pi 5."
        );
    }

    #[test]
    fn asahi_says_it_runs_on_its_apple_graphics() {
        let mac = Machine {
            ram: 16 * GIB,
            cards: vec![Card {
                vendor: Vendor::Other,
                name: "Apple graphics".into(),
                vram: 0,
            }],
            nvidia_driver: None,
            class: MachineClass::Cpu16Plus,
            board: None,
            soc_vulkan: true,
        };
        assert_eq!(
            can_do(&mac, None),
            "This computer can talk, listen and speak, on its Apple graphics."
        );
    }

    fn sha(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    /// A pack of one model with two files, both served by `hub` as `body`.
    fn two_files(body: &[u8], role: &str) -> Entry {
        let f = |path: &str| File {
            repo: "u/Two-GGUF".into(),
            path: path.into(),
            size: body.len() as u64,
            sha256: sha(body),
            revision: "main".into(),
        };
        Entry {
            id: "two".into(),
            name: "Two".into(),
            does: "x".into(),
            roles: vec![role.into()],
            licence: "x".into(),
            recommended: vec![],
            files: vec![f("two-Q4_K_M.gguf"), f("sub/mmproj-two.gguf")],
            untested: false,
        }
    }

    #[test]
    fn downloads_a_pack_checked_into_place_with_progress_over_all_of_it() {
        let body = fake::body(2 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let e = two_files(body, "talk");
        let mut seen = vec![];
        download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |d, t| seen.push((d, t)),
            &AtomicBool::new(false),
        )
        .unwrap();
        let total = 2 * body.len() as u64;
        assert_eq!(
            std::fs::read(dir.path().join("Two-GGUF/two-Q4_K_M.gguf")).unwrap(),
            body
        );
        assert_eq!(
            std::fs::read(dir.path().join("Two-GGUF/mmproj-two.gguf")).unwrap(),
            body
        );
        assert_eq!(seen.last(), Some(&(total, total)));
        assert!(seen.iter().all(|(_, t)| *t == total));
        // a second time there is nothing to fetch
        download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(hub.ranges().len(), 2);
    }

    #[test]
    fn a_pack_never_replaces_a_file_already_there() {
        let body = fake::body(1 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let e = two_files(body, "draw");
        let mine = dir.path().join("image/mmproj-two.gguf");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, b"the user's own").unwrap();
        let err = download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("already"), "{err}");
        assert_eq!(std::fs::read(&mine).unwrap(), b"the user's own");
        assert!(hub.ranges().is_empty(), "nothing is fetched");
        assert!(!dir.path().join("image/two-Q4_K_M.gguf").exists());
    }

    #[test]
    fn a_wrong_checksum_is_refused_and_leaves_nothing() {
        let body = fake::body(1 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let mut e = two_files(body, "talk");
        e.files[0].sha256 = sha(b"another file");
        let err = download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert_eq!(
            std::fs::read_dir(dir.path().join("Two-GGUF"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn stop_ends_a_pack_and_the_next_try_carries_on() {
        let body = fake::body(3 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let e = two_files(body, "talk");
        let stop = AtomicBool::new(false);
        let err = download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |d, _| {
                if d >= 4 << 20 {
                    stop.store(true, Ordering::SeqCst)
                }
            },
            &stop,
        )
        .unwrap_err();
        assert_eq!(err, "Stopped.");
        assert!(dir.path().join("Two-GGUF/two-Q4_K_M.gguf").exists());
        assert!(!dir.path().join("Two-GGUF/mmproj-two.gguf").exists());
        assert!(dir.path().join("Two-GGUF/mmproj-two.gguf.part").exists());
        download_from(
            &hub.base,
            &[&e],
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("Two-GGUF/mmproj-two.gguf")).unwrap(),
            body
        );
        assert!(hub.ranges().last().unwrap().starts_with("bytes="));
    }

    #[test]
    fn a_name_that_leaves_the_models_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = two_files(b"x", "talk");
        e.files[0].repo = "u/..".into();
        let err = download_from(
            "http://127.0.0.1:9",
            &[&e],
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("not a model name"), "{err}");
    }

    /// The real thing on the smallest file of the catalog: stopped half-way,
    /// carried on, and checked. WILCO_REAL_DIR keeps the result to look at.
    #[test]
    #[ignore = "downloads 62 MB from huggingface.co"]
    fn the_real_hub_stops_half_way_and_carries_on() {
        let small = catalog()
            .iter()
            .flat_map(|e| e.files.iter().map(move |f| (e, f)))
            .min_by_key(|(_, f)| f.size)
            .unwrap();
        let mut one = small.0.clone();
        one.files = vec![small.1.clone()];
        let t = tempfile::tempdir().unwrap();
        let dir = std::env::var_os("WILCO_REAL_DIR").map_or(t.path().to_path_buf(), PathBuf::from);
        let dest = dir.join(save_path(&one, small.1));
        println!(
            "{} ({} bytes) into {}",
            small.1.path,
            small.1.size,
            dest.display()
        );
        let stop = AtomicBool::new(false);
        let half = small.1.size / 2;
        let err = download(
            &[&one],
            &dir,
            &mut |d, _| {
                if d >= half {
                    stop.store(true, Ordering::SeqCst)
                }
            },
            &stop,
        )
        .unwrap_err();
        assert_eq!(err, "Stopped.");
        let part = format!("{}.part", dest.display());
        let kept = std::fs::metadata(&part).unwrap().len();
        println!("stopped: {kept} bytes kept in {part}");
        assert!(kept >= half && kept < small.1.size && !dest.exists());
        // a server that ignored the Range would send progress back under `kept`
        let (mut first, mut lowest) = (None, u64::MAX);
        download(
            &[&one],
            &dir,
            &mut |d, _| {
                first.get_or_insert(d);
                lowest = lowest.min(d);
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        println!("carried on from {} bytes", first.unwrap());
        assert_eq!((first, lowest), (Some(kept), kept));
        let got: String = Sha256::digest(std::fs::read(&dest).unwrap())
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        println!("sha256 {got}");
        assert_eq!(got, small.1.sha256);
    }
}
