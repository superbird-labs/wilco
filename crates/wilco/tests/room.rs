//! `wilco play` and `wilco record` through a voice room, as on a Mac, with the room's canceller
//! faked: no sound device is opened.
#![cfg(all(unix, not(target_os = "linux")))]
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};
#[allow(unused_imports)]
use wilco_core::platform::process::HeldStart;
use wilco_core::room::{Canceller, Room};

/// Hears the room's own voice, and the person saying 1000 all along.
struct Loud(std::sync::Arc<std::sync::Mutex<usize>>);
impl Canceller for Loud {
    fn process(&mut self, far: &[i16], near: &[i16], out: &mut Vec<i16>) {
        *self.0.lock().unwrap() += far.iter().filter(|&&s| s == 500).count();
        out.extend_from_slice(near);
    }
}

fn wav(rate: u32, samples: &[i16]) -> Vec<u8> {
    let mut w = wilco_core::speak::wav_head(rate, samples.len() as u32 * 2);
    w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    w
}

#[test]
fn a_room_no_one_runs_is_said_plainly_and_never_waited_on_for_ever() {
    let d = tempfile::tempdir().unwrap();
    // its FIFOs are there, but the room's process is gone
    let room = Room::make(&d.path().join("room")).unwrap();
    let began = Instant::now();
    let mut play = Command::new(env!("CARGO_BIN_EXE_wilco"))
        .args([
            "play",
            "--target",
            &format!("room:{}", room.dir.display()),
            "-",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn_held()
        .unwrap();
    let _ = play
        .stdin
        .take()
        .unwrap()
        .write_all(&wav(16000, &[500; 1600]));
    let until = Instant::now() + Duration::from_secs(5);
    while play.try_wait().unwrap().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let done = play.try_wait().unwrap();
    if done.is_none() {
        let _ = play.kill();
    }
    let out = play.wait_with_output().unwrap();
    assert!(done.is_some_and(|s| !s.success()), "it ended, failing");
    assert!(began.elapsed() < Duration::from_secs(5));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("The voice room is gone"), "{err}");
}

#[test]
fn the_voice_goes_into_the_room_and_the_mic_comes_out_of_it() {
    let d = tempfile::tempdir().unwrap();
    let room = Room::make(&d.path().join("room")).unwrap();
    let target = format!("room:{}", room.dir.display());
    let out = d.path().join("heard.wav");
    let played = std::sync::Arc::new(std::sync::Mutex::new(0));
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let pump = s.spawn(|| {
            let mut mic = std::iter::repeat_with(|| {
                std::thread::sleep(Duration::from_millis(10));
                vec![1000i16; 480]
            });
            room.pump(&mut Loud(played.clone()), &mut mic, &stop)
        });
        let mut rec = Command::new(env!("CARGO_BIN_EXE_wilco"))
            .args([
                "record",
                "--rate",
                "16000",
                "--channels",
                "1",
                "--target",
                &target,
            ])
            .arg(&out)
            .spawn_held()
            .unwrap();
        // half a second of voice at 16 kHz: the room takes it at its own rate
        let began = Instant::now();
        let mut play = Command::new(env!("CARGO_BIN_EXE_wilco"))
            .args(["play", "--target", &target, "-"])
            .stdin(Stdio::piped())
            .spawn_held()
            .unwrap();
        play.stdin
            .take()
            .unwrap()
            .write_all(&wav(16000, &[500; 8000]))
            .unwrap();
        assert!(play.wait().unwrap().success());
        assert!(
            began.elapsed() >= Duration::from_millis(450),
            "the player ends when its sound has been played: {:?}",
            began.elapsed()
        );
        // the recorder still has the room's last mic pieces to write: stop it once it has them
        let until = Instant::now() + Duration::from_secs(3);
        let len = || std::fs::metadata(&out).map_or(0, |m| m.len());
        while len() <= 44 + 16000 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        unsafe { libc::kill(rec.id() as i32, libc::SIGINT) };
        assert!(rec.wait().unwrap().success());
        // what the player left in the FIFO reaches the speaker side before the room ends
        let until = Instant::now() + Duration::from_secs(3);
        while *played.lock().unwrap() < 12000 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, SeqCst);
        pump.join().unwrap().unwrap();
    });
    // all of it reached the room's speaker side (24 kHz: 12000 samples)
    assert!(
        *played.lock().unwrap() >= 12000,
        "{}",
        played.lock().unwrap()
    );
    let b = std::fs::read(&out).unwrap();
    assert!(
        b.len() > 44 + 16000,
        "about half a second or more: {}",
        b.len()
    );
    let heard: Vec<i16> = b[44..]
        .chunks(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect();
    // after the first sample, which the low-pass going down to 16 kHz starts from silence
    assert!(heard[1..].iter().all(|&s| s == 1000), "the mic, at 16 kHz");
}
