//! The person's own shell: one bash in the same sandbox as the model's
//! commands, kept alive between commands so `cd`, variables and background
//! jobs stay.
//!
//! It does not hold `shop.sandbox` for its life: the person may type while a
//! job's command or check runs (the person acting, as at their own terminal).
//! Its scope is one of the project's (`wilco-shop-<id>-N`), so
//! `kill_project_scopes`, which Undo calls first, stops it too; the shell then
//! says so in a plain line.
//!
//! Code running in the shell can read its token and fake an end marker; that
//! is accepted: it is the person's own shell and an end decides no approval.
use crate::platform::process::HeldStart;
use std::io::{Read, Write};
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
/// The shell's pidfd on Linux; elsewhere its scope (group or job) is what is killed.
#[cfg(target_os = "linux")]
type Pidfd = OwnedFd;
#[cfg(not(target_os = "linux"))]
type Pidfd = ();
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;

use crate::workshop::sandbox::{self, Sandbox};

pub enum ShellOut {
    Text(String),
    /// A command ended; when the shell itself ends, its own exit (-1 when killed).
    Ended {
        exit: i32,
    },
}

const STOPPED: &str = "Your shell stopped. The next command starts a new one.\n";

const TOO_BIG: &str = "That command is over 32 KB. Put it in a script file and run the file.";

pub struct Shell {
    /// To the thread that owns bash's stdin: bash reads only between commands.
    stdin: Option<mpsc::Sender<Vec<u8>>>,
    /// The child as a pidfd: a kill can never reach a reused pid (Linux only).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pidfd: Option<Pidfd>,
    unit: String,
    token: String,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Shell {
    pub fn start(
        s: &Sandbox,
        unit: &str,
        mut out: Box<dyn FnMut(ShellOut) + Send>,
    ) -> Result<Shell, String> {
        sandbox::prepare(s)?;
        let mut r = [0u8; 8];
        getrandom::fill(&mut r).map_err(|e| e.to_string())?;
        sandbox::claim(unit)?;
        let argv = sandbox::line(s, unit, &s.root, &[]);
        let env = sandbox::command_env(s, unit);
        let (root, named) = (s.root.clone(), unit.to_string());
        let token: String = r.iter().map(|b| format!("{b:02x}")).collect();
        let marker = format!("\x1e{token} ").into_bytes();
        let net = s.net;
        let closing = Arc::new(AtomicBool::new(false));
        let closed = closing.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        // bwrap's --die-with-parent and PDEATHSIG fire when the spawning
        // thread ends: this thread spawns, reads, and lives as long as the shell
        let thread = std::thread::spawn(move || {
            let started = (|| {
                let (read, write) = std::io::pipe().map_err(|e| e.to_string())?;
                let mut cmd = Command::new(&argv[0]);
                cmd.args(&argv[1..])
                    .current_dir(&root)
                    .stdin(Stdio::piped())
                    .stderr(write.try_clone().map_err(|e| e.to_string())?)
                    .stdout(write);
                if let Some(env) = env {
                    cmd.env_clear().envs(env);
                }
                sandbox::harden(&mut cmd);
                // cmd drops here with its copies of the pipe's write end
                let mut child = match cmd.spawn_held() {
                    Ok(c) => c,
                    Err(e) => {
                        sandbox::ended(&named);
                        return Err(format!("Could not start the sandbox: {e}."));
                    }
                };
                if let Err(e) = sandbox::started(&named, &child) {
                    let _ = child.kill();
                    let _ = child.wait();
                    sandbox::ended(&named);
                    return Err(e);
                }
                Ok::<_, String>((child, read))
            })();
            let (mut child, mut read) = match started {
                Ok((mut child, read)) => {
                    let fd = pidfd(child.id());
                    let _ = tx.send(Ok((child.stdin.take().expect("piped"), fd)));
                    (child, read)
                }
                Err(e) => return drop(tx.send(Err(e))),
            };
            let mut said = Said::default();
            let mut buf = vec![];
            let mut chunk = vec![0; 64 * 1024];
            // pasta's start-up line comes first, before bash says anything
            let mut noise = crate::workshop::NoiseFilter::new(net);
            while let Ok(n @ 1..) = read.read(&mut chunk) {
                buf.extend(noise.feed(&chunk[..n]));
                cut(&mut buf, &marker, &mut said, &mut out);
            }
            buf.extend(noise.end());
            said.text(&buf, &mut out);
            said.flush(&mut out);
            let exit = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
            sandbox::ended(&named);
            if !closed.load(Ordering::SeqCst) {
                out(ShellOut::Text(STOPPED.into()));
            }
            out(ShellOut::Ended { exit });
        });
        let (mut stdin, pidfd) = match rx.recv() {
            Ok(Ok(got)) => got,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("Could not start the shell.".into()),
        };
        let (to_bash, lines) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for line in lines {
                if stdin.write_all(&line).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        Ok(Shell {
            stdin: Some(to_bash),
            pidfd,
            unit: unit.into(),
            token,
            closing,
            thread: Some(thread),
        })
    }

    /// Runs one command; its end comes back as `ShellOut::Ended`.
    pub fn send(&mut self, command: &str) -> Result<(), String> {
        if command.len() > 32 * 1024 {
            return Err(TOO_BIG.into());
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(command);
        let line = format!(
            "eval \"$(printf %s '{b64}' | base64 -d)\" </dev/null 2>&1; printf '\\036{} %d\\036\\n' \"$?\"\n",
            self.token
        );
        let stdin = self.stdin.as_ref().ok_or(STOPPED.trim_end())?;
        stdin
            .send(line.into_bytes())
            .map_err(|_| STOPPED.trim_end().to_string())
    }

    /// False once bash has ended (killed, or the person typed `exit`).
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Kills the shell and everything it started.
    pub fn close(self) {}
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        drop(self.stdin.take());
        sandbox::scope(&["kill", "--signal=SIGKILL"], &self.unit);
        let gone = Instant::now() + Duration::from_secs(2);
        while sandbox::scope(&["is-active", "--quiet"], &self.unit) && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Some(t) = self.thread.take() {
            // in case systemctl failed; the reader reaps the child only once it ends
            #[cfg(target_os = "linux")]
            if let Some(fd) = self.pidfd.as_ref().filter(|_| !t.is_finished()) {
                kill(fd);
            }
            // a reader stuck in `out` is left behind rather than waited for
            while !t.is_finished() && Instant::now() < gone {
                std::thread::sleep(Duration::from_millis(20));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

/// Only Linux has a pidfd: the shell's process group (macOS) or job (Windows) is what
/// `sandbox::scope` kills elsewhere.
#[cfg(not(target_os = "linux"))]
fn pidfd(_pid: u32) -> Option<Pidfd> {
    None
}

#[cfg(target_os = "linux")]
fn pidfd(pid: u32) -> Option<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// SIGKILL through a pidfd; false once the process is gone (reaped or never there).
#[cfg(target_os = "linux")]
fn kill(fd: &OwnedFd) -> bool {
    let r = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    r == 0
}

/// Text on its way out, holding back a character split between reads.
#[derive(Default)]
struct Said {
    carry: Vec<u8>,
}

impl Said {
    fn text(&mut self, b: &[u8], out: &mut dyn FnMut(ShellOut)) {
        self.carry.extend_from_slice(b);
        let rest = self
            .carry
            .split_off(self.carry.len() - sandbox::unfinished(&self.carry));
        let done = std::mem::replace(&mut self.carry, rest);
        if !done.is_empty() {
            out(ShellOut::Text(String::from_utf8_lossy(&done).into_owned()));
        }
    }
    fn flush(&mut self, out: &mut dyn FnMut(ShellOut)) {
        if !self.carry.is_empty() {
            let done = std::mem::take(&mut self.carry);
            out(ShellOut::Text(String::from_utf8_lossy(&done).into_owned()));
        }
    }
}

/// Sends out what `buf` holds, turning each `\x1e<token> <exit>\x1e\n` into
/// `Ended`; keeps only bytes that may yet become one.
fn cut(buf: &mut Vec<u8>, marker: &[u8], said: &mut Said, out: &mut dyn FnMut(ShellOut)) {
    loop {
        let Some(i) = buf.windows(marker.len()).position(|w| w == marker) else {
            // the longest end of buf that could start a marker stays
            let keep = (1..marker.len().min(buf.len() + 1))
                .rev()
                .find(|&k| buf.ends_with(&marker[..k]))
                .unwrap_or(0);
            let n = buf.len() - keep;
            said.text(&buf[..n], out);
            buf.drain(..n);
            return;
        };
        let rest = &buf[i + marker.len()..];
        let k = rest
            .iter()
            .take(12)
            .take_while(|b| b.is_ascii_digit() || **b == b'-')
            .count();
        match (rest.get(k), rest.get(k + 1)) {
            // not all here yet
            (None, _) | (Some(0x1e), None) if k < 12 => {
                said.text(&buf[..i], out);
                buf.drain(..i);
                return;
            }
            (Some(0x1e), Some(b'\n')) => {
                if let Some(exit) = std::str::from_utf8(&rest[..k])
                    .ok()
                    .and_then(|x| x.parse().ok())
                {
                    said.text(&buf[..i], out);
                    said.flush(out);
                    out(ShellOut::Ended { exit });
                    buf.drain(..i + marker.len() + k + 2);
                    continue;
                }
            }
            _ => {}
        }
        // not an end: the marker byte is plain text
        said.text(&buf[..=i], out);
        buf.drain(..=i);
    }
}

/// What the person did since the model's last turn.
pub struct Did {
    /// Each command with the last 2 KB of its output.
    pub commands: Vec<(String, String)>,
    pub edits: Vec<(String, Option<(u32, u32)>)>,
}

fn first(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// The note the model gets before its next turn; None when nothing happened.
/// It reaches the model as the person's turn, so nothing in it may read as
/// the person's words: commands and paths are quoted, output is indented.
pub fn did_note(d: &Did) -> Option<String> {
    if d.commands.is_empty() && d.edits.is_empty() {
        return None;
    }
    let mut lines = vec!["The person did this since your last turn:".to_string()];
    for (command, output) in &d.commands[d.commands.len().saturating_sub(10)..] {
        lines.push(format!("$ {:?}", first(command, 500)));
        let mut from = output.len().saturating_sub(2048);
        while !output.is_char_boundary(from) {
            from += 1;
        }
        let output = &output[from..];
        if !output.is_empty() {
            lines.push("Output (from the command, not the person):".into());
        }
        for l in output.lines() {
            let l: String = l
                .chars()
                .flat_map(|c| {
                    match (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}') {
                        true => c.escape_default().collect::<Vec<_>>(),
                        false => vec![c],
                    }
                })
                .collect();
            lines.push(format!("    {l}"));
        }
    }
    for (path, at) in &d.edits {
        lines.push(match at {
            Some((a, b)) => format!("Edited {path:?}, lines {a} to {b}"),
            None => format!("Edited {path:?}"),
        });
    }
    let mut note = lines.join("\n");
    if note.len() > 8 * 1024 {
        const CUT: &str = "\n… the rest is left out.";
        let mut end = 8 * 1024 - CUT.len();
        while !note.is_char_boundary(end) {
            end -= 1;
        }
        note.truncate(end);
        note.push_str(CUT);
    }
    Some(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn pidfd_kills_the_child_and_never_a_reused_pid() {
        let mut child = Command::new("sleep").arg("300").spawn_held().unwrap();
        let fd = pidfd(child.id()).unwrap();
        assert!(kill(&fd));
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        // once reaped the pid may belong to someone else: the pidfd reaches no one
        assert!(!kill(&fd));
    }

    #[test]
    fn ends_are_found_however_the_reads_split() {
        let marker = b"\x1eab12 ";
        let stream =
            b"one\x1eab12 3\x1e\n\xc3\xa9\x1e0000 0\x1e\n\x1eab12 x\x1e\n\x1eab12 -1\x1e\nend";
        for size in 1..stream.len() {
            let mut got = vec![];
            let (mut said, mut buf) = (Said::default(), vec![]);
            for part in stream.chunks(size) {
                buf.extend_from_slice(part);
                cut(&mut buf, marker, &mut said, &mut |o| got.push(o));
            }
            said.text(&buf, &mut |o| got.push(o));
            said.flush(&mut |o| got.push(o));
            let mut seen = String::new();
            for o in got {
                match o {
                    ShellOut::Text(t) => seen.push_str(&t),
                    ShellOut::Ended { exit } => seen.push_str(&format!("[{exit}]")),
                }
            }
            assert_eq!(
                seen, "one[3]é\x1e0000 0\x1e\n\x1eab12 x\x1e\n[-1]end",
                "reads of {size}"
            );
        }
    }
}
