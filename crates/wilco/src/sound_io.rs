//! `wilco play` and `wilco record` where there is no PipeWire: the sound devices through cpal.
//! They take pw-play's and pw-record's arguments, so the calling code is the same on every OS.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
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

/// `wilco play [--target T] -`: a 16-bit WAV from standard input, played as it comes.
pub fn play(args: &[String]) -> Result<(), String> {
    let a = sound::play_args(args)?;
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
    let mut pending = head[at..].to_vec();
    loop {
        // whole frames only; a byte left over waits for the next read
        let whole = pending.len() / (2 * channels as usize) * (2 * channels as usize);
        if whole > 0 {
            let f: Vec<f32> = pending[..whole]
                .chunks(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                .collect();
            let mono = sound::resample(&sound::to_mono_i16(&f, channels), rate, out_rate);
            queue
                .lock()
                .unwrap()
                .extend(mono.iter().map(|&v| v as f32 / 32768.0));
            pending.drain(..whole);
        }
        let n = input.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..n]);
    }
    while !queue.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(10));
    }
    // what the device still holds
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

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
    let mut take = |f: Vec<f32>| {
        let mono = sound::to_mono_i16(&f, in_ch);
        out.write(&sound::resample(&mono, in_rate, a.rate))
            .map_err(|e| e.to_string())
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
