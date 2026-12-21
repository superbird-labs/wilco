use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub group: String,
    pub path: String,
    pub size_bytes: u64,
    pub mmproj_path: Option<String>,
}

pub(crate) fn collect_gguf(dir: &Path, out: &mut Vec<PathBuf>, depth: u8) {
    // folders that link back to themselves would multiply forever; models never sit this deep
    if depth > 8 {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_gguf(&p, out, depth + 1);
            } else if p.extension().and_then(|s| s.to_str()) == Some("gguf") {
                out.push(p);
            }
        }
    }
}

fn is_mmproj(p: &Path) -> bool {
    p.file_name()
        .and_then(|s| s.to_str())
        .map(|n| n.starts_with("mmproj"))
        .unwrap_or(false)
}

/// Draft and calibration files that ship beside models but are not models.
fn is_helper(p: &Path) -> bool {
    let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
    ["mtp-", "dflash-", "imatrix"]
        .iter()
        .any(|h| n.starts_with(h))
}

/// `name-00002-of-00003` -> ("name", 2); a whole file -> (stem, 1).
pub fn part_of(stem: &str) -> (&str, u32) {
    let mut it = stem.rsplitn(4, '-');
    if let (Some(n), Some("of"), Some(k), Some(base)) = (it.next(), it.next(), it.next(), it.next())
    {
        if n.len() == 5 && k.len() == 5 {
            if let (Ok(k), Ok(_)) = (k.parse::<u32>(), n.parse::<u32>()) {
                return (base, k);
            }
        }
    }
    (stem, 1)
}

// Smallest plausible quantized model. Filters out tokenizer/vocab test files
// (e.g. llama.cpp's bundled ggml-vocab-*.gguf, a few MB each).
const MIN_MODEL_BYTES: u64 = 100_000_000;

/// A model the catalog offers, at the size it has: small ones (the 85 MB transcriber) are real
/// models, whatever the floor for stray vocab files says.
fn is_catalog_file(p: &Path, size: u64) -> bool {
    let name = p.file_name().and_then(|n| n.to_str());
    crate::catalog::catalog()
        .iter()
        .flat_map(|e| &e.files)
        .any(|f| f.size == size && name == f.path.rsplit('/').next())
}

pub fn scan(root: &Path) -> Vec<Model> {
    let mut files = Vec::new();
    collect_gguf(root, &mut files, 0);
    // `<models>/image/` holds Draw's models and `<models>/voices/` Speak's: not talk models
    let (image, voices) = (root.join("image"), root.join("voices"));
    files.retain(|p| !p.starts_with(&image) && !p.starts_with(&voices));

    let mmprojs: Vec<&PathBuf> = files.iter().filter(|p| is_mmproj(p)).collect();

    files
        .iter()
        .filter(|p| !is_mmproj(p) && !is_helper(p))
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().to_string();
            let (base, part) = part_of(&stem);
            if part != 1 {
                return None; // later parts load with the first
            }
            // a model in parts weighs all its parts
            let size_bytes: u64 = files
                .iter()
                .filter(|q| q.parent() == p.parent())
                .filter(|q| {
                    q.file_stem()
                        .is_some_and(|s| part_of(&s.to_string_lossy()).0 == base)
                })
                .map(|q| std::fs::metadata(q).map(|m| m.len()).unwrap_or(0))
                .sum();
            if size_bytes < MIN_MODEL_BYTES && !is_catalog_file(p, size_bytes) {
                return None;
            }
            let id = base.to_string();
            let mmproj_path = mmprojs
                .iter()
                .find(|mm| mm.parent() == p.parent())
                .map(|mm| mm.to_string_lossy().to_string());
            // Models with an mmproj are vision models; group them together
            // regardless of which subdir they live in.
            let group = if mmproj_path.is_some() {
                "vision".to_string()
            } else {
                p.parent()
                    .and_then(|d| d.file_name())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "models".into())
            };
            Some(Model {
                id: id.clone(),
                name: id,
                group,
                path: p.to_string_lossy().to_string(),
                size_bytes,
                mmproj_path,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn a_folder_that_links_back_to_itself_ends() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("a")).unwrap();
        // two ways back double the folders to look at with every level
        std::os::unix::fs::symlink(d.path(), d.path().join("a/loop")).unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("a/again")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let root = d.path().to_path_buf();
        std::thread::spawn(move || tx.send(scan(&root).len()).unwrap());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)), Ok(0));
    }

    // Sparse file of `len` bytes (no real disk used), so we can simulate
    // model-sized files cheaply.
    fn make(p: &Path, len: u64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let f = fs::File::create(p).unwrap();
        f.set_len(len).unwrap();
    }

    #[test]
    fn scans_grouped_models_and_pairs_mmproj() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        make(&root.join("chat/Qwen3-4B-Q4_K_M.gguf"), 2_400_000_000);
        make(&root.join("vision/MiniCPM-V-4.6-Q4_K_M.gguf"), 530_000_000);
        make(
            &root.join("vision/mmproj-MiniCPM-V-4.6-Q8_0.gguf"),
            730_000_000,
        );
        make(&root.join("vision/notes.txt"), 3);

        let mut models = scan(root);
        models.sort_by(|a, b| a.id.cmp(&b.id));

        assert_eq!(models.len(), 2);
        let chat = models.iter().find(|m| m.group == "chat").unwrap();
        assert_eq!(chat.id, "Qwen3-4B-Q4_K_M");
        assert_eq!(chat.size_bytes, 2_400_000_000);
        assert_eq!(chat.mmproj_path, None);

        let vision = models.iter().find(|m| m.group == "vision").unwrap();
        assert!(vision
            .mmproj_path
            .as_ref()
            .unwrap()
            .ends_with("mmproj-MiniCPM-V-4.6-Q8_0.gguf"));
    }

    #[test]
    fn reads_part_names() {
        assert_eq!(part_of("Q-UD-Q4_K_M-00002-of-00003"), ("Q-UD-Q4_K_M", 2));
        assert_eq!(part_of("Qwen3-4B-Q4_K_M"), ("Qwen3-4B-Q4_K_M", 1));
        assert_eq!(part_of("weird-1-of-2"), ("weird-1-of-2", 1));
    }

    #[test]
    fn skips_tiny_vocab_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        make(&root.join("chat/Qwen3-4B-Q4_K_M.gguf"), 2_400_000_000);
        make(&root.join("ggml-vocab-llama-bpe.gguf"), 7_500_000);
        make(&root.join("ggml-vocab-gpt-2.gguf"), 1_500_000);

        let models = scan(root);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "Qwen3-4B-Q4_K_M");
    }

    #[test]
    fn a_model_in_parts_is_one_model_and_helpers_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Qwen4-35B-A3B-GGUF");
        make(
            &root.join("Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf"),
            2_300_000_000,
        );
        make(
            &root.join("Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf"),
            1_100_000_000,
        );
        make(&root.join("mtp-Qwen4-35B-A3B-Q4_K.gguf"), 1_500_000_000);
        make(&root.join("dflash-Qwen4-35B-A3B-Q4_K_M.gguf"), 240_000_000);
        make(&root.join("mmproj-BF16.gguf"), 900_000_000);

        let models = scan(dir.path());
        assert_eq!(models.len(), 1, "{models:?}");
        assert_eq!(models[0].id, "Qwen4-35B-A3B-UD-Q4_K_M");
        assert!(models[0].path.ends_with("-00001-of-00002.gguf"));
        assert_eq!(models[0].size_bytes, 3_400_000_000);
        assert!(models[0].mmproj_path.is_some());
    }

    #[test]
    fn the_drawing_models_folder_is_not_talk_models() {
        let d = tempfile::tempdir().unwrap();
        let big = |p: &str| {
            let f = std::fs::File::create(d.path().join(p)).unwrap();
            f.set_len(100_000_001).unwrap(); // sparse: no real 100 MB written
        };
        std::fs::create_dir_all(d.path().join("image")).unwrap();
        big("image/Qwen3VL-4B-Instruct-Q4_K_M.gguf");
        big("talk-Q4_K_M.gguf");
        let ids: Vec<String> = scan(d.path()).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["talk-Q4_K_M"]);
    }

    #[test]
    fn the_voices_folder_is_not_talk_models() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("voices/Kokoro-82M-GGUF")).unwrap();
        let f =
            std::fs::File::create(d.path().join("voices/Kokoro-82M-GGUF/big-voice.gguf")).unwrap();
        f.set_len(100_000_001).unwrap();
        assert!(scan(d.path()).is_empty());
    }
}
