//! `wilco play` and `wilco record` where there is no PipeWire: the sound devices through cpal.
//! They take pw-play's and pw-record's arguments, so the calling code is the same on every OS.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
#[cfg(unix)]
use wilco_core::room::{RATE, ROOM};
use wilco_core::sound;

/// The device named `name`, or the default one; a named one never falls back to the default.
fn device(name: Option<&str>, input: bool) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    let what = if input { "microphone" } else { "speaker" };
    match name {
        None => if input {
            host.default_input_device()
        } else {
            host.default_output_device()
        }
        .ok_or(format!(
            "There is no {what} to use. Plug one in, or choose one in the system's sound settings."
        )),
        Some(n) => {
            let mut all = if input {
                host.input_devices()
            } else {
                host.output_devices()
            }
            .map_err(|e| e.to_string())?;
            all.find(|d| d.name().is_ok_and(|x| x == n)).ok_or(format!(
                "The {what} \"{n}\" is not here. Choose another in Settings."
            ))
        }
    }
}

/// The default speaker's name, for knowing headphones.
pub fn default_output_name() -> Option<String> {
    cpal::default_host().default_output_device()?.name().ok()
}

/// `wilco play [--target T] -`: a 16-bit WAV from standard input, played as it comes; into a
/// voice room when T is `room:<dir>`.
pub fn play(args: &[String]) -> Result<(), String> {
    let a = sound::play_args(args)?;
    #[cfg(unix)]
    if let Some(dir) = a.target.as_deref().and_then(|t| t.strip_prefix(ROOM)) {
        return play_into_room(std::path::Path::new(dir));
    }
    let dev = device(a.target.as_deref(), false)?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let (out_rate, out_ch) = (cfg.sample_rate().0, cfg.channels());
    let queue = Arc::new(Mutex::new(VecDeque::<f32>::new()));
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => out_stream::<f32>(&dev, &cfg.config(), out_ch, queue.clone()),
        SampleFormat::I16 => out_stream::<i16>(&dev, &cfg.config(), out_ch, queue.clone()),
        SampleFormat::U16 => out_stream::<u16>(&dev, &cfg.config(), out_ch, queue.clone()),
        SampleFormat::I32 => out_stream::<i32>(&dev, &cfg.config(), out_ch, queue.clone()),
        f => {
            return Err(format!(
                "The speaker wants {f} sound, which Wilco cannot make yet."
            ))
        }
    }?;
    stream.play().map_err(|e| e.to_string())?;
    read_wav(out_rate, &mut |mono| {
        queue
            .lock()
            .unwrap()
            .extend(mono.iter().map(|&v| v as f32 / 32768.0));
        Ok(())
    })?;
    while !queue.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    // what the device still holds
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

/// What is done with each mono piece of sound.
type Each<'a> = dyn FnMut(&[i16]) -> Result<(), String> + 'a;

/// The WAV on standard input, as mono pieces at rate `to`, as they come; one resampler for
/// all of it, so the pieces join without a click.
fn read_wav(to: u32, each: &mut Each) -> Result<(), String> {
    let mut input = std::io::stdin().lock();
    let mut head = Vec::new();
    let mut buf = vec![0u8; 8192];
    let (rate, channels, at) = loop {
        if let Some(f) = sound::wav_format(&head) {
            break f;
        }
        let n = input.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 || head.len() > 1 << 16 {
            return Err("What came is not a 16-bit WAV sound.".into());
        }
        head.extend_from_slice(&buf[..n]);
    };
    let mut pending = head[at..].to_vec();
    let (mut rs, mut out) = (sound::Resampler::new(rate, to), vec![]);
    loop {
        // whole frames only; a byte left over waits for the next read
        let whole = pending.len() / (2 * channels as usize) * (2 * channels as usize);
        if whole > 0 {
            // the channels averaged in whole numbers: a mono voice comes through exactly
            let mono: Vec<i16> = pending[..whole]
                .chunks(2 * channels as usize)
                .map(|f| {
                    let sum: i32 = f
                        .chunks(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as i32)
                        .sum();
                    (sum / channels as i32) as i16
                })
                .collect();
            out.clear();
            rs.push(&mono, &mut out);
            each(&out)?;
            pending.drain(..whole);
        }
        let n = input.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            out.clear();
            rs.finish(&mut out);
            return each(&out);
        }
        pending.extend_from_slice(&buf[..n]);
    }
}

/// Into the room's speaker FIFO, kept at most a moment ahead of the clock: stopped, the voice
/// stops at once, and this ends when the sound has been played, as a player does.
#[cfg(unix)]
fn play_into_room(dir: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    const GONE: &str = "The voice room is gone. Talk again to start a new one.";
    // without waiting: a room whose process ended has no reader, which a plain open would wait
    // on for ever (ENXIO); a moment's grace for one still starting
    let open = || {
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(dir.join("speaker"))
    };
    let until = std::time::Instant::now() + Duration::from_millis(500);
    let mut speaker = loop {
        match open() {
            Ok(f) => break f,
            Err(e)
                if e.raw_os_error() == Some(libc::ENXIO) && std::time::Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(25))
            }
            Err(_) => return Err(GONE.into()),
        }
    };
    // writes wait for the room again from here: it reads at the pace it plays
    // SAFETY: flags of a descriptor this owns
    unsafe {
        let fd = speaker.as_raw_fd();
        libc::fcntl(
            fd,
            libc::F_SETFL,
            libc::fcntl(fd, libc::F_GETFL) & !libc::O_NONBLOCK,
        );
    }
    let began = std::time::Instant::now();
    let mut sent = 0u64;
    let ahead = |sent: u64| {
        Duration::from_millis(sent * 1000 / RATE as u64).saturating_sub(began.elapsed())
    };
    read_wav(RATE, &mut |s| {
        let b: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
        speaker.write_all(&b).map_err(|_| GONE.to_string())?;
        sent += s.len() as u64;
        std::thread::sleep(ahead(sent).saturating_sub(LEAD));
        Ok(())
    })?;
    std::thread::sleep(ahead(sent));
    Ok(())
}

/// How far ahead of the clock the room is given the voice.
#[cfg(unix)]
const LEAD: Duration = Duration::from_millis(100);

fn out_stream<T: SizedSample + FromSample<f32>>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    channels: u16,
    queue: Arc<Mutex<VecDeque<f32>>>,
) -> Result<cpal::Stream, String> {
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _| {
            let mut q = queue.lock().unwrap();
            for frame in data.chunks_mut(channels.max(1) as usize) {
                let v = T::from_sample(q.pop_front().unwrap_or(0.0));
                frame.fill(v);
            }
        },
        |e| eprintln!("wilco play: {e}"),
        None,
    )
    .map_err(|e| format!("The speaker could not be opened: {e}"))
}

/// `wilco record --rate R [--target T] FILE`: the microphone, mono at rate R, into FILE until
/// Ctrl-C (or SIGINT). The file opens whenever it is cut off.
pub fn record(args: &[String]) -> Result<(), String> {
    let a = sound::record_args(args)?;
    // shortcut: always mono, the only kind listen asks for; add channels if another caller needs them
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let _ = ctrlc::set_handler(move || s2.store(true, SeqCst));
    #[cfg(unix)]
    if let Some(dir) = a.target.as_deref().and_then(|t| t.strip_prefix(ROOM)) {
        return record_from_room(std::path::Path::new(dir), &a, &stop);
    }
    let dev = device(a.target.as_deref(), true)?;
    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
    let (in_rate, in_ch) = (cfg.sample_rate().0, cfg.channels());
    let mut out = sound::WavOut::create(&a.file, a.rate).map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel::<Vec<f32>>();
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => in_stream::<f32>(&dev, &cfg.config(), tx),
        SampleFormat::I16 => in_stream::<i16>(&dev, &cfg.config(), tx),
        SampleFormat::U16 => in_stream::<u16>(&dev, &cfg.config(), tx),
        SampleFormat::I32 => in_stream::<i32>(&dev, &cfg.config(), tx),
        f => {
            return Err(format!(
                "The microphone gives {f} sound, which Wilco cannot read yet."
            ))
        }
    }?;
    stream.play().map_err(|e| e.to_string())?;
    // one resampler for the whole recording: the pieces join without a click
    let mut rs = sound::Resampler::new(in_rate, a.rate);
    let mut take = |f: Vec<f32>| {
        let mut s = vec![];
        rs.push(&sound::to_mono_i16(&f, in_ch), &mut s);
        out.write(&s).map_err(|e| e.to_string())
    };
    while !stop.load(SeqCst) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(f) => take(f)?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(stream);
    for f in rx.try_iter() {
        take(f)?;
    }
    Ok(())
}

/// From the room's mic FIFO, the voice already taken out, until stopped.
#[cfg(unix)]
fn record_from_room(
    dir: &std::path::Path,
    a: &sound::RecordArgs,
    stop: &AtomicBool,
) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    // opened without waiting: the room writes to it once it is read
    let mut mic = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(dir.join("mic"))
        .map_err(|e| format!("The voice room is gone: {e}"))?;
    let mut out = sound::WavOut::create(&a.file, a.rate).map_err(|e| e.to_string())?;
    let (mut pending, mut buf) = (Vec::<u8>::new(), vec![0u8; 8192]);
    let (mut rs, mut s16) = (sound::Resampler::new(RATE, a.rate), vec![]);
    while !stop.load(SeqCst) {
        match mic.read(&mut buf) {
            Ok(n) if n > 0 => pending.extend_from_slice(&buf[..n]),
            _ => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        }
        let whole = pending.len() / 2 * 2;
        let s: Vec<i16> = pending
            .drain(..whole)
            .as_slice()
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        s16.clear();
        rs.push(&s, &mut s16);
        out.write(&s16).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn in_stream<T: SizedSample>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    tx: mpsc::Sender<Vec<f32>>,
) -> Result<cpal::Stream, String>
where
    f32: FromSample<T>,
{
    dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let _ = tx.send(data.iter().map(|&v| f32::from_sample(v)).collect());
        },
        |e| eprintln!("wilco record: {e}"),
        None,
    )
    .map_err(|e| format!("The microphone could not be opened: {e}"))
}
