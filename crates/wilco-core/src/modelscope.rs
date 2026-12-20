//! Finding and fetching models on ModelScope (modelscope.cn): the same
//! search, pick and download as Hugging Face, through `hub`'s own logic.
//! Every name and path in a reply is untrusted: what is not plain is dropped.
use crate::hub::{self, Found, HubFile, Pick};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub const MS: &str = "https://www.modelscope.cn";

/// One part of an owner or model name: plain characters, never a dot-name.
fn plain(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_repo(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(o, n)| plain(o) && plain(n))
}

/// A file path inside a repo: no way out of its folder, no odd characters.
fn safe_path(p: &str) -> bool {
    p.len() <= 512
        && !p.is_empty()
        && p.split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".." && s.len() <= 255)
        && !p.contains('\\')
        && !crate::config::unsafe_text(p)
}

pub fn parse_search(json: &str) -> Result<Vec<Found>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let models = v["Data"]["Model"]["Models"]
        .as_array()
        .ok_or("ModelScope did not answer the search.")?;
    Ok(models
        .iter()
        .filter_map(|m| {
            let gguf = m["Libraries"]
                .as_array()?
                .iter()
                .any(|l| l.as_str() == Some("gguf"));
            let tasks: Vec<&str> = m["Tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["Name"].as_str())
                .collect();
            let talks = tasks.is_empty()
                || tasks
                    .iter()
                    .any(|t| matches!(*t, "text-generation" | "image-text-to-text" | "any-to-any"));
            let repo = format!("{}/{}", m["Path"].as_str()?, m["Name"].as_str()?);
            (gguf && talks && is_repo(&repo)).then(|| Found {
                repo,
                downloads: m["Downloads"].as_u64().unwrap_or(0),
                vision: tasks
                    .iter()
                    .any(|t| matches!(*t, "image-text-to-text" | "any-to-any")),
            })
        })
        .collect())
}

/// The `.gguf` files of a repo, and how many were left out for having no
/// published checksum: a download must always be checked.
fn read_tree(json: &str) -> Result<(Vec<HubFile>, usize), String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let files = v["Data"]["Files"]
        .as_array()
        .filter(|_| v["Code"] == 200)
        .ok_or("ModelScope has no file list for this model.")?;
    let mut unchecked = 0;
    let found = files
        .iter()
        .filter_map(|f| {
            let path = f["Path"].as_str()?;
            let size = f["Size"].as_u64().filter(|s| *s > 0)?;
            if f["Type"] != "blob" || !path.ends_with(".gguf") || !safe_path(path) {
                return None;
            }
            let sha = f["Sha256"].as_str().unwrap_or("").to_lowercase();
            if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                unchecked += 1;
                return None;
            }
            Some(HubFile {
                path: path.to_string(),
                size,
                sha256: sha,
            })
        })
        .collect();
    Ok((found, unchecked))
}

pub fn parse_tree(json: &str) -> Result<Vec<HubFile>, String> {
    read_tree(json).map(|(files, _)| files)
}

fn no_version(unchecked: usize) -> String {
    if unchecked > 0 {
        "This model's files carry no checksum, so Wilco will not download it.".into()
    } else {
        "This one has no version that runs here.".into()
    }
}

/// One result per model name, the most downloaded; the rest keep their order.
fn dedupe(found: Vec<Found>) -> Vec<Found> {
    let mut best: std::collections::HashMap<String, usize> = Default::default();
    for (i, f) in found.iter().enumerate() {
        let key = f.repo.rsplit('/').next().unwrap_or("").to_lowercase();
        let e = best.entry(key).or_insert(i);
        if f.downloads > found[*e].downloads {
            *e = i;
        }
    }
    let keep: std::collections::HashSet<usize> = best.into_values().collect();
    found
        .into_iter()
        .enumerate()
        .filter_map(|(i, f)| keep.contains(&i).then_some(f))
        .collect()
}

pub fn file_url(repo: &str, path: &str) -> String {
    let path: String = path
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("{MS}/models/{repo}/resolve/master/{path}")
}

fn answer(r: Result<ureq::Response, ureq::Error>) -> Result<String, String> {
    r.map_err(|e| format!("ModelScope did not answer: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())
}

/// Models to offer: what the person typed, or GGUF models by ModelScope's own order.
pub fn search(query: Option<&str>) -> Result<Vec<Found>, String> {
    let name: String = query
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .unwrap_or("GGUF")
        .chars()
        .take(100)
        .collect();
    let body = serde_json::json!({
        "PageSize": 30, "PageNumber": 1, "SortBy": "Default",
        "Target": "", "SingleCriterion": [], "Name": name,
    });
    let reply = answer(
        hub::fetcher()
            .put(&format!("{MS}/api/v1/dolphin/models"))
            .send_json(body),
    )?;
    Ok(dedupe(parse_search(&reply)?))
}

pub fn plan(repo: &str, vram: u64, ram: u64) -> Result<Pick, String> {
    if !is_repo(repo) {
        return Err(format!("\"{repo}\" is not a model name."));
    }
    let (files, unchecked) = read_tree(&answer(
        hub::fetcher()
            .get(&format!(
                "{MS}/api/v1/models/{repo}/repo/files?Recursive=true&Revision=master"
            ))
            .call(),
    )?)?;
    hub::pick(repo, &files, vram, ram).ok_or_else(|| no_version(unchecked))
}

pub fn download(
    pick: &Pick,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    hub::download_at(&|p| file_url(&pick.repo, p), pick, models_dir, on, stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = r#"{"Code":200,"Data":{"Model":{"Models":[
      {"Name":"Qwen3.5-9B-GGUF","Path":"unsloth","Downloads":350917,"Libraries":["gguf","pytorch"],"Tasks":[{"Name":"image-text-to-text"}]},
      {"Name":"Qwen3.8-27B-GGUF","Path":"unsloth","Downloads":964155,"Libraries":["gguf"],"Tasks":null},
      {"Name":"Whisper-GGUF","Path":"x","Downloads":5,"Libraries":["gguf"],"Tasks":[{"Name":"automatic-speech-recognition"}]},
      {"Name":"Qwen3-8B","Path":"Qwen","Downloads":9,"Libraries":["pytorch"],"Tasks":null}],"TotalCount":4}}}"#;

    #[test]
    fn search_keeps_gguf_models_you_can_talk_to() {
        let found = parse_search(SEARCH).unwrap();
        let repos: Vec<&str> = found.iter().map(|f| f.repo.as_str()).collect();
        assert_eq!(
            repos,
            ["unsloth/Qwen3.5-9B-GGUF", "unsloth/Qwen3.8-27B-GGUF"]
        );
        assert!(found[0].vision && !found[1].vision);
        assert_eq!(found[0].downloads, 350917);
    }

    #[test]
    fn search_drops_hostile_names() {
        let j = r#"{"Code":200,"Data":{"Model":{"Models":[
          {"Name":"<img src=x onerror=alert(1)>","Path":"a","Libraries":["gguf"],"Tasks":null},
          {"Name":"..","Path":"a","Libraries":["gguf"],"Tasks":null},
          {"Name":"ok","Path":"a/b","Libraries":["gguf"],"Tasks":null},
          {"Name":"fine","Path":"a","Libraries":["gguf"],"Tasks":null}]}}}"#;
        let found = parse_search(j).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].repo, "a/fine");
    }

    const SHA: &str = "f59d000000000000000000000000000000000000000000000000000000000fa8";

    #[test]
    fn reads_the_file_list() {
        let j = format!(
            r#"{{"Code":200,"Data":{{"Files":[
              {{"Name":".gitattributes","Path":".gitattributes","Size":1519,"Type":"blob"}},
              {{"Type":"tree","Path":"BF16"}},
              {{"Name":"Qwen3-4B-Q4_K_M.gguf","Path":"Qwen3-4B-Q4_K_M.gguf","Sha256":"{SHA}","Size":2497280256,"Type":"blob","IsLFS":true}}]}}}}"#
        );
        assert_eq!(
            parse_tree(&j).unwrap(),
            vec![hub::HubFile {
                path: "Qwen3-4B-Q4_K_M.gguf".into(),
                size: 2497280256,
                sha256: SHA.into()
            }]
        );
    }

    #[test]
    fn the_file_list_leaves_out_what_it_cannot_trust() {
        let f = |p: &str, sha: &str| {
            format!(r#"{{"Path":"{p}","Sha256":"{sha}","Size":5,"Type":"blob"}}"#)
        };
        let j = format!(
            r#"{{"Code":200,"Data":{{"Files":[{},{},{},{},{}]}}}}"#,
            f("../evil.gguf", SHA),
            f("/abs.gguf", SHA),
            f("a\\\\b.gguf", SHA),
            f("nosum.gguf", ""),
            f("sub/good.gguf", &SHA.to_uppercase()),
        );
        let files = parse_tree(&j).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "sub/good.gguf");
        assert_eq!(files[0].sha256, SHA);
    }

    #[test]
    fn a_refused_file_list_says_so_plainly() {
        let e = parse_tree(r#"{"Code":10990101004,"Message":"获取模型目录树失败"}"#).unwrap_err();
        assert_eq!(e, "ModelScope has no file list for this model.");
    }

    #[test]
    fn a_repo_must_be_owner_slash_name() {
        for r in ["../x", "a/b/c", "a b/c", "", "a/", "/b", "./x", "a/.."] {
            assert_eq!(
                plan(r, 0, 0),
                Err(format!("\"{r}\" is not a model name.")),
                "{r}"
            );
        }
    }

    #[test]
    fn file_url_uses_master() {
        assert_eq!(
            file_url("unsloth/Qwen3-4B-GGUF", "Qwen3-4B-Q4_K_M.gguf"),
            "https://www.modelscope.cn/models/unsloth/Qwen3-4B-GGUF/resolve/master/Qwen3-4B-Q4_K_M.gguf"
        );
        assert!(file_url("a/b", "s u/b#c?.gguf").ends_with("/master/s%20u/b%23c%3F.gguf"));
    }

    #[test]
    fn the_most_downloaded_of_a_name_is_kept() {
        let f = |repo: &str, downloads| hub::Found {
            repo: repo.into(),
            downloads,
            vision: false,
        };
        let out = dedupe(vec![
            f("unsloth/X", 5),
            f("a/Y", 1),
            f("Qwen/x", 900),
            f("b/Z", 2),
        ]);
        let repos: Vec<&str> = out.iter().map(|f| f.repo.as_str()).collect();
        assert_eq!(repos, ["a/Y", "Qwen/x", "b/Z"]);
    }

    #[test]
    fn a_file_with_no_size_is_left_out() {
        let j = format!(
            r#"{{"Code":200,"Data":{{"Files":[
              {{"Path":"empty.gguf","Sha256":"{SHA}","Size":0,"Type":"blob"}},
              {{"Path":"nosize.gguf","Sha256":"{SHA}","Type":"blob"}},
              {{"Path":"ok.gguf","Sha256":"{SHA}","Size":7,"Type":"blob"}}]}}}}"#
        );
        let files = parse_tree(&j).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "ok.gguf");
    }

    #[test]
    fn bidi_and_separators_are_not_a_safe_path() {
        for p in ["a\u{202e}b.gguf", "a\u{2028}b.gguf", "a\u{2067}b.gguf"] {
            assert!(!safe_path(p), "{p:?}");
        }
    }

    #[test]
    fn files_without_a_checksum_are_named_as_the_reason() {
        let j =
            r#"{"Code":200,"Data":{"Files":[{"Path":"m-Q4_K_M.gguf","Size":5,"Type":"blob"}]}}"#;
        assert_eq!(read_tree(j).unwrap(), (vec![], 1));
        assert_eq!(
            no_version(1),
            "This model's files carry no checksum, so Wilco will not download it."
        );
        assert_eq!(no_version(0), "This one has no version that runs here.");
    }

    #[test]
    #[ignore = "talks to modelscope.cn"]
    fn the_real_modelscope() {
        let found = search(Some("qwen3 gguf")).unwrap();
        assert!(!found.is_empty());
        match plan(&found[0].repo, 4 << 30, 16 << 30) {
            Ok(_) => {}
            Err(e) => assert!(e.contains("no version that runs here"), "{e}"),
        }
    }
}
