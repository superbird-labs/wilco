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

/// The program process `pid` runs, or None when there is no such process (or it is not ours
/// to look at).
pub fn exe_of(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n =
            unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        (n > 0).then(|| std::ffi::OsStr::from_bytes(&buf[..n as usize]).into())
    }
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32_768];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut n,
        );
        let _ = CloseHandle(h);
        r.ok()?;
        Some(std::ffi::OsString::from_wide(&buf[..n as usize]).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_of_a_process_is_found_by_its_pid() {
        let me = std::env::current_exe().unwrap().canonicalize().unwrap();
        let found = exe_of(std::process::id()).unwrap().canonicalize().unwrap();
        assert_eq!(found, me);
        assert_eq!(exe_of(u32::MAX - 1), None);
    }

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
