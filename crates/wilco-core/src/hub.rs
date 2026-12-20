//! Finding and fetching models on Hugging Face: search, pick the file that
//! suits this computer, and download it with its published checksum checked.
//! Only runs when the person asks; sends no token and nothing about them.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const GIB: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    pub repo: String,
    pub downloads: u64,
    /// Takes pictures as well as text.
    pub vision: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HubFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Fit {
    /// Fits on the graphics card with room to spare.
    Fast,
    /// Runs from the computer's memory: works, more slowly.
    Slower,
    TooBig,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pick {
    pub repo: String,
    /// The version chosen, e.g. "Q4_K_M".
    pub quant: String,
    /// The model (all its parts), then the vision file if there is one.
    pub files: Vec<HubFile>,
    pub size: u64,
    pub fit: Fit,
}

pub(crate) const HUB: &str = "https://huggingface.co";
/// Preferred versions, best first: 4-bit keeps most of the quality at a quarter of the size.
const PREFS: &[&str] = &[
    "Q4_K_M", "Q4_K_XL", "Q4_K_S", "IQ4_XS", "IQ4_NL", "Q4_0", "Q5_K_M", "Q5_K_S", "Q6_K", "Q8_0",
    "Q3_K_M", "Q3_K_XL",
];

fn get(url: &str) -> Result<String, String> {
    ureq::get(url)
        .set("User-Agent", "wilco")
        .call()
        .map_err(|e| format!("Hugging Face did not answer: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())
}

pub fn parse_search(json: &str) -> Result<Vec<Found>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let tag = m["pipeline_tag"].as_str();
            // only what you can talk to, for now; pictures, voice and speech come later
            if !matches!(
                tag,
                None | Some("text-generation" | "image-text-to-text" | "any-to-any")
            ) {
                return None;
            }
            Some(Found {
                repo: m["id"].as_str()?.to_string(),
                downloads: m["downloads"].as_u64().unwrap_or(0),
                vision: matches!(tag, Some("image-text-to-text" | "any-to-any")),
            })
        })
        .collect())
}

pub fn parse_tree(json: &str) -> Result<Vec<HubFile>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let path = f["path"].as_str()?;
            (f["type"] == "file" && path.ends_with(".gguf")).then(|| HubFile {
                path: path.to_string(),
                size: f["size"].as_u64().unwrap_or(0),
                sha256: f["lfs"]["oid"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect())
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn fit(size: u64, vram: u64, ram: u64) -> Fit {
    if vram > 0 && size + GIB <= vram {
        Fit::Fast
    } else if size + 4 * GIB <= ram {
        Fit::Slower
    } else {
        Fit::TooBig
    }
}

/// The best version of the model for this computer, in all its parts, plus
/// the smallest vision file when the repo has one.
pub fn pick(repo: &str, files: &[HubFile], vram: u64, ram: u64) -> Option<Pick> {
    let stem = |f: &HubFile| base_name(&f.path).trim_end_matches(".gguf").to_string();
    let models: Vec<&HubFile> = files
        .iter()
        .filter(|f| {
            let n = base_name(&f.path);
            !["mmproj", "mtp-", "dflash-", "imatrix"]
                .iter()
                .any(|h| n.starts_with(h))
        })
        .collect();
    let (quant, first) = PREFS.iter().find_map(|q| {
        models
            .iter()
            .filter(|f| {
                let s = stem(f);
                let (base, part) = crate::scanner::part_of(&s);
                part == 1 && base.to_uppercase().ends_with(q)
            })
            .min_by_key(|f| f.size)
            .map(|f| (*q, *f))
    })?;
    let first_stem = stem(first);
    let (base, _) = crate::scanner::part_of(&first_stem);
    let dir = first.path.rsplit_once('/').map(|(d, _)| d);
    let mut chosen: Vec<HubFile> = models
        .iter()
        .filter(|f| {
            f.path.rsplit_once('/').map(|(d, _)| d) == dir
                && crate::scanner::part_of(&stem(f)).0 == base
        })
        .map(|f| (*f).clone())
        .collect();
    chosen.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(mm) = files
        .iter()
        .filter(|f| base_name(&f.path).starts_with("mmproj"))
        .min_by_key(|f| f.size)
    {
        chosen.push(mm.clone());
    }
    let size = chosen.iter().map(|f| f.size).sum();
    Some(Pick {
        repo: repo.to_string(),
        quant: dir.map_or(quant.to_string(), str::to_string),
        files: chosen,
        size,
        fit: fit(size, vram, ram),
    })
}

/// Models to offer: what the person typed, or what trusted publishers are
/// putting out right now.
pub fn search(query: Option<&str>) -> Result<Vec<Found>, String> {
    let api = format!("{HUB}/api/models?filter=gguf&direction=-1&limit=30");
    let mut found = match query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => {
            let q: String = q
                .bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect();
            parse_search(&get(&format!("{api}&sort=downloads&search={q}"))?)?
        }
        None => {
            let mut all = vec![];
            for who in ["ggml-org", "unsloth"] {
                all.extend(parse_search(&get(&format!(
                    "{api}&sort=trendingScore&author={who}"
                ))?)?);
            }
            all
        }
    };
    // the same model from two publishers: keep the first
    let mut seen = std::collections::HashSet::new();
    found.retain(|f| seen.insert(base_name(&f.repo).to_lowercase()));
    Ok(found)
}

pub fn plan(repo: &str, vram: u64, ram: u64) -> Result<Pick, String> {
    let files = parse_tree(&get(&format!(
        "{HUB}/api/models/{repo}/tree/main?recursive=true"
    ))?)?;
    pick(repo, &files, vram, ram)
        .ok_or_else(|| "This one has no version that runs here.".to_string())
}

/// The models folder must be a known, absolute place: never write relative to wherever Wilco started.
pub fn check_dir(dir: &Path) -> Result<(), String> {
    if dir.is_absolute() {
        Ok(())
    } else {
        Err("Wilco is not ready to get models yet. Try again in a moment.".into())
    }
}

pub fn download(
    pick: &Pick,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    download_from(HUB, pick, models_dir, on, stop)
}

/// Fetches every file into `<models>/<repo name>/` with [`fetch`]. Returns
/// the model's first file. Files already there at the right size are kept.
pub fn download_from(
    base: &str,
    pick: &Pick,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    download_at(
        &|p| format!("{base}/{}/resolve/main/{p}", pick.repo),
        pick,
        models_dir,
        on,
        stop,
    )
}

/// [`download_from`] for any host: `file_url` turns a `HubFile.path` into its address.
pub fn download_at(
    file_url: &dyn Fn(&str) -> String,
    pick: &Pick,
    models_dir: &Path,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    check_dir(models_dir)?;
    let name = base_name(&pick.repo);
    let named = |n: &str| !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\\']);
    if !named(name) || !pick.files.iter().all(|f| named(base_name(&f.path))) {
        return Err(format!("\"{}\" is not a model name.", pick.repo));
    }
    let dir = models_dir.join(name);
    // a file of that name that is not this download is the user's: never replace it
    for f in &pick.files {
        let dest = dir.join(base_name(&f.path));
        if std::fs::metadata(&dest).is_ok_and(|m| m.len() != f.size) {
            return Err(format!(
                "{} is already in {} and is a different file. Nothing was changed.",
                base_name(&f.path),
                dir.display()
            ));
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    let mut done = 0u64;
    for f in &pick.files {
        if stop.load(Ordering::SeqCst) {
            return Err("Stopped.".into());
        }
        let dest = dir.join(base_name(&f.path));
        if std::fs::metadata(&dest).is_ok_and(|m| m.len() == f.size) {
            done += f.size;
            on(done, pick.size);
            continue;
        }
        fetch(
            &file_url(&f.path),
            f.size,
            Some(&f.sha256),
            &dest,
            &mut done,
            pick.size,
            on,
            stop,
        )?;
    }
    Ok(dir.join(base_name(&pick.files[0].path)))
}

/// How long a download may send nothing before it is given up (the part is kept).
#[cfg(not(test))]
pub(crate) const STALL: std::time::Duration = std::time::Duration::from_secs(60);
#[cfg(test)]
pub(crate) const STALL: std::time::Duration = std::time::Duration::from_secs(1);

pub(crate) fn fetcher() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(STALL)
        .user_agent("wilco")
        .build()
}

/// The files being fetched right now: two fetches of one file would share its `.part`.
static FETCHING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static FETCHED: std::sync::Condvar = std::sync::Condvar::new();

pub(crate) struct Claim(PathBuf);

/// Waits until nobody else fetches `dest`, then holds it until dropped.
pub(crate) fn claim(dest: &Path) -> Claim {
    let mut f = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
    while f.iter().any(|p| p == dest) {
        f = FETCHED.wait(f).unwrap_or_else(|e| e.into_inner());
    }
    f.push(dest.to_path_buf());
    Claim(dest.to_path_buf())
}

impl Drop for Claim {
    fn drop(&mut self) {
        FETCHING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| p != &self.0);
        FETCHED.notify_all();
    }
}

/// Fetches `url` to `dest` through `<dest>.part`, carrying on from a part an
/// earlier try left behind. The part becomes `dest` only when its SHA-256
/// matches; a damaged one is removed, a stopped or broken-off one is kept for
/// the next try. `None` means the host published no checksum: the bytes are
/// kept unchecked. `done` counts bytes of a larger download of `total`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch(
    url: &str,
    size: u64,
    sha256: Option<&str>,
    dest: &Path,
    done: &mut u64,
    total: u64,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    fetch_with(None, url, size, sha256, dest, done, total, on, stop)
}

/// [`fetch`] through the given agent (a link's pinned, redirect-free one);
/// whatever agent it is, a redirect that is still unfollowed is an error.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_with(
    agent: Option<&ureq::Agent>,
    url: &str,
    size: u64,
    sha256: Option<&str>,
    dest: &Path,
    done: &mut u64,
    total: u64,
    on: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    let agent = || agent.cloned().unwrap_or_else(fetcher);
    let sent_away = |part: &Path, have: u64| {
        if have == 0 {
            let _ = std::fs::remove_file(part);
        }
        "The download was sent somewhere else, so Wilco stopped.".to_string()
    };
    let _one = claim(dest);
    // fetched whole by the one this waited for (it is renamed into place only once checked)
    if std::fs::metadata(dest).is_ok_and(|m| m.len() == size) {
        *done += size;
        on(*done, total);
        return Ok(());
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    if sha256.is_none() {
        // unverified bytes are never carried on from or promoted
        let _ = std::fs::remove_file(&part);
    }
    let mut have = std::fs::metadata(&part).map_or(0, |m| m.len());
    if have > size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&part)
        .map_err(|e| format!("Could not write {}: {e}", part.display()))?;
    let mut hash = Sha256::new();
    if have > 0 {
        let mut old = std::fs::File::open(&part).map_err(|e| e.to_string())?;
        std::io::copy(&mut (&mut old).take(have), &mut hash).map_err(|e| e.to_string())?;
    }
    *done += have;
    on(*done, total);
    if have < size {
        let mut req = agent().get(url);
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        let mut resp = req
            .call()
            .map_err(|e| format!("The download failed: {e}"))?;
        if (300..400).contains(&resp.status()) {
            return Err(sent_away(&part, have));
        }
        let starts = resp
            .header("Content-Range")
            .and_then(|r| r.strip_prefix("bytes "))
            .and_then(|r| r.split('-').next())
            .and_then(|n| n.parse::<u64>().ok());
        if have > 0 && !(resp.status() == 206 && starts == Some(have)) {
            if resp.status() == 206 {
                // a piece from somewhere else: close it, then ask for the whole file instead
                drop(resp);
                resp = agent()
                    .get(url)
                    .call()
                    .map_err(|e| format!("The download failed: {e}"))?;
                if (300..400).contains(&resp.status()) {
                    return Err(sent_away(&part, 0));
                }
            }
            // the whole file comes again: start the part over. Reopened, not set_len: Windows
            // refuses to cut a file opened only to append to
            drop(out);
            out = std::fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&part)
                .map_err(|e| format!("Could not write {}: {e}", part.display()))?;
            hash = Sha256::new();
            *done -= have;
            have = 0;
        }
        // never read past the size: a hostile host cannot fill the disk
        let mut body = resp.into_reader().take(size - have);
        let (mut buf, mut since) = (vec![0u8; 1 << 16], 0u64);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err("Stopped.".to_string());
            }
            let n = body.read(&mut buf).map_err(|e| match e.kind() {
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => format!(
                    "The download stalled: nothing came for {} seconds. Try again, it carries on from where it stopped.",
                    STALL.as_secs()
                ),
                _ => format!("The download broke off: {e}"),
            })?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("Could not write the model: {e}"))?;
            hash.update(&buf[..n]);
            *done += n as u64;
            since += n as u64;
            if since >= 1 << 20 {
                on(*done, total);
                since = 0;
            }
        }
        // nothing checks an unchecked body, so one longer than its size is refused
        if sha256.is_none() && body.get_mut().read(&mut [0u8; 1]).is_ok_and(|n| n > 0) {
            drop(out);
            let _ = std::fs::remove_file(&part);
            let name = dest.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("The download of {name} was damaged. Try again."));
        }
    }
    let got: String = hash.finalize().iter().map(|x| format!("{x:02x}")).collect();
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let whole = out.metadata().map_err(|e| e.to_string())?.len() == size;
    let synced = out.sync_all();
    // closed before it is removed, linked or renamed, as Windows needs
    drop(out);
    if !whole || sha256.is_some_and(|s| got != s) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The download of {name} was damaged. Try again."));
    }
    synced.map_err(|e| e.to_string())?;
    // a link fails if a file appeared at dest during the download, where rename would replace it
    match std::fs::hard_link(&part, dest) {
        Ok(()) => {
            let _ = std::fs::remove_file(&part);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!(
                "{} is already there. Nothing was changed.",
                dest.display()
            ));
        }
        // a disk that cannot link (FAT, some network mounts)
        Err(_) => std::fs::rename(&part, dest).map_err(|e| e.to_string())?,
    }
    on(*done, total);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, gb: f64) -> HubFile {
        HubFile {
            path: path.into(),
            size: (gb * GIB as f64) as u64,
            sha256: "x".into(),
        }
    }

    #[test]
    fn the_models_folder_must_be_a_whole_path_on_this_os() {
        assert!(check_dir(Path::new("")).is_err());
        assert!(check_dir(Path::new("models")).is_err());
        assert!(check_dir(&std::env::temp_dir().join("Ana Maria").join("models")).is_ok());
        // on Windows a path without its drive still depends on where Wilco started
        #[cfg(windows)]
        {
            assert!(check_dir(Path::new(r"C:\Users\Ana Maria\models")).is_ok());
            assert!(check_dir(Path::new(r"\models")).is_err());
        }
    }

    #[test]
    fn a_second_fetch_of_the_same_file_waits_and_takes_the_first_ones_file() {
        // Read aloud's first Kokoro and "Get Kokoro" at once: one download, the other waits
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("voice.gguf");
        let held = claim(&dest);
        let dest2 = dest.clone();
        let second = std::thread::spawn(move || {
            let mut done = 0;
            fetch(
                "http://127.0.0.1:9/nothing",
                4,
                Some("x"),
                &dest2,
                &mut done,
                4,
                &mut |_, _| {},
                &AtomicBool::new(false),
            )
            .map(|_| done)
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(&dest, b"good").unwrap();
        drop(held);
        assert_eq!(second.join().unwrap(), Ok(4));
    }

    #[test]
    fn search_keeps_models_you_can_talk_to() {
        let json = r#"[
          {"id":"ggml-org/gemma-4-E4B-it-GGUF","downloads":900,"pipeline_tag":"any-to-any"},
          {"id":"unsloth/Qwen3.5-4B-GGUF","downloads":500,"pipeline_tag":"image-text-to-text"},
          {"id":"ggml-org/Qwen3-Coder-30B-A3B-Instruct-GGUF","downloads":300,"pipeline_tag":"text-generation"},
          {"id":"ggml-org/cohere-transcribe-2.0-GGUF","downloads":800,"pipeline_tag":"automatic-speech-recognition"},
          {"id":"unsloth/Qwen-Image-2.1-Turbo-GGUF","downloads":700,"pipeline_tag":"text-to-image"},
          {"id":"x/no-tag-GGUF","downloads":1}
        ]"#;
        let found = parse_search(json).unwrap();
        let repos: Vec<&str> = found.iter().map(|f| f.repo.as_str()).collect();
        assert_eq!(
            repos,
            [
                "ggml-org/gemma-4-E4B-it-GGUF",
                "unsloth/Qwen3.5-4B-GGUF",
                "ggml-org/Qwen3-Coder-30B-A3B-Instruct-GGUF",
                "x/no-tag-GGUF"
            ]
        );
        assert!(found[1].vision && !found[2].vision);
    }

    #[test]
    fn reads_the_file_list() {
        let json = r#"[
          {"type":"directory","path":"BF16","size":0},
          {"type":"file","path":"README.md","size":16223},
          {"type":"file","path":"gemma-4-E4B-it-Q4_0.gguf","size":4590807392,"lfs":{"oid":"a555b900214b477d","size":4590807392}}
        ]"#;
        assert_eq!(
            parse_tree(json).unwrap(),
            vec![HubFile {
                path: "gemma-4-E4B-it-Q4_0.gguf".into(),
                size: 4590807392,
                sha256: "a555b900214b477d".into()
            }]
        );
    }

    #[test]
    fn picks_the_4_bit_model_in_all_its_parts_and_the_small_vision_file() {
        let files = vec![
            f("BF16/Q-BF16-00001-of-00002.gguf", 30.0),
            f("BF16/Q-BF16-00002-of-00002.gguf", 30.0),
            f("UD-Q4_K_M/Q-UD-Q4_K_M-00001-of-00002.gguf", 2.0),
            f("UD-Q4_K_M/Q-UD-Q4_K_M-00002-of-00002.gguf", 1.0),
            f("Q8_0/Q-Q8_0.gguf", 6.0),
            f("MTP/mtp-Q-Q4_K.gguf", 1.5),
            f("imatrix_unsloth.gguf_file", 0.4),
            f("mmproj-BF16.gguf", 0.9),
            f("mmproj-Q8_0.gguf", 0.5),
        ];
        let p = pick("u/Q-GGUF", &files, 4 * GIB, 31 * GIB).unwrap();
        assert_eq!(p.quant, "UD-Q4_K_M");
        let paths: Vec<&str> = p.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "UD-Q4_K_M/Q-UD-Q4_K_M-00001-of-00002.gguf",
                "UD-Q4_K_M/Q-UD-Q4_K_M-00002-of-00002.gguf",
                "mmproj-Q8_0.gguf"
            ]
        );
        assert_eq!(p.size, p.files.iter().map(|f| f.size).sum::<u64>());
        assert_eq!(p.fit, Fit::Slower);
    }

    #[test]
    fn prefers_q4_k_m_then_falls_back() {
        let only = |names: &[&str]| {
            pick(
                "a/b",
                &names.iter().map(|n| f(n, 1.0)).collect::<Vec<_>>(),
                8 * GIB,
                16 * GIB,
            )
            .map(|p| p.quant)
        };
        assert_eq!(
            only(&["m-Q8_0.gguf", "m-Q4_K_M.gguf", "m-Q4_K_S.gguf"]).as_deref(),
            Some("Q4_K_M")
        );
        assert_eq!(
            only(&["m-Q8_0.gguf", "m-Q4_0.gguf"]).as_deref(),
            Some("Q4_0")
        );
        assert_eq!(only(&["m-Q8_0.gguf"]).as_deref(), Some("Q8_0"));
        assert_eq!(only(&["README.gguf_file", "mmproj-F16.gguf"]), None);
    }

    #[test]
    fn fit_compares_with_the_card_and_memory() {
        assert_eq!(fit(2 * GIB, 4 * GIB, 31 * GIB), Fit::Fast);
        assert_eq!(fit(3 * GIB + GIB / 2, 4 * GIB, 31 * GIB), Fit::Slower);
        assert_eq!(fit(20 * GIB, 0, 31 * GIB), Fit::Slower);
        assert_eq!(fit(40 * GIB, 4 * GIB, 31 * GIB), Fit::TooBig);
    }

    /// A fake hub serving `body` for every request.
    fn serve(body: &'static [u8]) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(body);
            }
        });
        base
    }

    fn fetch_to(
        base: &str,
        sha256: Option<&str>,
        dest: &Path,
        body_len: u64,
    ) -> Result<(), String> {
        let mut done = 0;
        fetch(
            &format!("{base}/f.gguf"),
            body_len,
            sha256,
            dest,
            &mut done,
            body_len,
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn fetch_without_a_published_checksum_keeps_the_bytes() {
        let b = fake::body(4096);
        let hub = fake::Hub::start(b, None, true);
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("m.gguf");
        fetch_to(&hub.base, None, &dest, 4096).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b);
    }

    #[test]
    fn an_empty_checksum_is_still_damaged() {
        let hub = fake::Hub::start(fake::body(4096), None, true);
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("m.gguf");
        let err = fetch_to(&hub.base, Some(""), &dest, 4096).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert!(!dest.exists());
        assert!(!d.path().join("m.gguf.part").exists());
    }

    #[test]
    fn download_at_asks_the_given_address() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = l.incoming().next().unwrap().unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd"
            );
        });
        let mut p = small_pick("u/m", b"abcd");
        p.files[0].path = "sub/small-Q4_K_M.gguf".into();
        let d = tempfile::tempdir().unwrap();
        let out = download_at(
            &|p| format!("{base}/models/u/m/resolve/master/{p}"),
            &p,
            d.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(out.ends_with("m/small-Q4_K_M.gguf"));
        let line = rx.recv().unwrap();
        assert!(
            line.starts_with("GET /models/u/m/resolve/master/sub/small-Q4_K_M.gguf "),
            "{line}"
        );
    }

    #[test]
    fn an_unchecked_short_body_is_refused_and_leaves_nothing() {
        let hub = fake::Hub::start(fake::body(2048), None, true);
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("m.gguf");
        let err = fetch_to(&hub.base, None, &dest, 4096).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert!(!dest.exists());
        assert!(!d.path().join("m.gguf.part").exists());
    }

    #[test]
    fn a_body_longer_than_its_size_is_never_written_past_it() {
        let b = fake::body(8192);
        for sum in [None, Some(sha(&b[..4096]))] {
            let hub = fake::Hub::start(b, None, true);
            let d = tempfile::tempdir().unwrap();
            let dest = d.path().join("m.gguf");
            let r = fetch_to(&hub.base, sum.as_deref(), &dest, 4096);
            if sum.is_none() {
                let err = r.clone().unwrap_err();
                assert!(err.contains("damaged"), "{err}");
                assert!(!dest.exists());
                assert!(!d.path().join("m.gguf.part").exists());
            } else if r.is_ok() {
                assert_eq!(std::fs::read(&dest).unwrap(), &b[..4096]);
            }
            let part = d.path().join("m.gguf.part");
            for p in [&dest, &part] {
                assert!(std::fs::metadata(p).map_or(0, |m| m.len()) <= 4096);
            }
        }
    }

    #[test]
    fn an_unchecked_stale_part_is_not_promoted() {
        let b = fake::body(4096);
        let hub = fake::Hub::start(b, None, true);
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("m.gguf");
        std::fs::write(d.path().join("m.gguf.part"), vec![0xFFu8; 4096]).unwrap();
        fetch_to(&hub.base, None, &dest, 4096).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        assert_eq!(hub.ranges(), vec![""]);
    }

    fn sha(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    #[test]
    fn download_checks_the_checksum_and_reports_progress() {
        const BODY: &[u8] = b"pretend this is a model";
        let base = serve(BODY);
        let dir = tempfile::tempdir().unwrap();
        let p = Pick {
            repo: "u/Small-GGUF".into(),
            quant: "Q4_K_M".into(),
            files: vec![HubFile {
                path: "sub/small-Q4_K_M.gguf".into(),
                size: BODY.len() as u64,
                sha256: sha(BODY),
            }],
            size: BODY.len() as u64,
            fit: Fit::Fast,
        };
        let mut seen = vec![];
        let out = download_from(
            &base,
            &p,
            dir.path(),
            &mut |done, total| seen.push((done, total)),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(out, dir.path().join("Small-GGUF/small-Q4_K_M.gguf"));
        assert_eq!(std::fs::read(&out).unwrap(), BODY);
        assert_eq!(seen.last(), Some(&(BODY.len() as u64, BODY.len() as u64)));

        let mut bad = p.clone();
        bad.repo = "u/Bad-GGUF".into();
        bad.files[0].sha256 = sha(b"something else");
        let err = download_from(
            &base,
            &bad,
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        let left: Vec<_> = std::fs::read_dir(dir.path().join("Bad-GGUF"))
            .unwrap()
            .collect();
        assert!(
            left.is_empty(),
            "a damaged download must not stay: {left:?}"
        );

        let stopped = download_from(
            &base,
            &bad,
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(true),
        )
        .unwrap_err();
        assert_eq!(stopped, "Stopped.");
    }

    fn small_pick(repo: &str, body: &[u8]) -> Pick {
        Pick {
            repo: repo.into(),
            quant: "Q4_K_M".into(),
            files: vec![HubFile {
                path: "small-Q4_K_M.gguf".into(),
                size: body.len() as u64,
                sha256: sha(body),
            }],
            size: body.len() as u64,
            fit: Fit::Fast,
        }
    }

    #[test]
    fn a_part_left_behind_is_carried_on_with_a_range() {
        let body = fake::body(3 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("Small-GGUF");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("small-Q4_K_M.gguf.part"), &body[..1000]).unwrap();
        let mut seen = vec![];
        let out = download_from(
            &hub.base,
            &small_pick("u/Small-GGUF", body),
            dir.path(),
            &mut |done, _| seen.push(done),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
        assert_eq!(hub.ranges(), ["bytes=1000-"]);
        assert_eq!(seen.first(), Some(&1000));
        assert_eq!(seen.last(), Some(&(body.len() as u64)));
        assert!(!d.join("small-Q4_K_M.gguf.part").exists());
    }

    #[test]
    fn a_broken_off_download_keeps_its_part_and_the_next_try_finishes_it() {
        let body = fake::body(3 << 20);
        let hub = fake::Hub::start(body, Some(1 << 20), true);
        let dir = tempfile::tempdir().unwrap();
        let p = small_pick("u/Small-GGUF", body);
        let no = AtomicBool::new(false);
        let err = download_from(&hub.base, &p, dir.path(), &mut |_, _| {}, &no).unwrap_err();
        assert!(err.contains("broke off"), "{err}");
        let part = dir.path().join("Small-GGUF/small-Q4_K_M.gguf.part");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 1 << 20);
        let out = download_from(&hub.base, &p, dir.path(), &mut |_, _| {}, &no).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
        assert_eq!(hub.ranges(), ["", "bytes=1048576-"]);
    }

    #[test]
    fn a_stalled_download_gives_up_plainly_and_keeps_its_part() {
        let body = fake::body(3 << 20);
        // sends 1 MB, then holds the line open and sends nothing more
        let hub = fake::Hub::stalling(body, 1 << 20);
        let dir = tempfile::tempdir().unwrap();
        let p = small_pick("u/Small-GGUF", body);
        let no = AtomicBool::new(false);
        let t = std::time::Instant::now();
        let err = download_from(&hub.base, &p, dir.path(), &mut |_, _| {}, &no).unwrap_err();
        assert!(
            t.elapsed() < std::time::Duration::from_secs(8),
            "{:?}",
            t.elapsed()
        );
        assert!(err.contains("stalled"), "{err}");
        let part = dir.path().join("Small-GGUF/small-Q4_K_M.gguf.part");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 1 << 20);
        let out = download_from(&hub.base, &p, dir.path(), &mut |_, _| {}, &no).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
    }

    #[test]
    fn stop_keeps_the_part_for_later() {
        let body = fake::body(3 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let p = small_pick("u/Small-GGUF", body);
        let stop = AtomicBool::new(false);
        let err = download_from(
            &hub.base,
            &p,
            dir.path(),
            &mut |done, _| {
                if done >= 1 << 20 {
                    stop.store(true, Ordering::SeqCst)
                }
            },
            &stop,
        )
        .unwrap_err();
        assert_eq!(err, "Stopped.");
        let d = dir.path().join("Small-GGUF");
        assert!(!d.join("small-Q4_K_M.gguf").exists());
        let kept = std::fs::metadata(d.join("small-Q4_K_M.gguf.part"))
            .unwrap()
            .len();
        assert!(kept >= 1 << 20 && kept < body.len() as u64, "{kept}");
        let out = download_from(
            &hub.base,
            &p,
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
        assert_eq!(hub.ranges()[1], format!("bytes={kept}-"));
    }

    #[test]
    fn a_server_that_ignores_the_range_starts_the_file_over() {
        let body = fake::body(1 << 20);
        let hub = fake::Hub::start(body, None, false);
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("Small-GGUF");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("small-Q4_K_M.gguf.part"), b"not the start of it").unwrap();
        let out = download_from(
            &hub.base,
            &small_pick("u/Small-GGUF", body),
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
    }

    #[test]
    fn a_reply_that_starts_somewhere_else_keeps_the_download_right() {
        let body = fake::body(1 << 20);
        let hub = fake::Hub::lying(body);
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("Small-GGUF");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("small-Q4_K_M.gguf.part"), &body[..1000]).unwrap();
        let out = download_from(
            &hub.base,
            &small_pick("u/Small-GGUF", body),
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), body);
    }

    #[test]
    fn a_damaged_part_is_refused_and_removed() {
        let body = fake::body(1 << 20);
        let hub = fake::Hub::start(body, None, true);
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("Small-GGUF");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("small-Q4_K_M.gguf.part"), b"not the start of it").unwrap();
        let err = download_from(
            &hub.base,
            &small_pick("u/Small-GGUF", body),
            dir.path(),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
    }

    #[test]
    fn a_file_already_there_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("models/m-GGUF/m-Q4_K_M.gguf");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, b"the user's own build").unwrap();
        let p = Pick {
            repo: "u/m-GGUF".into(),
            quant: "Q4_K_M".into(),
            files: vec![f("m-Q4_K_M.gguf", 1.0)],
            size: 1 << 30,
            fit: Fit::Fast,
        };
        let err = download_from(
            "http://127.0.0.1:9",
            &p,
            &dir.path().join("models"),
            &mut |_, _| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.contains("already"), "{err}");
        assert_eq!(std::fs::read(&mine).unwrap(), b"the user's own build");
    }

    #[test]
    fn a_repo_name_cannot_leave_the_models_folder() {
        let dir = tempfile::tempdir().unwrap();
        for repo in ["u/..", "..", "u/.hidden", "", "u/"] {
            let p = Pick {
                repo: repo.into(),
                quant: "Q4_K_M".into(),
                files: vec![f("m-Q4_K_M.gguf", 0.0)],
                size: 0,
                fit: Fit::Fast,
            };
            let err = download_from(
                "http://127.0.0.1:9",
                &p,
                &dir.path().join("models"),
                &mut |_, _| {},
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert!(err.contains("not a model name"), "{repo}: {err}");
        }
        assert!(
            !dir.path().join("models").exists()
                || std::fs::read_dir(dir.path().join("models"))
                    .unwrap()
                    .next()
                    .is_none()
        );
    }

    #[test]
    #[ignore = "talks to huggingface.co"]
    fn the_real_hub() {
        let found = search(None).unwrap();
        assert!(found.len() >= 5, "{found:?}");
        for f in found.iter().take(8) {
            match plan(&f.repo, 4 * GIB, 31 * GIB) {
                Ok(p) => println!(
                    "{:<50} {:<12} {:>5.1} GB {:?} {} files",
                    p.repo,
                    p.quant,
                    p.size as f64 / GIB as f64,
                    p.fit,
                    p.files.len()
                ),
                Err(e) => println!("{:<50} {e}", f.repo),
            }
        }
        assert!(!search(Some("qwen coder")).unwrap().is_empty());
    }
}

/// A fake Hugging Face for download tests: answers `Range: bytes=N-` with the
/// rest of the file (or the whole file when `honour` is false), records each
/// Range it was sent ("" for none), and with `cut` hangs up the first answer
/// after that many bytes.
#[cfg(test)]
pub(crate) mod fake {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    pub fn body(len: usize) -> &'static [u8] {
        Box::leak((0..len).map(|i| (i * 7 % 251) as u8).collect())
    }

    pub struct Hub {
        pub base: String,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Hub {
        pub fn start(body: &'static [u8], cut: Option<usize>, honour: bool) -> Hub {
            Hub::serve(body, cut, honour, false, false)
        }

        /// Answers any range with "206" but sends the file from its start.
        pub fn lying(body: &'static [u8]) -> Hub {
            Hub::serve(body, None, true, true, false)
        }

        /// Sends the first answer's first `after` bytes, then nothing, keeping the line open.
        pub fn stalling(body: &'static [u8], after: usize) -> Hub {
            Hub::serve(body, Some(after), true, false, true)
        }

        fn serve(
            body: &'static [u8],
            cut: Option<usize>,
            honour: bool,
            lie: bool,
            stall: bool,
        ) -> Hub {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            let seen = Arc::new(Mutex::new(vec![]));
            let log = seen.clone();
            std::thread::spawn(move || {
                for (n, s) in l.incoming().enumerate() {
                    let mut s = s.unwrap();
                    let mut head = vec![];
                    let mut b = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                        head.push(b[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_lowercase();
                    let range = head
                        .lines()
                        .find_map(|l| l.strip_prefix("range: "))
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    log.lock().unwrap().push(range.clone());
                    let from: usize = range
                        .strip_prefix("bytes=")
                        .and_then(|r| r.trim_end_matches('-').parse().ok())
                        .filter(|_| honour)
                        .unwrap_or(0);
                    let partial = from > 0;
                    let from = if lie { 0 } else { from };
                    let rest = &body[from..];
                    let status = if partial {
                        format!(
                            "206 Partial Content\r\nContent-Range: bytes {from}-{}/{}",
                            body.len() - 1,
                            body.len()
                        )
                    } else {
                        "200 OK".to_string()
                    };
                    let _ = write!(
                        s,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        rest.len()
                    );
                    let send = match cut {
                        Some(c) if n == 0 => &rest[..c],
                        _ => rest,
                    };
                    let _ = s.write_all(send);
                    if stall && n == 0 {
                        let _ = s.flush();
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_secs(30));
                            drop(s);
                        });
                    }
                }
            });
            Hub { base, seen }
        }

        pub fn ranges(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }
}
