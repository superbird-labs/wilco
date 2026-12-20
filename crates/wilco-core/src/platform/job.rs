//! Windows job objects: the helpers Wilco starts die with it, and a helper can be held to a
//! memory and process limit (what PDEATHSIG, process groups and setrlimit do on unix).
use std::io;
use std::process::Child;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// A job object, closed on drop (which ends its processes when it kills on close).
pub struct Job(HANDLE);

// the handle is only passed to the kernel, from any thread
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// A job whose processes end when it closes (`kill_on_close`), each held to `memory` bytes
    /// of committed memory, with at most `processes` at once.
    pub fn new(
        kill_on_close: bool,
        memory: Option<u64>,
        processes: Option<u32>,
    ) -> io::Result<Job> {
        let mut flags = JOB_OBJECT_LIMIT(0);
        if kill_on_close {
            flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        Job::with(flags, memory, processes)
    }

    fn with(
        mut flags: JOB_OBJECT_LIMIT,
        memory: Option<u64>,
        processes: Option<u32>,
    ) -> io::Result<Job> {
        let job = Job(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(io::Error::other)?);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        if let Some(m) = memory {
            flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = usize::try_from(m).unwrap_or(usize::MAX);
        }
        if let Some(n) = processes {
            flags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            info.BasicLimitInformation.ActiveProcessLimit = n;
        }
        info.BasicLimitInformation.LimitFlags = flags;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(io::Error::other)?;
        Ok(job)
    }

    /// Puts `child` in the job.
    pub fn add(&self, child: &Child) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
            .map_err(io::Error::other)
    }

    /// Whether any process in the job still runs.
    pub fn active(&self) -> bool {
        use windows::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe {
            QueryInformationJobObject(
                Some(self.0),
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        }
        .is_ok_and(|_| info.ActiveProcesses > 0)
    }

    /// Ends every process in the job now.
    pub fn kill(&self) {
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Puts this process in a job that ends everything it starts when it ends, however it ends.
/// Children may still break away (the person's own windows, opened with
/// `CREATE_BREAKAWAY_FROM_JOB`). Once per process; later calls do nothing.
pub fn tie_children_to_us() -> io::Result<()> {
    static TIED: OnceLock<Result<(), String>> = OnceLock::new();
    TIED.get_or_init(|| {
        let job = Job::with(
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
        unsafe { AssignProcessToJobObject(job.0, GetCurrentProcess()) }
            .map_err(|e| e.to_string())?;
        // kept open for as long as we live: the kernel closes it when we end, and the job with it
        std::mem::forget(job);
        Ok(())
    })
    .clone()
    .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::process::HeldStart;
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};

    /// This test binary again, running only test `name`, with `env` set.
    fn me(name: &str, env: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(env, "1");
        c
    }

    #[test]
    fn job_child() {
        if std::env::var_os("WILCO_JOB_CHILD").is_none() {
            return;
        }
        tie_children_to_us().unwrap();
        let ping = Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn_held()
            .unwrap();
        println!("PID={}", ping.id());
        std::io::stdout().flush().unwrap();
        std::process::exit(0);
    }

    #[test]
    fn a_child_of_a_tied_process_dies_when_it_exits() {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        let out = me("platform::job::tests::job_child", "WILCO_JOB_CHILD")
            .output_held()
            .unwrap();
        // the test harness may print the test's name on the same line first
        let text = String::from_utf8_lossy(&out.stdout);
        let pid: u32 = text
            .lines()
            .find_map(|l| Some(l.split_once("PID=")?.1.trim()))
            .expect("the child said its ping's pid")
            .parse()
            .unwrap();
        // already gone: it could not even be opened
        let Ok(h) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
            return;
        };
        let ended = unsafe { WaitForSingleObject(h, 5000) } == WAIT_OBJECT_0;
        let _ = unsafe { CloseHandle(h) };
        assert!(ended, "the ping outlived the process that started it");
    }

    #[test]
    fn job_eater() {
        if std::env::var_os("WILCO_JOB_EAT").is_none() {
            return;
        }
        // wait until the parent has put us in the job
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line).unwrap();
        let mut v = vec![0u8; 256 << 20];
        for i in (0..v.len()).step_by(4096) {
            v[i] = 1;
        }
        std::hint::black_box(&v);
        std::process::exit(0);
    }

    #[test]
    fn a_memory_capped_job_stops_a_child_that_asks_for_more() {
        let job = Job::new(true, Some(64 << 20), None).unwrap();
        let mut child = me("platform::job::tests::job_eater", "WILCO_JOB_EAT")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn_held()
            .unwrap();
        job.add(&child).unwrap();
        child.stdin.take().unwrap().write_all(b"go\n").unwrap();
        assert!(!child.wait().unwrap().success());
    }
}
