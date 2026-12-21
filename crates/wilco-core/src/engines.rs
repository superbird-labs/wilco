//! The official llama.cpp build for this machine: which one, where it comes
//! from, and proof it arrived intact (GitHub's published sha256 digest).
use crate::machine::{Machine, Vendor};
#[cfg(test)]
use crate::platform::process::HeldStart;
use crate::platform::Os;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// b13265 is the first official build we found that loads Cohere Transcribe (Listen).
pub const LLAMA_BUILD: &str = "b13265";
/// stable-diffusion.cpp, for Draw. Its Linux and Windows builds are Vulkan or CPU (no CUDA),
/// its macOS build Metal.
pub const SD_BUILD: &str = "master-1243-999f489";

pub const NO_DRAW: &str = "Draw is not on Linux ARM yet.";

/// `name` as a program file here: `llama-server.exe` on Windows.
pub fn bin(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// None on Linux aarch64: there is no drawing engine for it.
pub fn sd_asset(v: Variant, arch: &str, os: Os) -> Option<String> {
    let commit = SD_BUILD.rsplit('-').next().unwrap_or_default();
    Some(match (os, v) {
        (Os::Macos, _) => format!("sd-master-{commit}-bin-Darwin-macOS-26.7.3-arm64.zip"),
        (Os::Windows, Variant::Cpu) => format!("sd-master-{commit}-bin-win-cpu-x64.zip"),
        (Os::Windows, _) => format!("sd-master-{commit}-bin-win-vulkan-x64.zip"),
        (Os::Linux, _) if arch == "aarch64" => return None,
        (Os::Linux, Variant::Cpu) => {
            format!("sd-master-{commit}-bin-Linux-Ubuntu-24.04-x86_64.zip")
        }
        (Os::Linux, _) => format!("sd-master-{commit}-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip"),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Cuda12,
    Cuda13,
    Vulkan,
    Rocm,
    Cpu,
    Metal,
}

impl Variant {
    pub fn as_str(self) -> &'static str {
        match self {
            Variant::Cuda12 => "cuda-12.8",
            Variant::Cuda13 => "cuda-13.5",
            Variant::Vulkan => "vulkan",
            Variant::Rocm => "rocm-10.0",
            Variant::Cpu => "cpu",
            Variant::Metal => "metal",
        }
    }

    /// Its word in engine folder and file names: Windows' CUDA 12 build is 12.4.
    pub fn dir_word(self, os: Os) -> &'static str {
        match (os, self) {
            (Os::Windows, Variant::Cuda12) => "cuda-12.4",
            _ => self.as_str(),
        }
    }
}

/// CUDA when an NVIDIA driver new enough is present (13.x needs 580+, 12.8
/// needs 570+), else Vulkan for any discrete card, else the CPU build.
/// ROCm is never picked automatically yet: Vulkan covers AMD cards.
pub fn variant_for(m: &Machine) -> Variant {
    variant_on(m, std::env::consts::ARCH, crate::platform::Target::HERE.os)
}

/// A Mac always gets Metal. On aarch64 Linux there is no CUDA 12 build: a 570 to 579 driver
/// gets Vulkan, and built-in graphics with a Vulkan driver (Asahi) gets Vulkan too. Windows' CUDA 12 build (12.4) needs a 551+ driver.
pub fn variant_on(m: &Machine, arch: &str, os: Os) -> Variant {
    if os == Os::Macos {
        return Variant::Metal;
    }
    let cuda12 = match os {
        Os::Windows => 551,
        _ if arch == "aarch64" => u32::MAX,
        _ => 570,
    };
    let has = |v: Vendor| m.cards.iter().any(|c| c.vendor == v);
    let major = m
        .nvidia_driver
        .as_deref()
        .and_then(|d| d.split('.').next()?.parse::<u32>().ok());
    match major {
        Some(d) if has(Vendor::Nvidia) && d >= 580 => Variant::Cuda13,
        Some(d) if has(Vendor::Nvidia) && d >= cuda12 => Variant::Cuda12,
        _ if has(Vendor::Nvidia) || has(Vendor::Amd) || (arch == "aarch64" && m.soc_vulkan) => {
            Variant::Vulkan
        }
        _ => Variant::Cpu,
    }
}

pub fn asset_names(build: &str, v: Variant, arch: &str, os: Os) -> Vec<String> {
    let a = if arch == "aarch64" { "arm64" } else { "x64" };
    let w = v.dir_word(os);
    match (os, v) {
        (Os::Macos, _) => vec![format!("llama-{build}-bin-macos-arm64.tar.gz")],
        (Os::Windows, Variant::Cuda12 | Variant::Cuda13) => vec![
            format!("llama-{build}-bin-win-{w}-x64.zip"),
            // the CUDA runtime's name carries no build
            format!("cudart-llama-bin-win-{w}-x64.zip"),
        ],
        (Os::Windows, _) => vec![format!("llama-{build}-bin-win-{w}-x64.zip")],
        (Os::Linux, Variant::Cpu) => vec![format!("llama-{build}-bin-ubuntu-{a}.tar.gz")],
        (Os::Linux, Variant::Cuda12 | Variant::Cuda13) => vec![
            format!("llama-{build}-bin-ubuntu-{w}-{a}.tar.gz"),
            format!("cudart-llama-{build}-bin-ubuntu-{w}-{a}.tar.gz"),
        ],
        (Os::Linux, _) => vec![format!("llama-{build}-bin-ubuntu-{w}-{a}.tar.gz")],
    }
}

/// Where the app keeps its data: `<data dir>/wilco`.
pub fn data_root() -> PathBuf {
    crate::folders::data_dir()
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = find_file(&p, name) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

/// Unpacks a .tar.gz into `dest`, dropping each entry's top folder so the
/// engine and its CUDA runtime land side by side.
fn unpack(archive: &Path, dest: &Path) -> io::Result<()> {
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?));
    for entry in t.entries()? {
        let mut e = entry?;
        let path = e.path()?.into_owned();
        let mut comps = path.components();
        if path.components().count() > 1 {
            comps.next();
        }
        let rel = comps.as_path();
        if rel.as_os_str().is_empty()
            || rel
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue; // never write outside dest
        }
        let out = dest.join(rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        e.unpack(&out)?;
    }
    Ok(())
}

/// Unpacks a zip into `dest`, keeping each file's run permission; entries
/// that would land outside `dest` are skipped.
fn unzip(archive: &Path, dest: &Path) -> io::Result<()> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let Some(rel) = f.enclosed_name() else {
            continue;
        };
        let out = dest.join(rel);
        if f.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        io::copy(&mut f, &mut std::fs::File::create(&out)?)?;
        crate::platform::fs::set_runnable(&out, f.unix_mode())?;
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent("wilco")
        .build()
}

/// Fetches each `(url, sha256 digest, size)` into `into`, named as in its url,
/// with [`crate::hub::fetch`]: checked against its digest, and carrying on from
/// the part a stopped or broken-off try left there. A file fetched whole on an
/// earlier try is kept.
fn fetch_assets(
    into: &Path,
    wanted: &[(String, String, u64)],
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<Vec<PathBuf>, String> {
    let total = wanted.iter().map(|w| w.2).sum();
    let mut done = 0;
    let mut files = vec![];
    for (url, digest, size) in wanted {
        let file = into.join(url.rsplit('/').next().unwrap_or_default());
        if file.exists() {
            done += size;
        } else {
            let sha = digest
                .strip_prefix("sha256:")
                .unwrap_or(digest)
                .to_lowercase();
            crate::hub::fetch(
                url,
                *size,
                Some(&sha),
                &file,
                &mut done,
                total,
                on_progress,
                stop,
            )?;
        }
        files.push(file);
    }
    Ok(files)
}

/// One engine download at a time: two at once would share `<dir>.part` and `<dir>.download`.
static ENGINE_FETCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn engine_lock() -> std::sync::MutexGuard<'static, ()> {
    ENGINE_FETCH.lock().unwrap_or_else(|e| e.into_inner())
}

/// Path to `bin` in `dir`, downloading the release's `assets` from GitHub,
/// checking each against its published sha256 and unpacking them first when
/// it is not there yet. Nothing half-unpacked is left behind; a stopped or
/// broken-off download is kept in `<dir>.download` for the next try.
fn ensure_release(
    dir: &Path,
    repo: &str,
    tag: &str,
    assets: &[String],
    bin: &str,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    if let Some(found) = find_file(dir, bin) {
        return Ok(found);
    }
    let _one = engine_lock();
    // another download may have finished it while this one waited
    if let Some(found) = find_file(dir, bin) {
        return Ok(found);
    }
    let part = dir.with_extension("part");
    let fetched = dir.with_extension("download");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&fetched).map_err(|e| e.to_string())?;
    let result = (|| {
        let url = format!("https://api.github.com/repos/{repo}/releases/tags/{tag}");
        let release: serde_json::Value = agent()
            .get(&url)
            .call()
            .map_err(|e| format!("Could not reach GitHub for the engine: {e}"))?
            .into_json()
            .map_err(|e| e.to_string())?;
        let found = release["assets"].as_array().cloned().unwrap_or_default();
        let wanted: Vec<(String, String, u64)> = assets
            .iter()
            .map(|name| {
                let a = found
                    .iter()
                    .find(|a| a["name"] == name.as_str())
                    .ok_or(format!(
                        "The engine file {name} is missing from the release."
                    ))?;
                let digest = a["digest"].as_str().ok_or(format!(
                    "The release has no checksum for {name}, so it was not downloaded."
                ))?;
                Ok((
                    a["browser_download_url"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    digest.to_string(),
                    a["size"].as_u64().unwrap_or(0),
                ))
            })
            .collect::<Result<_, String>>()?;
        let files = fetch_assets(&fetched, &wanted, on_progress, stop)?;
        for file in &files {
            if file.extension().is_some_and(|e| e == "zip") {
                unzip(file, &part)
            } else {
                unpack(file, &part)
            }
            .map_err(|e| format!("Could not unpack the engine: {e}"))?;
        }
        std::fs::rename(&part, dir).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&fetched);
        find_file(dir, bin).ok_or_else(|| format!("The engine download has no {bin} in it."))
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    result
}

/// `llama-server` under `<root>/engines/<build>-<variant>/`.
pub fn ensure_llama_in(
    m: &Machine,
    root: &Path,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let (arch, os) = (std::env::consts::ARCH, crate::platform::Target::HERE.os);
    let v = variant_on(m, arch, os);
    let dir = root
        .join("engines")
        .join(format!("{LLAMA_BUILD}-{}", v.dir_word(os)));
    let assets = asset_names(LLAMA_BUILD, v, arch, os);
    ensure_release(
        &dir,
        "ggml-org/llama.cpp",
        LLAMA_BUILD,
        &assets,
        &bin("llama-server"),
        on_progress,
        &AtomicBool::new(false),
    )
}

fn sd_dir(m: &Machine, arch: &str, os: Os) -> PathBuf {
    let v = variant_on(m, arch, os);
    let kind = match sd_asset(v, arch, os) {
        _ if v == Variant::Metal => "metal",
        Some(a) if a.contains("vulkan") => "vulkan",
        _ => "cpu",
    };
    data_root()
        .join("engines")
        .join(format!("{SD_BUILD}-{kind}"))
}

/// The drawing engine is downloaded already.
pub fn sd_ready(m: &Machine) -> bool {
    sd_ready_on(m, std::env::consts::ARCH, crate::platform::Target::HERE.os)
}

fn sd_ready_on(m: &Machine, arch: &str, os: Os) -> bool {
    sd_asset(variant_on(m, arch, os), arch, os).is_some()
        && find_file(&sd_dir(m, arch, os), &bin("sd-server")).is_some()
}

/// `sd-server` for Draw, under `<data>/engines/sd-<commit>-<vulkan|cpu|metal>/`.
/// Stopped by `stop`, its download carries on next time.
pub fn ensure_sd(
    m: &Machine,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    let os = crate::platform::Target::HERE.os;
    ensure_sd_on(m, std::env::consts::ARCH, os, on_progress, stop)
}

fn ensure_sd_on(
    m: &Machine,
    arch: &str,
    os: Os,
    on_progress: &mut dyn FnMut(u64, u64),
    stop: &AtomicBool,
) -> Result<PathBuf, String> {
    let asset = sd_asset(variant_on(m, arch, os), arch, os).ok_or(NO_DRAW)?;
    ensure_release(
        &sd_dir(m, arch, os),
        "leejet/stable-diffusion.cpp",
        SD_BUILD,
        &[asset],
        &bin("sd-server"),
        on_progress,
        stop,
    )
}

pub fn ensure_llama(m: &Machine, on_progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    ensure_llama_in(m, &data_root(), on_progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Os;

    const MAC: (&str, Os) = ("aarch64", Os::Macos);
    const WIN: (&str, Os) = ("x86_64", Os::Windows);
    const ARM: (&str, Os) = ("aarch64", Os::Linux);

    #[test]
    fn a_mac_always_gets_metal() {
        let (a, o) = MAC;
        assert_eq!(variant_on(&machine(vec![], None), a, o), Variant::Metal);
        assert_eq!(variant_on(&nvidia("620.1"), a, o), Variant::Metal);
        assert_eq!(
            asset_names("b13265", Variant::Metal, a, o),
            ["llama-b13265-bin-macos-arm64.tar.gz"]
        );
    }

    #[test]
    fn windows_nvidia_gets_cuda_with_its_runtime() {
        let (a, o) = WIN;
        assert_eq!(variant_on(&nvidia("581.57"), a, o), Variant::Cuda13);
        assert_eq!(
            asset_names("b13265", Variant::Cuda13, a, o),
            [
                "llama-b13265-bin-win-cuda-13.5-x64.zip",
                "cudart-llama-bin-win-cuda-13.5-x64.zip"
            ]
        );
        assert_eq!(variant_on(&nvidia("552.22"), a, o), Variant::Cuda12);
        assert_eq!(
            asset_names("b13265", Variant::Cuda12, a, o),
            [
                "llama-b13265-bin-win-cuda-12.4-x64.zip",
                "cudart-llama-bin-win-cuda-12.4-x64.zip"
            ]
        );
        assert_eq!(variant_on(&nvidia("546.01"), a, o), Variant::Vulkan);
        assert_eq!(Variant::Cuda12.dir_word(Os::Windows), "cuda-12.4");
        assert_eq!(Variant::Cuda12.dir_word(Os::Linux), "cuda-12.8");
    }

    #[test]
    fn windows_without_nvidia_is_vulkan_or_cpu() {
        let (a, o) = WIN;
        assert_eq!(
            variant_on(&machine(vec![card(Vendor::Amd)], None), a, o),
            Variant::Vulkan
        );
        assert_eq!(variant_on(&machine(vec![], None), a, o), Variant::Cpu);
        assert_eq!(
            asset_names("b13265", Variant::Vulkan, a, o),
            ["llama-b13265-bin-win-vulkan-x64.zip"]
        );
        assert_eq!(
            asset_names("b13265", Variant::Cpu, a, o),
            ["llama-b13265-bin-win-cpu-x64.zip"]
        );
    }

    #[test]
    fn linux_arm_assets() {
        let (a, o) = ARM;
        assert_eq!(variant_on(&nvidia("575.1"), a, o), Variant::Vulkan);
        assert_eq!(
            asset_names("b13265", Variant::Vulkan, a, o),
            ["llama-b13265-bin-ubuntu-vulkan-arm64.tar.gz"]
        );
        assert_eq!(
            asset_names("b13265", Variant::Cpu, a, o),
            ["llama-b13265-bin-ubuntu-arm64.tar.gz"]
        );
        assert_eq!(
            asset_names("b13265", Variant::Cuda13, a, o),
            [
                "llama-b13265-bin-ubuntu-cuda-13.5-arm64.tar.gz",
                "cudart-llama-b13265-bin-ubuntu-cuda-13.5-arm64.tar.gz"
            ]
        );
        assert_eq!(sd_asset(Variant::Cpu, a, o), None);
    }

    #[test]
    fn drawing_engines_for_mac_and_windows() {
        let sd = |v, (a, o): (&str, Os)| sd_asset(v, a, o).unwrap();
        assert_eq!(
            sd(Variant::Metal, MAC),
            "sd-master-999f489-bin-Darwin-macOS-26.7.3-arm64.zip"
        );
        let vk = "sd-master-999f489-bin-win-vulkan-x64.zip";
        assert_eq!(sd(Variant::Vulkan, WIN), vk);
        assert_eq!(sd(Variant::Cuda13, WIN), vk);
        assert_eq!(
            sd(Variant::Cpu, WIN),
            "sd-master-999f489-bin-win-cpu-x64.zip"
        );
    }

    #[test]
    fn no_drawing_engine_means_not_ready_and_a_plain_line() {
        let m = machine(vec![], None);
        assert!(!sd_ready_on(&m, "aarch64", Os::Linux));
        let r = ensure_sd_on(
            &m,
            "aarch64",
            Os::Linux,
            &mut |_, _| {},
            &AtomicBool::new(false),
        );
        assert_eq!(r, Err(NO_DRAW.to_string()));
    }

    #[test]
    fn engine_programs_carry_the_platform_suffix() {
        assert_eq!(
            bin("llama-server"),
            format!("llama-server{}", std::env::consts::EXE_SUFFIX)
        );
    }

    #[test]
    fn a_zip_unpacks_into_a_folder_with_a_space_in_its_name() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let zip_path = d.path().join("e.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        z.start_file("sd-server.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"MZ").unwrap();
        z.finish().unwrap();
        let dest = d.path().join("Application Support").join("wilco é");
        std::fs::create_dir_all(&dest).unwrap();
        unzip(&zip_path, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("sd-server.exe")).unwrap(), b"MZ");
        assert_eq!(
            find_file(&d.path().join("Application Support"), "sd-server.exe"),
            Some(dest.join("sd-server.exe"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_zip_unpacks_runnable_and_never_outside_its_folder() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let zip_path = d.path().join("e.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let exe = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
        z.start_file("sd-server", exe).unwrap();
        z.write_all(b"#!/bin/sh\n").unwrap();
        z.start_file("lib/libggml.so", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"lib").unwrap();
        z.start_file("../evil", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"no").unwrap();
        z.finish().unwrap();
        let dest = d.path().join("out");
        std::fs::create_dir_all(&dest).unwrap();
        unzip(&zip_path, &dest).unwrap();
        let mode = std::fs::metadata(dest.join("sd-server"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
        assert!(dest.join("lib/libggml.so").exists());
        assert!(!d.path().join("evil").exists());
    }

    #[test]
    fn the_drawing_engine_is_vulkan_on_a_graphics_card_and_cpu_without() {
        let sd = |v| sd_asset(v, "x86_64", Os::Linux).unwrap();
        let vk = "sd-master-999f489-bin-Linux-Ubuntu-24.04-x86_64-vulkan.zip";
        assert_eq!(sd(Variant::Cuda13), vk);
        assert_eq!(sd(Variant::Vulkan), vk);
        assert_eq!(
            sd(Variant::Cpu),
            "sd-master-999f489-bin-Linux-Ubuntu-24.04-x86_64.zip"
        );
    }
    #[test]
    fn there_is_no_drawing_engine_on_arm() {
        assert_eq!(sd_asset(Variant::Cpu, "aarch64", Os::Linux), None);
        assert_eq!(sd_asset(Variant::Vulkan, "aarch64", Os::Linux), None);
    }
    use crate::machine::{Card, MachineClass};

    fn machine(cards: Vec<Card>, driver: Option<&str>) -> Machine {
        Machine {
            ram: 31 << 30,
            cards,
            nvidia_driver: driver.map(String::from),
            class: MachineClass::Gpu4,
            board: None,
            soc_vulkan: false,
        }
    }
    fn card(vendor: Vendor) -> Card {
        Card {
            vendor,
            name: "x".into(),
            vram: 4 << 30,
        }
    }
    fn nvidia(driver: &str) -> Machine {
        machine(
            vec![card(Vendor::Nvidia), card(Vendor::Intel)],
            Some(driver),
        )
    }

    #[test]
    fn nvidia_driver_620_gets_cuda13() {
        assert_eq!(
            variant_on(&nvidia("620.85.02"), "x86_64", Os::Linux),
            Variant::Cuda13
        );
    }
    #[test]
    fn nvidia_driver_570_gets_cuda12() {
        assert_eq!(
            variant_on(&nvidia("570.10"), "x86_64", Os::Linux),
            Variant::Cuda12
        );
    }
    #[test]
    fn old_nvidia_driver_gets_vulkan() {
        assert_eq!(
            variant_on(&nvidia("535.1"), "x86_64", Os::Linux),
            Variant::Vulkan
        );
    }
    #[test]
    fn nvidia_card_without_driver_gets_vulkan() {
        assert_eq!(
            variant_on(
                &machine(vec![card(Vendor::Nvidia)], None),
                "x86_64",
                Os::Linux
            ),
            Variant::Vulkan
        );
    }
    #[test]
    fn amd_card_gets_vulkan() {
        assert_eq!(
            variant_on(&machine(vec![card(Vendor::Amd)], None), "x86_64", Os::Linux),
            Variant::Vulkan
        );
    }
    #[test]
    fn no_card_gets_cpu() {
        assert_eq!(
            variant_on(&machine(vec![], None), "x86_64", Os::Linux),
            Variant::Cpu
        );
    }
    #[test]
    fn cuda13_assets_include_cudart() {
        assert_eq!(
            asset_names("b13171", Variant::Cuda13, "x86_64", Os::Linux),
            vec![
                "llama-b13171-bin-ubuntu-cuda-13.5-x64.tar.gz".to_string(),
                "cudart-llama-b13171-bin-ubuntu-cuda-13.5-x64.tar.gz".to_string()
            ]
        );
    }
    #[test]
    fn vulkan_and_cpu_asset_names() {
        assert_eq!(
            asset_names("b13171", Variant::Vulkan, "x86_64", Os::Linux),
            vec!["llama-b13171-bin-ubuntu-vulkan-x64.tar.gz".to_string()]
        );
        assert_eq!(
            asset_names("b13171", Variant::Cpu, "x86_64", Os::Linux),
            vec!["llama-b13171-bin-ubuntu-x64.tar.gz".to_string()]
        );
    }
    #[test]
    fn the_pi5_gets_the_arm_processor_build() {
        let pi = machine(vec![], None);
        assert_eq!(variant_on(&pi, "aarch64", Os::Linux), Variant::Cpu);
        assert_eq!(
            asset_names("b13265", Variant::Cpu, "aarch64", Os::Linux),
            ["llama-b13265-bin-ubuntu-arm64.tar.gz"]
        );
    }
    #[test]
    fn asahi_gets_the_arm_vulkan_build() {
        let mac = Machine {
            soc_vulkan: true,
            ..machine(vec![], None)
        };
        assert_eq!(variant_on(&mac, "aarch64", Os::Linux), Variant::Vulkan);
        assert_eq!(variant_on(&mac, "x86_64", Os::Linux), Variant::Cpu);
        assert_eq!(
            asset_names("b13265", Variant::Vulkan, "aarch64", Os::Linux),
            ["llama-b13265-bin-ubuntu-vulkan-arm64.tar.gz"]
        );
    }
    #[test]
    fn nvidia_on_arm_is_cuda13_or_vulkan_never_cuda12() {
        assert_eq!(
            variant_on(&nvidia("620.85.02"), "aarch64", Os::Linux),
            Variant::Cuda13
        );
        assert_eq!(
            variant_on(&nvidia("575.1"), "aarch64", Os::Linux),
            Variant::Vulkan
        );
        assert_eq!(
            asset_names("b13265", Variant::Cuda13, "aarch64", Os::Linux),
            [
                "llama-b13265-bin-ubuntu-cuda-13.5-arm64.tar.gz",
                "cudart-llama-b13265-bin-ubuntu-cuda-13.5-arm64.tar.gz",
            ]
        );
    }
    #[test]
    fn every_asset_we_ask_for_is_in_the_pinned_release() {
        let have = include_str!("../tests/fixtures/llama-b13265-assets.txt");
        for arch in ["x86_64", "aarch64"] {
            for v in [
                Variant::Cpu,
                Variant::Vulkan,
                Variant::Cuda12,
                Variant::Cuda13,
            ] {
                if arch == "aarch64" && v == Variant::Cuda12 {
                    continue;
                }
                for a in asset_names(LLAMA_BUILD, v, arch, Os::Linux) {
                    assert!(have.lines().any(|l| l == a), "{a}");
                }
            }
        }
    }
    #[test]
    fn a_second_engine_download_waits_for_the_first_and_uses_what_it_got() {
        // Draw and "Get the drawing engine" at once: the second waits, then finds the engine
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("sd");
        let held = engine_lock();
        let dir2 = dir.clone();
        let second = std::thread::spawn(move || {
            ensure_release(
                &dir2,
                "nobody/nothing",
                "none",
                &[],
                "sd-server",
                &mut |_, _| {},
                &AtomicBool::new(false),
            )
        });
        std::thread::sleep(Duration::from_millis(200));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sd-server"), b"#!").unwrap();
        drop(held);
        assert_eq!(second.join().unwrap().unwrap(), dir.join("sd-server"));
    }

    #[test]
    fn stopping_the_engine_download_keeps_the_part_and_the_next_try_carries_on() {
        use sha2::Digest;
        use std::sync::atomic::Ordering;
        let body = crate::hub::fake::body(3 << 20);
        let hub = crate::hub::fake::Hub::start(body, None, true);
        let digest = format!("sha256:{:x}", sha2::Sha256::digest(body));
        let wanted = [(format!("{}/sd.zip", hub.base), digest, body.len() as u64)];
        let d = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let err = fetch_assets(
            d.path(),
            &wanted,
            &mut |done, _| {
                if done >= 1 << 20 {
                    stop.store(true, Ordering::SeqCst)
                }
            },
            &stop,
        )
        .unwrap_err();
        assert_eq!(err, "Stopped.");
        let kept = std::fs::metadata(d.path().join("sd.zip.part"))
            .unwrap()
            .len();
        assert!(kept >= 1 << 20 && kept < body.len() as u64, "{kept}");
        let got = fetch_assets(d.path(), &wanted, &mut |_, _| {}, &AtomicBool::new(false)).unwrap();
        assert_eq!(std::fs::read(&got[0]).unwrap(), body);
        assert_eq!(hub.ranges()[1], format!("bytes={kept}-"));
    }

    #[test]
    #[ignore]
    fn live_download() {
        let d = tempfile::tempdir().unwrap();
        let bin = ensure_llama_in(&crate::machine::detect(), d.path(), &mut |_, _| {}).unwrap();
        let out = std::process::Command::new(&bin)
            .arg("--version")
            .output_held()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr).to_string()
            + &String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(&LLAMA_BUILD[1..]), "{text}");
    }
}
