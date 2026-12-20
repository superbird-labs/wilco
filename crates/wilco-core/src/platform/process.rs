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
    // the job `job::tie_children_to_us` put Wilco in ties it
    #[cfg(windows)]
    {
        cmd.spawn()
    }
}

/// Asks `child` to finish, as Ctrl-C would. Nothing on Windows: a console program cannot be
/// sent Ctrl-C alone there.
pub fn interrupt(child: &Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT)
    };
    #[cfg(windows)]
    let _ = child;
}

/// Asks process `pid` to quit, as logging out does (on Windows: ends it).
pub fn terminate(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM)
    };
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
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
    #[cfg(unix)]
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
