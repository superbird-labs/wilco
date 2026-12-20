//! The models this computer already has: read from a llama.cpp router preset
//! (`models.ini`) and from a models folder, plus the friendly names
//! (`talk`, `talk-careful`, `work`, `see`, `quick`, `listen`) the gateway answers to.
use crate::machine::MachineClass;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct LocalModel {
    pub id: String,
    pub path: PathBuf,
    pub mmproj: Option<PathBuf>,
    pub ctx: Option<u32>,
    /// Other preset keys, kept verbatim and in order (e.g. chat-template-kwargs).
    pub extra: Vec<(String, String)>,
}

/// Models in a llama.cpp router preset. Skips `[*]` and sections without `model`.
pub fn parse_preset(text: &str) -> Vec<LocalModel> {
    let mut out = Vec::new();
    let mut cur: Option<(String, Vec<(String, String)>)> = None;
    let mut flush = |cur: &mut Option<(String, Vec<(String, String)>)>| {
        if let Some((id, kv)) = cur.take() {
            let mut m = LocalModel {
                id,
                path: PathBuf::new(),
                mmproj: None,
                ctx: None,
                extra: vec![],
            };
            let mut has_model = false;
            for (k, v) in kv {
                match k.as_str() {
                    "model" => {
                        m.path = v.into();
                        has_model = true;
                    }
                    "mmproj" => m.mmproj = Some(v.into()),
                    "c" | "ctx-size" => m.ctx = v.parse().ok(),
                    _ => m.extra.push((k, v)),
                }
            }
            if has_model && m.id != "*" {
                out.push(m);
            }
        }
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(id) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            flush(&mut cur);
            cur = Some((id.trim().to_string(), vec![]));
        } else if let (Some((_, kv)), Some((k, v))) = (cur.as_mut(), line.split_once('=')) {
            kv.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    flush(&mut cur);
    out
}

/// Preset entries first (skipping ones whose files are gone, with a plain
/// note), then GGUF files in `models_dir` that no preset entry uses.
pub fn import(
    preset: Option<&Path>,
    models_dir: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> (Vec<LocalModel>, Vec<String>) {
    let mut notes = Vec::new();
    let mut models: Vec<LocalModel> = preset
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_preset(&t))
        .unwrap_or_default()
        .into_iter()
        .filter(|m| {
            let ok = exists(&m.path) && m.mmproj.as_deref().is_none_or(exists);
            if !ok {
                notes.push(format!("{}: file is gone, skipped", m.id));
            }
            ok
        })
        .collect();
    let used: Vec<PathBuf> = models
        .iter()
        .flat_map(|m| std::iter::once(m.path.clone()).chain(m.mmproj.clone()))
        .collect();
    for s in crate::scanner::scan(models_dir) {
        let path = PathBuf::from(&s.path);
        // Projector files and non-text GGUFs (picture models) are not talk models.
        if used.contains(&path)
            || s.id.contains("mmproj")
            || crate::gguf::read_info(&path).is_none()
        {
            continue;
        }
        // a voice model only says text aloud: it is Speak's, never a talk model
        let mmproj = s.mmproj_path.as_deref().map(Path::new);
        let can = crate::roles::from_files(&path, mmproj);
        if can.voice && !can.talk && !can.listen {
            continue;
        }
        if models.iter().all(|m| m.id != s.id) {
            models.push(LocalModel {
                id: s.id,
                path,
                mmproj: s.mmproj_path.map(PathBuf::from),
                ctx: None,
                extra: vec![],
            });
        }
    }
    (models, notes)
}

pub fn is_transcriber(m: &LocalModel) -> bool {
    m.id.contains("transcribe") || m.id.contains("whisper")
}

/// Friendly names to model ids: known preset ids first, then the class's
/// catalog models by file name, then the smallest talk model (`see` only ever
/// maps to a model that reads pictures).
pub fn default_aliases(class: MachineClass, models: &[LocalModel]) -> BTreeMap<String, String> {
    const CAREFUL: &[&str] = &["qwen3.6-35b-a3b-fast", "qwen3.6-35b-a3b", "gemma-4-26b-a4b"];
    let prefs: [(&str, &[&str], bool); 5] = [
        ("talk", &["minicpm5-15b-a2.5b", "lfm3-1.7b"], false),
        ("talk-careful", CAREFUL, false),
        ("work", CAREFUL, false),
        ("see", CAREFUL, true),
        ("quick", &["lfm3-1.7b", "nanbeige-3b"], false),
    ];
    let talkers: Vec<&LocalModel> = models.iter().filter(|m| !is_transcriber(m)).collect();
    let size = |m: &LocalModel| {
        std::fs::metadata(&m.path)
            .map(|x| x.len())
            .unwrap_or(u64::MAX)
    };
    let mut out = BTreeMap::new();
    for (alias, ids, needs_eyes) in prefs {
        let ok = |m: &&&LocalModel| !needs_eyes || m.mmproj.is_some();
        // the catalog's model for this name, known by its file, as the starter pack saves it
        let from_catalog = || {
            crate::catalog::starter(class)
                .into_iter()
                .filter(|e| e.roles.iter().any(|r| r == alias))
                .filter_map(|e| e.files.first())
                .find_map(|f| {
                    let file = f.path.rsplit('/').next()?;
                    talkers
                        .iter()
                        .filter(ok)
                        .find(|m| m.path.file_name().is_some_and(|n| n == file))
                })
        };
        let pick = ids
            .iter()
            .find_map(|id| talkers.iter().filter(ok).find(|m| m.id == *id))
            .or_else(from_catalog)
            .or_else(|| talkers.iter().filter(ok).min_by_key(|m| size(m)));
        if let Some(m) = pick {
            out.insert(alias.to_string(), m.id.clone());
        }
    }
    if let Some(m) = models.iter().find(|m| is_transcriber(m)) {
        out.insert("listen".to_string(), m.id.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every model `get` / the starter pack downloads is one the scan finds, laid out exactly as
    /// `catalog::download` leaves it, and a transcriber maps to `listen` (the Pi's 85 MB one was
    /// dropped by the scan's size floor).
    #[test]
    fn what_the_catalog_downloads_is_what_the_scan_finds() {
        for e in crate::catalog::catalog()
            .iter()
            .filter(|e| crate::catalog::in_engine(e))
        {
            let d = tempfile::tempdir().unwrap();
            for f in &e.files {
                let p = d.path().join(crate::catalog::save_path(e, f));
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                let mut bytes = crate::gguf::tests::synthetic_gguf();
                bytes.resize(bytes.len().max(16), 0);
                std::fs::write(&p, bytes).unwrap();
                // a sparse file of the size the catalog says the download has
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_len(f.size)
                    .unwrap();
            }
            let (list, _) = import(None, d.path(), &|p| p.exists());
            let main = e.files[0]
                .path
                .rsplit('/')
                .next()
                .unwrap()
                .trim_end_matches(".gguf");
            assert!(
                list.iter().any(|m| m.id == main),
                "{} is not found: {list:?}",
                e.id
            );
            for class in [MachineClass::Pi5, MachineClass::Cpu8, MachineClass::Gpu4] {
                let a = default_aliases(class, &list);
                for role in e
                    .roles
                    .iter()
                    .filter(|r| ["listen", "quick", "talk"].contains(&r.as_str()))
                {
                    assert!(
                        a.contains_key(role.as_str()),
                        "{} gives no {role} on {class:?}: {a:?}",
                        e.id
                    );
                }
            }
        }
    }

    const INI: &str = include_str!("../tests/fixtures/models.ini");

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    }

    #[test]
    fn preset_reads_models_and_keeps_extras() {
        let m = parse_preset(INI);
        let q = m.iter().find(|m| m.id == "qwen3.6-35b-a3b-fast").unwrap();
        assert!(q
            .extra
            .iter()
            .any(|(k, v)| k == "chat-template-kwargs" && v == r#"{"enable_thinking":false}"#));
        assert_eq!(q.ctx, Some(32768));
        assert!(m
            .iter()
            .any(|m| m.id == "gemma-4-26b-a4b" && m.mmproj.is_some()));
        assert!(m.iter().all(|m| m.id != "*"));
        assert_eq!(m.len(), 8);
    }

    #[test]
    fn missing_files_are_skipped_with_a_note() {
        let (m, notes) = import(
            Some(&fixture("models.ini")),
            Path::new("/nonexistent"),
            &|p| !p.to_string_lossy().contains("Nanbeige"),
        );
        assert!(m.iter().all(|m| m.id != "nanbeige-3b"));
        assert!(m.iter().any(|m| m.id == "lfm3-1.7b"));
        assert!(notes.iter().any(|n| n.starts_with("nanbeige-3b:")));
    }

    #[test]
    fn no_preset_is_fine() {
        let (m, notes) = import(None, Path::new("/nonexistent"), &|_| true);
        assert!(m.is_empty() && notes.is_empty());
    }

    #[test]
    fn gpu4_aliases_pick_the_measured_defaults() {
        let a = default_aliases(MachineClass::Gpu4, &parse_preset(INI));
        assert_eq!(a["talk"], "minicpm5-15b-a2.5b");
        assert_eq!(a["talk-careful"], "qwen3.6-35b-a3b-fast");
        assert_eq!(a["see"], "qwen3.6-35b-a3b-fast");
        assert_eq!(a["quick"], "lfm3-1.7b");
    }

    #[test]
    fn work_defaults_to_qwen() {
        let a = default_aliases(MachineClass::Gpu4, &parse_preset(INI));
        assert_eq!(a["work"], "qwen3.6-35b-a3b-fast");
    }

    #[test]
    fn aliases_fall_back_to_what_exists() {
        let only: Vec<LocalModel> = parse_preset(INI)
            .into_iter()
            .filter(|m| m.id == "lfm3-1.7b" || m.id.starts_with("cohere"))
            .collect();
        let a = default_aliases(MachineClass::Gpu4, &only);
        assert_eq!(a["talk"], "lfm3-1.7b");
        assert_eq!(a["quick"], "lfm3-1.7b");
        assert_eq!(a["talk-careful"], "lfm3-1.7b");
        assert!(!a.contains_key("see"));
    }

    #[test]
    fn transcription_model_is_never_a_talk_alias() {
        let only: Vec<LocalModel> = parse_preset(INI)
            .into_iter()
            .filter(|m| m.id.starts_with("cohere"))
            .collect();
        assert_eq!(
            default_aliases(MachineClass::Gpu4, &only)
                .keys()
                .collect::<Vec<_>>(),
            ["listen"]
        );
    }

    #[test]
    fn the_starter_pack_downloaded_gets_the_names_the_catalog_gives_it() {
        // as the scanner finds a fresh download: ids are file names
        let m = |dir: &str, file: &str, mmproj: Option<&str>| LocalModel {
            id: file.trim_end_matches(".gguf").into(),
            path: PathBuf::from(format!("/m/{dir}/{file}")),
            mmproj: mmproj.map(|p| PathBuf::from(format!("/m/{dir}/{p}"))),
            ctx: None,
            extra: vec![],
        };
        let models = vec![
            m("LFM3-1.7B-GGUF", "LFM3-1.7B-Q8_0.gguf", None),
            m(
                "MiniCPM5-15B-A2.5B-GGUF",
                "MiniCPM5-15B-A2.5B-Q4_K_M.gguf",
                None,
            ),
            m(
                "Qwen3.6-35B-A3B-GGUF",
                "Qwen3.6-35B-A3B-UD-IQ4_XS.gguf",
                Some("mmproj-F16.gguf"),
            ),
        ];
        let a = default_aliases(MachineClass::Gpu4, &models);
        assert_eq!(a["talk"], "MiniCPM5-15B-A2.5B-Q4_K_M");
        assert_eq!(a["talk-careful"], "Qwen3.6-35B-A3B-UD-IQ4_XS");
        assert_eq!(a["see"], "Qwen3.6-35B-A3B-UD-IQ4_XS");
        assert_eq!(a["quick"], "LFM3-1.7B-Q8_0");
    }

    #[test]
    fn a_voice_model_in_the_models_folder_is_not_a_talk_model() {
        use crate::gguf::tests::{kv_str, kv_u32, projector};
        // ZONOS3 Mini, outside voices/: its model file reads like a text model
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("ZONOS3-Mini-GGUF");
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = Vec::new();
        h.extend_from_slice(b"GGUF");
        h.extend_from_slice(&3u32.to_le_bytes());
        h.extend_from_slice(&0u64.to_le_bytes());
        h.extend_from_slice(&5u64.to_le_bytes());
        kv_str(&mut h, "general.architecture", "zonos3");
        kv_u32(&mut h, "zonos3.block_count", 24);
        kv_u32(&mut h, "zonos3.context_length", 4096);
        kv_u32(&mut h, "zonos3.attention.head_count_kv", 8);
        kv_u32(&mut h, "zonos3.attention.key_length", 128);
        let model = dir.join("ZONOS3-Mini-Q8_0.gguf");
        std::fs::write(&model, h).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&model)
            .unwrap()
            .set_len(200_000_000)
            .unwrap();
        std::fs::write(
            dir.join("mmproj-ZONOS3-Mini-F32.gguf"),
            projector(
                &[
                    ("general.architecture", Some("clip")),
                    ("clip.has_audio_encoder", None),
                    ("clip.audio.projector_type", Some("zonos3_spkenc")),
                    ("clip.has_gen_audio_encoder", None),
                ],
                &[],
            ),
        )
        .unwrap();
        assert!(crate::gguf::read_info(&model).is_some());
        let (m, _) = import(None, d.path(), &|p| p.exists());
        assert!(m.is_empty(), "{m:?}");
    }

    #[test]
    fn listen_is_the_transcription_model() {
        let a = default_aliases(MachineClass::Gpu4, &parse_preset(INI));
        assert_eq!(a["listen"], "cohere-transcribe-nano");
    }
}
