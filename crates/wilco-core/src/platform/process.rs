//! Starting and stopping helper processes, per OS.
use std::process::{Child, Command};

/// A command for `program` that opens no console window on Windows. Every program Wilco
/// starts goes through here.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    c
}

/// Held while Wilco starts a process. On Windows a child inherits every handle marked
/// inheritable at that moment: the browser marks its pipe ends so only while holding this, and
/// Wilco's other starts take it, so none of them inherits the browser's pipe.
pub fn starting() -> std::sync::MutexGuard<'static, ()> {
    static STARTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    STARTING.lock().unwrap_or_else(|e| e.into_inner())
}

/// `cmd.spawn()`, holding [`starting`].
pub fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let _starting = starting();
    // the one start that may: the lock is held
    #[allow(clippy::disallowed_methods)]
    cmd.spawn()
}

/// `cmd.output()`, holding [`starting`] only while it starts: nothing read in, its output and
/// errors read back.
pub fn output(cmd: &mut Command) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

/// Every start of Wilco's goes through these, so each takes [`starting`] (clippy.toml forbids
/// `Command`'s own). `output_held` reads nothing in and reads back both outputs, whatever was set.
pub trait HeldStart {
    fn spawn_held(&mut self) -> std::io::Result<Child>;
    fn output_held(&mut self) -> std::io::Result<std::process::Output>;
    fn status_held(&mut self) -> std::io::Result<std::process::ExitStatus>;
}

impl HeldStart for Command {
    fn spawn_held(&mut self) -> std::io::Result<Child> {
        spawn(self)
    }
    fn output_held(&mut self) -> std::io::Result<std::process::Output> {
        output(self)
    }
    fn status_held(&mut self) -> std::io::Result<std::process::ExitStatus> {
        spawn(self)?.wait()
    }
}

/// Process `pid` is running (or is a process we may not look at, on Linux).
pub fn alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        exe_of(pid).is_some()
    }
}

/// Starts `cmd` so that it dies with us, even if we are killed without a chance
/// to clean up. On Linux PDEATHSIG follows the thread that spawns it: call this from a
/// long-lived thread. On macOS the child gets its own process group, for `kill_group`, and a
/// watcher that ends the group when we end (see [`watch_us`]).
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
            match cmd.spawn_held() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(std::time::Duration::from_millis(25))
                }
                r => return r,
            }
        }
        cmd.spawn_held()
    }
    #[cfg(target_os = "macos")]
    {
        watch_us(cmd);
        spawn(cmd)
    }
    // the job `job::tie_children_to_us` put Wilco in ties it
    #[cfg(windows)]
    {
        spawn(cmd)
    }
}

/// The read end of a pipe whose write end only we hold (close-on-exec): when we end, however we
/// end, the kernel closes it and a reader sees the end of the pipe.
#[cfg(unix)]
fn our_end() -> std::io::Result<i32> {
    static PIPE: std::sync::OnceLock<Result<i32, i32>> = std::sync::OnceLock::new();
    let r = PIPE.get_or_init(|| {
        let mut fds = [0; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        for fd in fds {
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        // the write end stays open, unused, for as long as we live
        Ok(fds[0])
    });
    r.map_err(std::io::Error::from_raw_os_error)
}

/// macOS has no PDEATHSIG: `cmd` starts in a process group of its own with a small watcher
/// forked into it, before the program runs. The watcher holds only [`our_end`] and ends the whole
/// group when we end, even by SIGKILL; it ends by itself when the program does. A pipe, not
/// kqueue on our pid: a pid can be reused, a closed pipe cannot be mistaken, and it works the
/// same on every unix (so it is tested on Linux too).
#[cfg(unix)]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn watch_us(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    let end = match our_end() {
        Ok(end) => end,
        Err(e) => return eprintln!("wilco: helpers may outlive Wilco (no pipe to watch): {e}"),
    };
    // the watcher is a bare fork of Wilco: it closes every descriptor Wilco may hold
    let open_max = match unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } {
        // shortcut: an unlimited table is closed to 1M, raise it if a Mac ever has more open
        n if n > 0 => n.min(1 << 20) as i32,
        _ => 4096,
    };
    // SAFETY: only async-signal-safe calls between fork and exec, and no allocation
    unsafe {
        cmd.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let (group, helper) = (libc::getpid(), libc::getpid());
            match libc::fork() {
                -1 => Err(std::io::Error::last_os_error()),
                0 => {
                    for fd in 0..open_max {
                        if fd != end {
                            libc::close(fd);
                        }
                    }
                    let mut p = libc::pollfd {
                        fd: end,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    loop {
                        // POLLHUP: every write end is closed, so we are gone. POLLERR and
                        // POLLNVAL come unasked too and mean the pipe cannot be watched any
                        // more: the group ends then as well, as no helper may outlive us unseen
                        if libc::poll(&mut p, 1, 1000) > 0 {
                            libc::kill(-group, libc::SIGKILL);
                            libc::_exit(0);
                        }
                        if libc::getppid() != helper {
                            libc::_exit(0);
                        }
                    }
                }
                _ => Ok(()),
            }
        });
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

/// Ends process `pid` at once (SIGKILL; on Windows the same as `terminate`).
pub fn kill(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL)
    };
    #[cfg(windows)]
    terminate(pid);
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

    /// Gone, or (on Linux) a zombie waiting for init: either way it runs no more.
    #[cfg(unix)]
    fn gone(pid: u32) -> bool {
        (unsafe { libc::kill(pid as i32, 0) } != 0)
            || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
                s.rsplit(')')
                    .next()
                    .is_some_and(|r| r.trim_start().starts_with('Z'))
            })
    }

    #[cfg(unix)]
    #[test]
    fn watched_child() {
        use std::io::Write;
        if std::env::var_os("WILCO_WATCH_CHILD").is_none() {
            return;
        }
        let mut c = Command::new("sleep");
        c.arg("60")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        watch_us(&mut c);
        let mut c = c.spawn_held().unwrap();
        println!("PID={}", c.id());
        std::io::stdout().flush().unwrap();
        // the test kills this process long before
        std::thread::sleep(std::time::Duration::from_secs(60));
        let _ = c.kill();
        let _ = c.wait();
    }

    #[cfg(unix)]
    #[test]
    fn a_watched_helper_dies_when_wilco_is_killed_outright() {
        use std::io::BufRead;
        let mut me = Command::new(std::env::current_exe().unwrap())
            .args([
                "platform::process::tests::watched_child",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("WILCO_WATCH_CHILD", "1")
            .stdout(std::process::Stdio::piped())
            .spawn_held()
            .unwrap();
        let out = std::io::BufReader::new(me.stdout.take().unwrap());
        let pid: u32 = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| Some(l.split_once("PID=")?.1.trim().to_string()))
            .expect("the child said its helper's pid")
            .parse()
            .unwrap();
        // SIGKILL: no handler, no Drop, nothing of ours runs
        me.kill().unwrap();
        me.wait().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !gone(pid) {
            if std::time::Instant::now() > until {
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                panic!("the helper outlived the process that started it");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_watched_helper_that_ends_leaves_no_watcher() {
        let mut c = Command::new("true");
        watch_us(&mut c);
        let mut c = c.spawn_held().unwrap();
        c.wait().unwrap();
        // the watcher is in the helper's group; it notices its helper is gone within its poll
        let pg = c.id() as i32;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while unsafe { libc::kill(-pg, 0) } == 0 {
            assert!(std::time::Instant::now() < until, "a watcher stayed behind");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[test]
    fn alive_knows_us_and_not_a_made_up_pid() {
        assert!(alive(std::process::id()));
        assert!(!alive(u32::MAX - 1));
    }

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
