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
