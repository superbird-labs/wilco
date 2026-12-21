//! Browse: the crew drives a real Chromium on the private desk over `--remote-debugging-pipe`.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub mod cdp;
pub mod crew;
pub mod fetch;
pub mod files;
pub mod guard;
#[cfg(any(target_os = "macos", windows))]
pub mod keychain;
pub mod launch;
pub mod logins;
pub mod page;
pub mod proxy;
pub mod receipt;
pub mod refs;
pub mod risk;
pub mod session;
pub mod signin;
pub mod sites;
pub mod snapshot;
pub mod tools;
pub mod walls;

pub use tools::{tools, Caller};

/// Model turns per job, each with Go on.
pub const TURNS: usize = 40;
/// Actions per job, each with Go on.
pub const ACTIONS: usize = 25;
/// Time per job; the clock stops while a card waits.
pub const TIME: Duration = Duration::from_secs(900);
pub const NAVIGATION: Duration = Duration::from_secs(45);
pub const GESTURE: Duration = Duration::from_secs(10);
pub const SNAPSHOT: Duration = Duration::from_secs(30);

/// Wilco's own file picker, for the person: the files they picked, none for Cancel.
pub type Picker = Box<dyn Fn(&AtomicBool) -> Vec<PathBuf> + Send + Sync>;

/// The start of the line a failed show or hide says, before the browser's own reason.
pub const REOPEN_FAILED: &str =
    "The crew's browser could not open again, so Wilco closed it; the next job starts a new one.";

/// The crew's one browser and what the person set for it, shared by the app, the crew's tools
/// and outside callers.
#[derive(Default)]
pub struct Slot {
    pub crew: Mutex<Option<crew::Crew>>,
    /// The job waits for the person: they took over, or a wall, a sign-in page or a dialog paused
    /// it. Every call says so until `give_back`.
    pub taken: AtomicBool,
    /// The person's one approval switch, shared with the rest of Wilco.
    pub mode: Arc<Mutex<crate::config::Approvals>>,
    /// The sending step whose answer went missing: no action runs until the page was looked at
    /// again (`snapshot` or `look`), so it is never sent twice.
    pub latch: Mutex<Option<String>>,
    pub logins: Option<Arc<logins::Logins>>,
    /// The app's picker; without one, `upload` is not offered.
    pub picker: Option<Picker>,
    /// The job paused itself (a wall, a sign-in page, a dialog), rather than the person taking
    /// over: a new job or the dialog's answer lets it go.
    pub paused: AtomicBool,
    /// The newest card's or look's picture, for the person's tray: in memory only.
    pub seen: Mutex<Option<Vec<u8>>>,
    /// Counts the closes (Stop, a new conversation, quit), bumped with `crew` held: a browser
    /// that finished opening after one is closed, not kept.
    pub closes: AtomicU64,
    /// The person's login pick in the tray, for the next job: `Some(None)` signed out,
    /// `Some(Some(id))` that login. Taken by the job that starts; picking it is the consent.
    pub pick: Mutex<Option<Option<String>>>,
    /// Where saved downloads go (under `Wilco/`); none: the person's Downloads folder.
    pub downloads: Mutex<Option<PathBuf>>,
    /// The file the last step saved, for the person's Read it: Rust callers only, never the model.
    pub saved: Mutex<Option<PathBuf>>,
}

impl Slot {
    /// The job pauses itself for the person (a wall, a sign-in page, a dialog).
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        self.taken.store(true, Ordering::SeqCst);
    }

    /// The person takes the browser: every call says so until `give_back`. Off Linux this shows
    /// the crew's headless browser, which can fail.
    pub fn take_over(&self) -> Result<(), String> {
        // the person's own: it lasts until they give it back
        self.paused.store(false, Ordering::SeqCst);
        self.taken.store(true, Ordering::SeqCst);
        self.with_crew(true, |c| {
            c.touch();
            c.take_over()
        })
    }

    /// `f` on the crew. One that must open its browser again to show or hide it (`shown`) is
    /// taken out of the slot meanwhile, so Stop, the tray and the next call never wait seconds
    /// on the lock: a Stop meanwhile closes it once it is back, and one that fails to open again
    /// is closed, so the next job starts a fresh browser.
    fn with_crew(
        &self,
        shown: bool,
        f: impl FnOnce(&mut crew::Crew) -> Result<Option<String>, String>,
    ) -> Result<(), String> {
        let closes = self.closes.load(Ordering::SeqCst);
        let mut held = self.crew.lock().unwrap();
        let Some(c) = held.as_mut() else {
            return Ok(());
        };
        if !c.reopens(shown) {
            return f(c).and_then(|line| line.map_or(Ok(()), Err));
        }
        let mut c = held.take().expect("checked above");
        drop(held);
        let done = f(&mut c);
        let mut held = self.crew.lock().unwrap();
        let closed = self.closes.load(Ordering::SeqCst) != closes || held.is_some();
        match done {
            Ok(line) if !closed => {
                *held = Some(c);
                line.map_or(Ok(()), Err)
            }
            // stopped meanwhile: it closes once the lock is let go
            Ok(_) => {
                drop(held);
                drop(c);
                Ok(())
            }
            Err(e) => {
                drop(held);
                drop(c);
                self.paused.store(false, Ordering::SeqCst);
                self.taken.store(false, Ordering::SeqCst);
                Err(format!("{REOPEN_FAILED} {e}"))
            }
        }
    }

    /// The person gives the browser back; the model's next answer starts with
    /// `crew::GIVEN_BACK`.
    pub fn give_back(&self) -> Result<(), String> {
        let paused = self.taken.load(Ordering::SeqCst);
        let done = self.with_crew(false, |c| {
            let line = c.give_back();
            if paused {
                c.resumed();
            }
            // the idle clock starts again from the hand back
            c.touch();
            line
        });
        self.paused.store(false, Ordering::SeqCst);
        self.taken.store(false, Ordering::SeqCst);
        done
    }
}
