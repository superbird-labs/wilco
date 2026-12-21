//! What this computer has: graphics cards, memory, its class, and how much of
//! the card other programs already use. Parsers take text so tests use fixtures.
use std::path::Path;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

impl Vendor {
    /// A card whose memory models load into: discrete cards, and a Mac's unified memory.
    pub fn holds_models(self) -> bool {
        matches!(self, Vendor::Nvidia | Vendor::Amd | Vendor::Apple)
    }
}

/// Percent of a Mac's memory counted as model memory; the rest stays for macOS and apps.
pub const UNIFIED_SHARE: u64 = 70;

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
    Pi5,
}

impl MachineClass {
    pub fn as_str(self) -> &'static str {
        match self {
            MachineClass::Gpu4 => "gpu4",
            MachineClass::Gpu8 => "gpu8",
            MachineClass::Gpu12Plus => "gpu12plus",
            MachineClass::Cpu8 => "cpu8",
            MachineClass::Cpu16Plus => "cpu16plus",
            MachineClass::Pi5 => "pi5",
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
    /// The device-tree model on boards such as the Pi (`Raspberry Pi 5 Model B Rev 1.1`).
    pub board: Option<String>,
    /// Built-in graphics with a Vulkan driver the engine can use (Apple's, on Asahi).
    pub soc_vulkan: bool,
}

fn vendor_of(id: &str) -> Vendor {
    u32::from_str_radix(id.trim().trim_start_matches("0x"), 16).map_or(Vendor::Other, pci_vendor)
}

fn pci_vendor(id: u32) -> Vendor {
    match id {
        0x10de => Vendor::Nvidia,
        0x1002 => Vendor::Amd,
        0x8086 => Vendor::Intel,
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
                    Vendor::Apple => "Apple graphics",
                    Vendor::Other => "Graphics card",
                }
                .into(),
                vram: vram.unwrap_or(0),
            },
        })
        .collect()
}

/// A Mac: its chip, as one card holding [`UNIFIED_SHARE`] percent of its memory.
pub fn apple_machine(memsize: u64, chip: &str) -> Machine {
    let cards = vec![Card {
        vendor: Vendor::Apple,
        name: chip.into(),
        vram: memsize * UNIFIED_SHARE / 100,
    }];
    Machine {
        ram: memsize,
        class: class_for(&cards, memsize, None),
        cards,
        nvidia_driver: None,
        board: None,
        soc_vulkan: false,
    }
}

/// Cards from DXGI's adapters, each `(PCI vendor id, description, dedicated memory, software)`.
/// Software adapters are skipped; an NVIDIA card takes nvidia-smi's name and memory.
pub fn windows_cards(
    adapters: &[(u32, String, u64, bool)],
    nvidia: Option<&(String, u64, String)>,
) -> Vec<Card> {
    adapters
        .iter()
        .filter(|a| !a.3)
        .map(|(id, desc, vram, _)| match (pci_vendor(*id), nvidia) {
            (Vendor::Nvidia, Some((name, v, _))) => Card {
                vendor: Vendor::Nvidia,
                name: name.clone(),
                vram: *v,
            },
            // an AMD chip with under 2 GB of its own is a processor's graphics: memory it
            // borrows, as an Intel one does
            (Vendor::Amd, _) if *vram < 2 * GIB => Card {
                vendor: Vendor::Amd,
                name: desc.clone(),
                vram: 0,
            },
            (vendor, _) => Card {
                vendor,
                name: desc.clone(),
                vram: *vram,
            },
        })
        .collect()
}

/// Class from the board (a Pi 5), else the largest card that holds models, else memory.
pub fn class_for(cards: &[Card], total_ram: u64, board: Option<&str>) -> MachineClass {
    if board.is_some_and(|b| {
        b.starts_with("Raspberry Pi 5") || b.starts_with("Raspberry Pi Compute Module 5")
    }) {
        return MachineClass::Pi5;
    }
    let vram = cards
        .iter()
        .filter(|c| c.vendor.holds_models())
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

pub(crate) fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out =
        crate::platform::process::output(crate::platform::process::command(cmd).args(args)).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Card memory other programs hold right now (0 without an NVIDIA card, and on a Mac).
pub fn foreign_vram(own_pids: &[u32]) -> u64 {
    if cfg!(target_os = "macos") {
        return 0;
    }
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
#[cfg(target_os = "linux")]
fn total_ram() -> u64 {
    let txt = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    parse_meminfo(&txt)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_meminfo(txt: &str) -> u64 {
    txt.lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        .map_or(0, |kb| kb * 1024)
}

/// The processor's name and how many threads it runs at once, from /proc/cpuinfo.
#[cfg(target_os = "linux")]
pub fn cpu() -> (String, usize) {
    parse_cpu(&std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default())
}
#[cfg(target_os = "macos")]
pub use crate::platform::machine_mac::cpu;
#[cfg(windows)]
pub use crate::platform::machine_win::cpu;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cpu(txt: &str) -> (String, usize) {
    let field = |l: &str, k: &str| {
        l.strip_prefix(k)
            .and_then(|r| r.trim_start().strip_prefix(':'))
            .map(|v| v.trim().to_string())
    };
    let name = txt
        .lines()
        .find_map(|l| field(l, "model name"))
        .or_else(|| {
            let imp = txt.lines().find_map(|l| field(l, "CPU implementer"))?;
            let part = txt
                .lines()
                .find_map(|l| field(l, "CPU part"))
                .unwrap_or_default();
            Some(
                match (imp.as_str(), part.as_str()) {
                    ("0x41", "0xd0b") => "Arm Cortex-A76",
                    ("0x41", "0xd08") => "Arm Cortex-A72",
                    ("0x41", "0xd03") => "Arm Cortex-A53",
                    ("0x61", _) => "Apple silicon",
                    _ => "Arm processor",
                }
                .into(),
            )
        });
    let threads = txt.lines().filter_map(|l| field(l, "processor")).count();
    (name.unwrap_or_default(), threads)
}

/// The device-tree model, without its trailing NUL; None off boards or when empty.
pub fn read_board(path: &Path) -> Option<String> {
    let b = std::fs::read(path).ok()?;
    let s = String::from_utf8_lossy(&b);
    let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!s.is_empty()).then(|| s.to_string())
}

/// True when a card under `drm_root` runs the asahi driver and an `asahi_icd*`
/// Vulkan file sits in one of `icd_dirs`.
pub fn soc_vulkan(drm_root: &Path, icd_dirs: &[&Path]) -> bool {
    let driver = std::fs::read_dir(drm_root)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            std::fs::read_link(e.path().join("device/driver"))
                .is_ok_and(|l| l.file_name().is_some_and(|n| n == "asahi"))
        });
    driver
        && icd_dirs.iter().any(|d| {
            std::fs::read_dir(d)
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("asahi_icd"))
        })
}

/// The NVIDIA card nvidia-smi reports: name, memory and driver.
#[cfg(not(target_os = "macos"))]
pub(crate) fn nvidia_smi() -> Option<(String, u64, String)> {
    run(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,driver_version",
            "--format=csv,noheader",
        ],
    )
    .and_then(|s| parse_nvidia_gpu(&s))
}

#[cfg(target_os = "macos")]
pub use crate::platform::machine_mac::detect;
#[cfg(windows)]
pub use crate::platform::machine_win::detect;

#[cfg(target_os = "linux")]
pub fn detect() -> Machine {
    let ram = total_ram();
    let nv = nvidia_smi();
    let drm = Path::new("/sys/class/drm");
    let mut cards = cards_from(&read_drm(drm), nv.as_ref());
    let soc = soc_vulkan(
        drm,
        &[
            Path::new("/usr/share/vulkan/icd.d"),
            Path::new("/etc/vulkan/icd.d"),
        ],
    );
    if soc {
        cards.push(Card {
            vendor: Vendor::Other,
            name: "Apple graphics".into(),
            vram: 0,
        });
    }
    let board = read_board(Path::new("/proc/device-tree/model"));
    let class = class_for(&cards, ram, board.as_deref());
    Machine {
        ram,
        cards,
        nvidia_driver: nv.map(|n| n.2),
        class,
        board,
        soc_vulkan: soc,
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
    fn a_16_gb_mac_counts_70_percent_as_model_memory() {
        let m = apple_machine(16 * GIB, "Apple M2 Pro");
        assert_eq!(
            m.cards,
            vec![Card {
                vendor: Vendor::Apple,
                name: "Apple M2 Pro".into(),
                vram: 16 * GIB * 70 / 100
            }]
        );
        assert_eq!((m.ram, m.nvidia_driver), (16 * GIB, None));
        assert_eq!(m.class, MachineClass::Gpu12Plus);
        assert_eq!(apple_machine(8 * GIB, "Apple M1").class, MachineClass::Gpu4);
    }

    #[test]
    fn windows_cards_from_dxgi_skip_the_software_adapter_and_take_nvidia_smi_names() {
        let a = [
            (
                0x10de,
                "NVIDIA GeForce RTX 3050 Laptop GPU".into(),
                4 * GIB,
                false,
            ),
            (0x1414, "Microsoft Basic Render Driver".into(), 0, true),
            (0x8086, "Intel(R) UHD Graphics".into(), 128 * MIB, false),
        ];
        let nv = (
            "NVIDIA GeForce RTX 3050 Laptop GPU".to_string(),
            4096 * MIB,
            "581.57".to_string(),
        );
        let c = windows_cards(&a, Some(&nv));
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].vendor, c[0].vram), (Vendor::Nvidia, 4096 * MIB));
        assert_eq!(
            (c[1].vendor, c[1].name.as_str()),
            (Vendor::Intel, "Intel(R) UHD Graphics")
        );
        // Intel's memory never counts
        assert_eq!(class_for(&c, 16 * GIB, None), MachineClass::Gpu4);
        let amd = windows_cards(
            &[(0x1002, "AMD Radeon RX 7600".into(), 8 * GIB, false)],
            None,
        );
        assert_eq!((amd[0].vendor, amd[0].vram), (Vendor::Amd, 8 * GIB));
    }

    #[test]
    fn an_amd_apu_carve_out_on_windows_is_no_card_memory() {
        let apu = windows_cards(
            &[(0x1002, "AMD Radeon(TM) Graphics".into(), 512 * MIB, false)],
            None,
        );
        assert_eq!((apu[0].vendor, apu[0].vram), (Vendor::Amd, 0));
        assert_eq!(class_for(&apu, 16 * GIB, None), MachineClass::Cpu16Plus);
        let card = windows_cards(
            &[(0x1002, "AMD Radeon RX 6500".into(), 2 * GIB, false)],
            None,
        );
        assert_eq!(card[0].vram, 2 * GIB);
    }

    #[test]
    fn only_nvidia_amd_and_apple_hold_models() {
        assert!(Vendor::Apple.holds_models() && Vendor::Nvidia.holds_models());
        assert!(Vendor::Amd.holds_models());
        assert!(!Vendor::Intel.holds_models() && !Vendor::Other.holds_models());
    }

    #[test]
    fn this_laptop_is_gpu4() {
        assert_eq!(class_for(&cards_4gb(), 31 * GIB, None), MachineClass::Gpu4);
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
        assert_eq!(class_for(&card(8), 16 * GIB, None), MachineClass::Gpu8);
        assert_eq!(
            class_for(&card(24), 16 * GIB, None),
            MachineClass::Gpu12Plus
        );
    }

    #[test]
    fn no_card_and_8gb_is_cpu8() {
        assert_eq!(class_for(&[], 8 * GIB, None), MachineClass::Cpu8);
    }

    #[test]
    fn integrated_intel_only_counts_as_no_card() {
        let intel = vec![Card {
            vendor: Vendor::Intel,
            name: "i".into(),
            vram: 0,
        }];
        assert_eq!(class_for(&intel, 32 * GIB, None), MachineClass::Cpu16Plus);
    }

    #[test]
    fn reads_the_pi5_processor_and_board() {
        let t = include_str!("../tests/fixtures/machine/pi5-cpuinfo");
        assert_eq!(parse_cpu(t), ("Arm Cortex-A76".into(), 4));
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("model");
        std::fs::write(
            &f,
            include_bytes!("../tests/fixtures/machine/pi5-device-tree-model"),
        )
        .unwrap();
        assert_eq!(
            read_board(&f).as_deref(),
            Some("Raspberry Pi 5 Model B Rev 1.1")
        );
        assert_eq!(read_board(&d.path().join("none")), None);
    }

    #[test]
    fn reads_apple_silicon_under_asahi() {
        let t = include_str!("../tests/fixtures/machine/asahi-m2-cpuinfo");
        assert_eq!(parse_cpu(t), ("Apple silicon".into(), 8));
    }

    #[test]
    fn other_arm_cores_are_named() {
        let t = |imp: &str, part: &str| {
            format!("processor\t: 0\nCPU implementer\t: {imp}\nCPU part\t: {part}\n")
        };
        assert_eq!(parse_cpu(&t("0x41", "0xd08")).0, "Arm Cortex-A72");
        assert_eq!(parse_cpu(&t("0x41", "0xd03")).0, "Arm Cortex-A53");
        assert_eq!(parse_cpu(&t("0x51", "0x001")).0, "Arm processor");
    }

    #[test]
    fn only_a_pi5_gets_the_pi5_class() {
        let pi5 = Some("Raspberry Pi 5 Model B Rev 1.1");
        assert_eq!(class_for(&[], 8 * GIB, pi5), MachineClass::Pi5);
        assert_eq!(
            class_for(&[], 8 * GIB, Some("Raspberry Pi 4 Model B Rev 1.4")),
            MachineClass::Cpu8
        );
        assert_eq!(
            class_for(&[], 16 * GIB, Some("Apple MacBook Air (13-inch, M2, 2022)")),
            MachineClass::Cpu16Plus
        );
        let cm5 = Some("Raspberry Pi Compute Module 5 Rev 1.0");
        assert_eq!(class_for(&[], 8 * GIB, cm5), MachineClass::Pi5);
        assert_eq!(class_for(&[], 8 * GIB, None), MachineClass::Cpu8);
        assert_eq!(MachineClass::Pi5.as_str(), "pi5");
    }

    #[cfg(unix)]
    #[test]
    fn asahi_vulkan_needs_the_asahi_driver_and_its_icd() {
        let d = tempfile::tempdir().unwrap();
        let drm_with = |name: &str, driver: &str| {
            let root = d.path().join(name);
            let dev = root.join("card0/device");
            let target = d.path().join(format!("{name}-bus/drivers/{driver}"));
            std::fs::create_dir_all(&dev).unwrap();
            std::fs::create_dir_all(&target).unwrap();
            std::os::unix::fs::symlink(&target, dev.join("driver")).unwrap();
            root
        };
        let icd = |name: &str, file: Option<&str>| {
            let dir = d.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(f) = file {
                std::fs::write(dir.join(f), "{}").unwrap();
            }
            dir
        };
        let asahi = drm_with("asahi", "asahi");
        let pi = drm_with("pi", "v3d");
        let with = icd("with", Some("asahi_icd.aarch64.json"));
        let broadcom = icd("broadcom", Some("broadcom_icd.aarch64.json"));
        let empty = icd("empty", None);
        assert!(soc_vulkan(&asahi, &[&empty, &with]));
        assert!(!soc_vulkan(&asahi, &[&empty]));
        assert!(!soc_vulkan(&asahi, &[&d.path().join("nowhere")]));
        assert!(!soc_vulkan(&pi, &[&broadcom]));
        assert!(!soc_vulkan(&pi, &[&with]));
    }
}
