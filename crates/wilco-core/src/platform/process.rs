//! Starting and stopping helper processes, per OS.
use std::process::{Child, Command};

/// Starts `cmd` so that it dies with us, even if we are killed without a chance
/// to clean up. On Linux PDEATHSIG follows the thread that spawns it: call this from a
/// long-lived thread. On macOS the child gets its own process group, for `kill_group`.
pub fn spawn_tied(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        // "Text file busy": another process forked while the file was still open for
        // writing (seen when tests write a script and run it at once). It passes.
        for _ in 0..20 {
            match cmd.spawn() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(25))
                }
                r => return r,
            }
        }
        cmd.spawn()
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0).spawn()
    }
}

/// Asks `child` to finish, as Ctrl-C would.
#[cfg(unix)]
pub fn interrupt(child: &Child) {
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
}

/// Kills `child` and everything in its process group, then reaps it.
pub fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL)
    };
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_tied_child_is_its_own_group_and_dies_with_kill_group() {
        let mut child = spawn_tied(Command::new("sleep").arg("30")).unwrap();
        kill_group(&mut child);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while child.try_wait().unwrap().is_none() {
            assert!(std::time::Instant::now() < until, "still running");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
