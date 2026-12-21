// what a job shows and how it ended: on every OS, as a Linux computer's sheets carry them
pub mod event;
pub mod git;
pub mod ledger;
#[cfg(target_os = "linux")]
pub mod net;
pub mod paths;
pub mod risk;
pub mod sandbox;
#[cfg(unix)]
pub mod seatbelt;
pub mod shell;
pub mod snapshot;
pub mod tools;
// the file tools' safe opens on Windows; unix's are in tools
#[cfg(windows)]
pub(crate) mod fsx_win;

/// Drops pasta's start-up line from a job's output; only Linux starts pasta.
#[cfg(target_os = "linux")]
pub(crate) use net::NoiseFilter;

/// No pasta off Linux: the output passes as it is.
#[cfg(not(target_os = "linux"))]
pub(crate) struct NoiseFilter;

#[cfg(not(target_os = "linux"))]
impl NoiseFilter {
    pub(crate) fn new(_net: bool) -> Self {
        NoiseFilter
    }
    pub(crate) fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        data.to_vec()
    }
    pub(crate) fn end(&mut self) -> Vec<u8> {
        vec![]
    }
}
