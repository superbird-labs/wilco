//! A voice room: the speaker and the microphone of a spoken conversation, joined through an
//! echo canceller in a process of its own (`wilco voice-room`), as PipeWire's canceller is on
//! Linux. What is played goes in at `<dir>/speaker`; the microphone, with that taken out, comes
//! out at `<dir>/mic`. Both are FIFOs of raw 16-bit mono at [`RATE`].
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// What `wilco play` and `wilco record` are given as a target to use a room: `room:<dir>`.
pub const ROOM: &str = "room:";

/// Made in the room's folder once its sound unit runs: before that, it is not ready.
pub const READY: &str = "ready";

/// The rate of both FIFOs: the voice's own, so it is not made duller on the way.
pub const RATE: u32 = 24000;

/// Takes what is played (`far`) out of what the microphone heard (`near`), into `out`.
pub trait Canceller {
    fn process(&mut self, far: &[i16], near: &[i16], out: &mut Vec<i16>);
    /// No player is on the speaker FIFO (it ended, or was stopped for a cut-in): what is still
    /// waiting to be played goes, so the voice stops at once.
    fn far_ended(&mut self) {}
}

pub struct Room {
    pub dir: PathBuf,
}

impl Room {
    /// A new private folder `dir` (0700) with its two FIFOs (0600); never one already there.
    pub fn make(dir: &Path) -> io::Result<Room> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        for f in ["speaker", "mic"] {
            let p = std::ffi::CString::new(dir.join(f).as_os_str().as_bytes())?;
            if unsafe { libc::mkfifo(p.as_ptr(), 0o600) } != 0 {
                let e = io::Error::last_os_error();
                let _ = std::fs::remove_dir_all(dir);
                return Err(e);
            }
        }
        Ok(Room {
            dir: dir.to_path_buf(),
        })
    }

    /// Joins them until `mic` ends or `stop` is set: for each piece the microphone heard, as
    /// much of what was played as that piece is long goes through `c` with it, and what comes
    /// out goes to the mic FIFO if anyone reads it. The FIFOs and the folder go at the end.
    pub fn pump(
        &self,
        c: &mut dyn Canceller,
        mic: &mut dyn Iterator<Item = Vec<i16>>,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        let r = self.pumped(c, mic, stop);
        let _ = std::fs::remove_dir_all(&self.dir);
        r
    }

    fn pumped(
        &self,
        c: &mut dyn Canceller,
        mic: &mut dyn Iterator<Item = Vec<i16>>,
        stop: &AtomicBool,
    ) -> io::Result<()> {
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        let open = |name: &str, write: bool| {
            std::fs::OpenOptions::new()
                .read(!write)
                .write(write)
                .custom_flags(libc::O_NONBLOCK)
                .open(self.dir.join(name))
        };
        // read without waiting: empty, or no player at all, is silence
        let mut speaker = open("speaker", false)?;
        let (mut far, mut out) = (Vec::<u8>::new(), Vec::new());
        // opened when someone reads it; gone again when they stop
        let mut reader: Option<std::fs::File> = None;
        let mut unsent = Vec::<u8>::new();
        let mut buf = vec![0u8; 8192];
        for near in mic {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            while far.len() < near.len() * 2 {
                let want = (near.len() * 2 - far.len()).min(buf.len());
                match speaker.read(&mut buf[..want]) {
                    Ok(n) if n > 0 => far.extend_from_slice(&buf[..n]),
                    // no writer: none plays now
                    Ok(_) => {
                        far.clear();
                        c.far_ended();
                        break;
                    }
                    // a player there, with nothing new yet
                    Err(_) => break,
                }
            }
            let whole = far.len() / 2 * 2;
            let played: Vec<i16> = far
                .drain(..whole)
                .as_slice()
                .chunks(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            out.clear();
            c.process(&played, &near, &mut out);
            if reader.is_none() {
                // ENXIO: no one reads the microphone now
                reader = open("mic", true).ok();
            }
            if let Some(r) = reader.as_mut() {
                unsent.extend(out.iter().flat_map(|v| v.to_le_bytes()));
                match r.write(&unsent) {
                    // a part written is kept track of, so the samples stay whole
                    Ok(n) => drop(unsent.drain(..n)),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    // the reader went
                    Err(_) => {
                        reader = None;
                        unsent.clear();
                    }
                }
                // a reader too slow loses the oldest, never more than a second behind
                let over = unsent.len().saturating_sub(RATE as usize * 2) / 2 * 2;
                unsent.drain(..over);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};

    struct Pass;
    impl Canceller for Pass {
        fn process(&mut self, _f: &[i16], n: &[i16], o: &mut Vec<i16>) {
            o.extend_from_slice(n)
        }
    }

    struct Subtract;
    impl Canceller for Subtract {
        fn process(&mut self, f: &[i16], n: &[i16], o: &mut Vec<i16>) {
            o.extend(
                n.iter()
                    .zip(f.iter().chain(std::iter::repeat(&0)))
                    .map(|(a, b)| a - b),
            )
        }
    }

    fn bytes(s: &[i16]) -> Vec<u8> {
        s.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The mic FIFO opened to read without waiting, as `wilco record` does.
    fn mic_reader(room: &Room) -> std::fs::File {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(room.dir.join("mic"))
            .unwrap()
    }

    fn read_for(f: &mut std::fs::File, want: usize, within: Duration) -> Vec<u8> {
        let (mut got, until) = (vec![], Instant::now() + within);
        let mut buf = [0u8; 4096];
        while got.len() < want && Instant::now() < until {
            match f.read(&mut buf) {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        got
    }

    #[test]
    fn what_is_played_goes_out_and_the_cleaned_mic_comes_back() {
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let mut mic = mic_reader(&room);
        let speaker = room.dir.join("speaker");
        let played = std::thread::spawn(move || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(speaker)
                .unwrap()
                .write_all(&bytes(&[100; 320]))
                .unwrap()
        });
        // the microphone hears the voice once it has been played
        let mut heard = std::iter::once(()).map(|_| {
            std::thread::sleep(Duration::from_millis(300));
            vec![100i16; 320]
        });
        room.pump(&mut Subtract, &mut heard, &AtomicBool::new(false))
            .unwrap();
        played.join().unwrap();
        assert_eq!(
            read_for(&mut mic, 640, Duration::from_secs(2)),
            bytes(&[0; 320])
        );
    }

    #[test]
    fn with_nothing_played_the_mic_comes_back_as_heard() {
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let mut mic = mic_reader(&room);
        let mut heard = std::iter::once(vec![7i16; 160]);
        room.pump(&mut Pass, &mut heard, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(
            read_for(&mut mic, 320, Duration::from_secs(2)),
            bytes(&[7; 160])
        );
    }

    #[test]
    fn no_one_reading_the_mic_is_not_an_error() {
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let mut heard = std::iter::repeat_n(vec![1i16; 160], 3);
        room.pump(&mut Pass, &mut heard, &AtomicBool::new(false))
            .unwrap();
    }

    /// Hears when the player goes.
    struct Ends(bool);
    impl Canceller for Ends {
        fn process(&mut self, _f: &[i16], n: &[i16], o: &mut Vec<i16>) {
            o.extend_from_slice(n)
        }
        fn far_ended(&mut self) {
            self.0 = true;
        }
    }

    #[test]
    fn a_player_that_goes_is_told_to_the_canceller_so_its_voice_stops_at_once() {
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let speaker = room.dir.join("speaker");
        let played = std::thread::spawn(move || {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .open(speaker)
                .unwrap();
            f.write_all(&bytes(&[5; 100])).unwrap();
            // the player is stopped: its end of the FIFO closes
        });
        let mut heard = std::iter::repeat_n((), 5).map(|_| {
            std::thread::sleep(Duration::from_millis(60));
            vec![0i16; 240]
        });
        let mut c = Ends(false);
        room.pump(&mut c, &mut heard, &AtomicBool::new(false))
            .unwrap();
        played.join().unwrap();
        assert!(c.0);
    }

    #[test]
    fn the_room_is_private() {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&room.dir), 0o700);
        for f in ["speaker", "mic"] {
            let p = room.dir.join(f);
            assert!(std::fs::metadata(&p).unwrap().file_type().is_fifo(), "{f}");
            assert_eq!(mode(&p), 0o600, "{f}");
        }
        // a room is never made in a folder that is there already
        assert!(Room::make(&room.dir).is_err());
    }

    #[test]
    fn stop_ends_the_pump_and_removes_the_fifos() {
        let d = tempfile::tempdir().unwrap();
        let room = Room::make(&d.path().join("room")).unwrap();
        let stop = AtomicBool::new(false);
        let began = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, SeqCst);
            });
            // a microphone that never ends, coming in 10 ms pieces
            let mut heard = std::iter::repeat_with(|| {
                std::thread::sleep(Duration::from_millis(10));
                vec![0i16; 240]
            });
            room.pump(&mut Pass, &mut heard, &stop).unwrap();
        });
        assert!(began.elapsed() < Duration::from_secs(2));
        assert!(!room.dir.join("speaker").exists());
        assert!(!room.dir.join("mic").exists());
        assert!(!room.dir.exists());
    }
}
