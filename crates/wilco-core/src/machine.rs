//! What this computer has: graphics cards, memory, its class, and how much of
//! the card other programs already use. Parsers take text so tests use fixtures.
use std::path::Path;
use std::process::Command;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub vendor: Vendor,
    pub name: String,
    /// Bytes of dedicated memory; 0 for integrated cards.
    pub vram: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineClass {
    Gpu4,
    Gpu8,
    Gpu12Plus,
    Cpu8,
    Cpu16Plus,
}

impl MachineClass {
    pub fn as_str(self) -> &'static str {
        match self {
            MachineClass::Gpu4 => "gpu4",
            MachineClass::Gpu8 => "gpu8",
            MachineClass::Gpu12Plus => "gpu12plus",
            MachineClass::Cpu8 => "cpu8",
            MachineClass::Cpu16Plus => "cpu16plus",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Machine {
    /// Bytes of memory in the computer.
    pub ram: u64,
    pub cards: Vec<Card>,
    pub nvidia_driver: Option<String>,
    pub class: MachineClass,
}

fn vendor_of(id: &str) -> Vendor {
    match id.trim() {
        "0x10de" => Vendor::Nvidia,
        "0x1002" => Vendor::Amd,
        "0x8086" => Vendor::Intel,
        _ => Vendor::Other,
    }
}

/// Graphics cards the kernel knows, from `<root>/cardN/device/vendor` (root is
/// normally /sys/class/drm). AMD exposes its VRAM there; others do not.
pub fn read_drm(root: &Path) -> Vec<(Vendor, Option<u64>)> {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.retain(|n| {
        n.strip_prefix("card")
            .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
    });
    names.sort();
    names
        .iter()
        .filter_map(|n| {
            let dev = root.join(n).join("device");
            let vendor = vendor_of(&std::fs::read_to_string(dev.join("vendor")).ok()?);
            let vram = std::fs::read_to_string(dev.join("mem_info_vram_total"))
                .ok()
                .and_then(|v| v.trim().parse().ok());
            Some((vendor, vram))
        })
        .collect()
}

/// Name, VRAM bytes and driver from
/// `nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv,noheader`.
pub fn parse_nvidia_gpu(csv: &str) -> Option<(String, u64, String)> {
    let line = csv.lines().next()?;
    let mut f = line.split(',').map(str::trim);
    let name = f.next()?.to_string();
    let mib: u64 = f.next()?.trim_end_matches("MiB").trim().parse().ok()?;
    let driver = f.next()?.to_string();
    Some((name, mib * MIB, driver))
}

/// Card memory used by programs other than ours, from
/// `nvidia-smi --query-compute-apps=pid,used_memory --format=csv,noheader`.
pub fn parse_foreign_vram(csv: &str, own_pids: &[u32]) -> u64 {
    csv.lines()
        .filter_map(|l| {
            let (pid, mem) = l.split_once(',')?;
            let pid: u32 = pid.trim().parse().ok()?;
            let mib: u64 = mem.trim().trim_end_matches("MiB").trim().parse().ok()?;
            (!own_pids.contains(&pid)).then_some(mib * MIB)
        })
        .sum()
}

pub fn cards_from(
    drm: &[(Vendor, Option<u64>)],
    nvidia: Option<&(String, u64, String)>,
) -> Vec<Card> {
    drm.iter()
        .map(|&(vendor, vram)| match (vendor, nvidia) {
            (Vendor::Nvidia, Some((name, v, _))) => Card {
                vendor,
                name: name.clone(),
                vram: *v,
            },
            _ => Card {
                vendor,
                name: match vendor {
                    Vendor::Nvidia => "NVIDIA graphics",
                    Vendor::Amd => "AMD graphics",
                    Vendor::Intel => "Intel graphics",
                    Vendor::Other => "Graphics card",
                }
                .into(),
                vram: vram.unwrap_or(0),
            },
        })
        .collect()
}

/// Class from the largest discrete card, else from memory.
pub fn class_for(cards: &[Card], total_ram: u64) -> MachineClass {
    let vram = cards
        .iter()
        .filter(|c| matches!(c.vendor, Vendor::Nvidia | Vendor::Amd))
        .map(|c| c.vram)
        .max()
        .unwrap_or(0);
    match vram {
        0 if total_ram < 15 * GIB => MachineClass::Cpu8,
        0 => MachineClass::Cpu16Plus,
        v if v < 6 * GIB => MachineClass::Gpu4,
        v if v < 11 * GIB => MachineClass::Gpu8,
        _ => MachineClass::Gpu12Plus,
    }
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Card memory other programs hold right now (0 without an NVIDIA card).
pub fn foreign_vram(own_pids: &[u32]) -> u64 {
    run(
        "nvidia-smi",
        &[
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader",
        ],
    )
    .map(|s| parse_foreign_vram(&s, own_pids))
    .unwrap_or(0)
}

/// Total memory from /proc/meminfo, 0 if unreadable.
/// shortcut: Linux only, add the macOS and Windows ways when those builds start.
fn total_ram() -> u64 {
    let txt = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    parse_meminfo(&txt)
}

fn parse_meminfo(txt: &str) -> u64 {
    txt.lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        .map_or(0, |kb| kb * 1024)
}

/// The processor's name and how many threads it runs at once, from /proc/cpuinfo.
pub fn cpu() -> (String, usize) {
    parse_cpu(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default())
}

fn parse_cpu(txt: &str) -> (String, usize) {
    let field = |l: &str, k: &str| {
        l.strip_prefix(k)
            .and_then(|r| r.trim_start().strip_prefix(':'))
            .map(|v| v.trim().to_string())
    };
    let name = txt.lines().find_map(|l| field(l, "model name"));
    let threads = txt.lines().filter_map(|l| field(l, "processor")).count();
    (name.unwrap_or_default(), threads)
}

pub fn detect() -> Machine {
    let ram = total_ram();
    let nv = run(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,driver_version",
            "--format=csv,noheader",
        ],
    )
    .and_then(|s| parse_nvidia_gpu(&s));
    let cards = cards_from(&read_drm(Path::new("/sys/class/drm")), nv.as_ref());
    let class = class_for(&cards, ram);
    Machine {
        ram,
        cards,
        nvidia_driver: nv.map(|n| n.2),
        class,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_processor() {
        let t = "processor\t: 0\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-12700H\n\nprocessor\t: 1\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-12700H\n";
        assert_eq!(
            parse_cpu(t),
            ("12th Gen Intel(R) Core(TM) i7-12700H".into(), 2)
        );
        assert_eq!(parse_cpu(""), (String::new(), 0));
    }

    #[test]
    fn reads_total_memory() {
        let t = "MemTotal:       32519672 kB\nMemFree:         1000 kB\n";
        assert_eq!(parse_meminfo(t), 32519672 * 1024);
        assert_eq!(parse_meminfo("nonsense"), 0);
    }
    use std::fs;

    const GIB: u64 = 1 << 30;

    fn drm_tree(cards: &[(&str, &str, Option<&str>)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        for (name, vendor, vram) in cards {
            let d = t.path().join(name).join("device");
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("vendor"), format!("{vendor}\n")).unwrap();
            if let Some(v) = vram {
                fs::write(d.join("mem_info_vram_total"), format!("{v}\n")).unwrap();
            }
        }
        // connectors such as card1-eDP-1 must be ignored
        fs::create_dir_all(t.path().join("card1-eDP-1")).unwrap();
        t
    }

    fn cards_4gb() -> Vec<Card> {
        vec![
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
        ]
    }

    #[test]
    fn drm_lists_this_laptops_cards_and_skips_connectors() {
        let t = drm_tree(&[("card1", "0x10de", None), ("card2", "0x8086", None)]);
        let d = read_drm(t.path());
        assert_eq!(d, vec![(Vendor::Nvidia, None), (Vendor::Intel, None)]);
    }

    #[test]
    fn amd_vram_comes_from_drm() {
        let t = drm_tree(&[("card0", "0x1002", Some("8589934592"))]);
        let cards = cards_from(&read_drm(t.path()), None);
        assert_eq!(cards[0].vendor, Vendor::Amd);
        assert_eq!(cards[0].vram, 8 * GIB);
    }

    #[test]
    fn nvidia_card_takes_name_and_vram_from_nvidia_smi() {
        let nv = parse_nvidia_gpu(include_str!("../tests/fixtures/nvidia-smi-gpu.csv"));
        let cards = cards_from(
            &[(Vendor::Nvidia, None), (Vendor::Intel, None)],
            nv.as_ref(),
        );
        assert_eq!(cards[0].name, "NVIDIA RTX A1000 Laptop GPU");
        assert_eq!(cards[0].vram, 4096 << 20);
        assert_eq!(cards[1].vendor, Vendor::Intel);
    }

    #[test]
    fn nvidia_gpu_line_parses() {
        assert_eq!(
            parse_nvidia_gpu("NVIDIA RTX A1000 Laptop GPU, 4096 MiB, 620.85.02\n"),
            Some((
                "NVIDIA RTX A1000 Laptop GPU".into(),
                4096 * 1024 * 1024,
                "620.85.02".into()
            ))
        );
        assert_eq!(parse_nvidia_gpu(""), None);
    }

    #[test]
    fn foreign_vram_ignores_own_pids() {
        assert_eq!(
            parse_foreign_vram("934599, 2246 MiB\n42, 100 MiB\n", &[42]),
            2246 * 1024 * 1024
        );
        assert_eq!(
            parse_foreign_vram(include_str!("../tests/fixtures/nvidia-smi-apps.csv"), &[]),
            2246 << 20
        );
    }

    #[test]
    fn this_laptop_is_gpu4() {
        assert_eq!(class_for(&cards_4gb(), 31 * GIB), MachineClass::Gpu4);
        assert_eq!(MachineClass::Gpu4.as_str(), "gpu4");
    }

    #[test]
    fn bigger_cards_get_bigger_classes() {
        let card = |g: u64| {
            vec![Card {
                vendor: Vendor::Amd,
                name: "x".into(),
                vram: g * GIB,
            }]
        };
        assert_eq!(class_for(&card(8), 16 * GIB), MachineClass::Gpu8);
        assert_eq!(class_for(&card(24), 16 * GIB), MachineClass::Gpu12Plus);
    }

    #[test]
    fn no_card_and_8gb_is_cpu8() {
        assert_eq!(class_for(&[], 8 * GIB), MachineClass::Cpu8);
    }

    #[test]
    fn integrated_intel_only_counts_as_no_card() {
        let intel = vec![Card {
            vendor: Vendor::Intel,
            name: "i".into(),
            vram: 0,
        }];
        assert_eq!(class_for(&intel, 32 * GIB), MachineClass::Cpu16Plus);
    }
}
