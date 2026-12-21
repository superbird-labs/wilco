//! The Mac's facts: its memory and its chip, from sysctl.
use crate::machine::{apple_machine, Machine};
use std::ffi::CString;

/// The raw bytes of sysctl `name`, None if it has none.
fn sysctl(name: &str) -> Option<Vec<u8>> {
    let c = CString::new(name).ok()?;
    let mut len = 0usize;
    let p = std::ptr::null_mut();
    if unsafe { libc::sysctlbyname(c.as_ptr(), p, &mut len, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    let r = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0).then(|| {
        buf.truncate(len);
        buf
    })
}

fn chip() -> String {
    sysctl("machdep.cpu.brand_string")
        .map(|b| {
            String::from_utf8_lossy(&b)
                .trim_end_matches('\0')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Apple silicon".into())
}

pub fn detect() -> Machine {
    let memsize = sysctl("hw.memsize")
        .and_then(|b| Some(u64::from_ne_bytes(b.get(..8)?.try_into().ok()?)))
        .unwrap_or(0);
    apple_machine(memsize, &chip())
}

/// The chip's name and how many threads run at once.
pub fn cpu() -> (String, usize) {
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    (chip(), threads)
}
