//! Windows' facts: memory from GlobalMemoryStatusEx, cards from DXGI (and nvidia-smi for an
//! NVIDIA card's name, memory and driver), the processor's name from the registry.
use crate::machine::{class_for, nvidia_smi, windows_cards, Machine};
use windows::core::w;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

fn total_ram() -> u64 {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut m) }.map_or(0, |_| m.ullTotalPhys)
}

/// Each adapter as `(PCI vendor id, description, dedicated memory, software)`.
fn adapters() -> Vec<(u32, String, u64, bool)> {
    let Ok(f) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return vec![];
    };
    (0..)
        .map_while(|i| unsafe { f.EnumAdapters1(i) }.ok())
        .filter_map(|a| unsafe { a.GetDesc1() }.ok())
        .map(|d| {
            let n = d.Description.iter().position(|&c| c == 0).unwrap_or(128);
            (
                d.VendorId,
                String::from_utf16_lossy(&d.Description[..n]),
                d.DedicatedVideoMemory as u64,
                d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            )
        })
        .collect()
}

pub fn detect() -> Machine {
    let ram = total_ram();
    let nv = nvidia_smi();
    let cards = windows_cards(&adapters(), nv.as_ref());
    Machine {
        ram,
        class: class_for(&cards, ram, None),
        cards,
        nvidia_driver: nv.map(|n| n.2),
        board: None,
        soc_vulkan: false,
    }
}

/// The processor's name and how many threads run at once.
pub fn cpu() -> (String, usize) {
    let mut buf = [0u16; 256];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    let name = if r.is_ok() {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    } else {
        String::new()
    };
    (
        name,
        std::thread::available_parallelism().map_or(0, |n| n.get()),
    )
}
