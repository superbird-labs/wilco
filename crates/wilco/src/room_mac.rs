//! `wilco voice-room <dir>` on macOS: Apple's voice processing unit plays what comes into the
//! room and takes it back out of the microphone, the way FaceTime does; the room's pump moves
//! the sound between it and the FIFOs.
use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::render_callback::{self, data};
use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use wilco_core::room::{Canceller, Room, RATE, READY};
use wilco_core::sound::Resampler;

// AudioToolbox's property ids (AudioUnitProperties.h)
const ENABLE_IO: u32 = 2003; // kAudioOutputUnitProperty_EnableIO
const STREAM_FORMAT: u32 = 8; // kAudioUnitProperty_StreamFormat

/// The unit cancels by itself: what is played goes to its speaker side at its own rate, and
/// the microphone it gives is already clean.
struct Unit {
    speaker: Arc<Mutex<VecDeque<f32>>>,
    to_unit: Resampler,
    rate: u32,
}

impl Canceller for Unit {
    fn process(&mut self, far: &[i16], near: &[i16], out: &mut Vec<i16>) {
        let mut s = vec![];
        self.to_unit.push(far, &mut s);
        self.speaker
            .lock()
            .unwrap()
            .extend(s.iter().map(|&v| v as f32 / 32768.0));
        out.extend_from_slice(near);
    }

    fn far_ended(&mut self) {
        self.speaker.lock().unwrap().clear();
        // the next voice starts from silence, not from where this one was cut
        self.to_unit = Resampler::new(RATE, self.rate);
    }
}

pub fn run(dir: &Path) -> Result<(), String> {
    let room = Room::make(dir).map_err(|e| format!("The voice room could not be made: {e}"))?;
    let ran = run_in(&room);
    // a unit that never started leaves no room behind for a player to wait on
    let _ = std::fs::remove_dir_all(dir);
    ran
}

fn run_in(room: &Room) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let _ = ctrlc::set_handler(move || s2.store(true, SeqCst));
    let fail = |e: coreaudio::Error| format!("Echo cancelling could not start: {e}");
    let mut unit = AudioUnit::new(IOType::VoiceProcessingIO).map_err(fail)?;
    // the unit's own rate; Float32 there, as voice processing expects
    let rate = unit.input_stream_format().map_err(fail)?.sample_rate as u32;
    // its ins, outs and format are set while it is not initialized
    unit.uninitialize().map_err(fail)?;
    let on = 1u32;
    unit.set_property(ENABLE_IO, Scope::Input, Element::Input, Some(&on))
        .map_err(fail)?;
    unit.set_property(ENABLE_IO, Scope::Output, Element::Output, Some(&on))
        .map_err(fail)?;
    let format = StreamFormat {
        sample_rate: rate as f64,
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT
            | LinearPcmFlags::IS_PACKED
            | LinearPcmFlags::IS_NON_INTERLEAVED,
        channels: 1,
    }
    .to_asbd();
    // what the microphone side gives us, and what we give the speaker side
    unit.set_property(STREAM_FORMAT, Scope::Output, Element::Input, Some(&format))
        .map_err(fail)?;
    unit.set_property(STREAM_FORMAT, Scope::Input, Element::Output, Some(&format))
        .map_err(fail)?;
    unit.initialize().map_err(fail)?;
    type Args = render_callback::Args<data::NonInterleaved<f32>>;
    let (tx, rx) = mpsc::channel::<Vec<i16>>();
    let mut from_unit = Resampler::new(rate, RATE);
    unit.set_input_callback(move |a: Args| {
        if let Some(c) = a.data.channels().next() {
            let mono = wilco_core::sound::to_mono_i16(c, 1);
            let mut s = vec![];
            from_unit.push(&mono, &mut s);
            let _ = tx.send(s);
        }
        Ok(())
    })
    .map_err(fail)?;
    let speaker = Arc::new(Mutex::new(VecDeque::<f32>::new()));
    let playing = speaker.clone();
    unit.set_render_callback(move |mut a: Args| {
        let mut q = playing.lock().unwrap();
        for c in a.data.channels_mut() {
            for s in c.iter_mut() {
                *s = q.pop_front().unwrap_or(0.0);
            }
        }
        Ok(())
    })
    .map_err(fail)?;
    unit.start().map_err(fail)?;
    // only now is the room ready: Wilco waits for this, and for the process being alive
    std::fs::write(room.dir.join(READY), b"").map_err(|e| e.to_string())?;
    // the microphone as it comes; a quiet moment is an empty piece, so stop is still seen
    let mut mic = std::iter::from_fn(|| match rx.recv_timeout(Duration::from_millis(100)) {
        Ok(v) => Some(v),
        Err(mpsc::RecvTimeoutError::Timeout) => Some(vec![]),
        Err(mpsc::RecvTimeoutError::Disconnected) => None,
    });
    let mut u = Unit {
        speaker,
        to_unit: Resampler::new(RATE, rate),
        rate,
    };
    let pumped = room.pump(&mut u, &mut mic, &stop);
    let _ = unit.stop();
    pumped.map_err(|e| e.to_string())
}
