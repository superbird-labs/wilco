//! Sound read in Rust, for computers without ffmpeg: any recording as 16 kHz mono,
//! and where its quiet stretches are. No platform calls, so every OS can use it.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const RATE: u32 = 16000;
/// ffmpeg's `silencedetect=noise=-30dB`: 10^(-30/20) of full scale (32768).
const QUIET_BELOW: i32 = 1036;
/// ... and `d=0.4`.
const QUIET_FOR: f64 = 0.4;

pub fn is_video(file: &Path) -> bool {
    file.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["mp4", "m4v", "mkv", "webm", "mov", "avi"]
            .iter()
            .any(|v| e.eq_ignore_ascii_case(v))
    })
}

const STOPPED: &str = "Stopped.";

/// The sound in `file` as 16 kHz mono samples.
pub fn sound_16k(file: &Path) -> Result<Vec<i16>, String> {
    sound_16k_with(file, &AtomicBool::new(false))
}

/// [`sound_16k`], ended with "Stopped." when `stop` is raised. Only the 16 kHz output is kept,
/// never the whole file at its own rate, and a decoder that panics on a corrupt file is
/// just a file that cannot be read.
pub fn sound_16k_with(file: &Path, stop: &AtomicBool) -> Result<Vec<i16>, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let bad = || format!("Could not read the sound in {name}.");
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(file, stop))) {
        Ok(Ok(v)) if !v.is_empty() => Ok(v),
        Ok(Err(Failed::Stopped)) => Err(STOPPED.into()),
        _ => Err(bad()),
    }
}

enum Failed {
    Stopped,
    Unreadable,
}

fn decode(file: &Path, stop: &AtomicBool) -> Result<Vec<i16>, Failed> {
    let src = std::fs::File::open(file).map_err(|_| Failed::Unreadable)?;
    let mss = MediaSourceStream::new(Box::new(src), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = file.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let mut format = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| Failed::Unreadable)?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or(Failed::Unreadable)?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| Failed::Unreadable)?;
    let (mut out, mut resampler) = (Vec::new(), None::<Resampler>);
    let mut mono = Vec::new();
    while let Ok(packet) = format.next_packet() {
        if stop.load(Ordering::SeqCst) {
            return Err(Failed::Stopped);
        }
        if packet.track_id() != id {
            continue;
        }
        // a packet that will not decode is skipped, the rest still plays
        let Ok(buf) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *buf.spec();
        let channels = spec.channels.count().max(1);
        let mut samples = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        samples.copy_interleaved_ref(buf);
        mono.clear();
        mono.extend(
            samples
                .samples()
                .chunks(channels)
                .map(|c| c.iter().sum::<f32>() / channels as f32),
        );
        resampler
            .get_or_insert_with(|| Resampler::new(spec.rate))
            .push(&mono, &mut out);
    }
    if let Some(r) = resampler.as_mut() {
        r.finish(&mut out);
    }
    Ok(out)
}

/// Linear interpolation to 16 kHz, clamped to 16 bits, fed a piece at a time: the position
/// carries over from one piece to the next, so the pieces' size does not change the answer.
pub struct Resampler {
    rate: u32,
    step: f64,
    /// Input samples kept from the first one still needed; `base` is the index of the first.
    held: Vec<f32>,
    base: usize,
    seen: usize,
    /// How many output samples are made.
    next: usize,
}

impl Resampler {
    pub fn new(rate: u32) -> Resampler {
        Resampler {
            rate: rate.max(1),
            step: rate.max(1) as f64 / RATE as f64,
            held: Vec::new(),
            base: 0,
            seen: 0,
            next: 0,
        }
    }

    fn make(&mut self, x: f32, y: f32, frac: f64, out: &mut Vec<i16>) {
        let v = x + (y - x) * frac as f32;
        out.push((v * 32768.0).round().clamp(-32768.0, 32767.0) as i16);
        self.next += 1;
    }

    /// Adds mono samples at the source rate; the output samples they complete go to `out`.
    pub fn push(&mut self, mono: &[f32], out: &mut Vec<i16>) {
        self.held.extend_from_slice(mono);
        self.seen += mono.len();
        loop {
            let at = self.next as f64 * self.step;
            let a = at as usize;
            // both neighbours must be here
            if a + 1 >= self.base + self.held.len() {
                break;
            }
            let (x, y) = (self.held[a - self.base], self.held[a + 1 - self.base]);
            self.make(x, y, at - a as f64, out);
        }
        let keep = ((self.next as f64 * self.step) as usize).min(self.base + self.held.len());
        self.held.drain(..keep.saturating_sub(self.base));
        self.base = keep.max(self.base);
    }

    /// The end of the sound: the last samples lean on the final input sample.
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        let n = (self.seen as u64 * RATE as u64 / self.rate as u64) as usize;
        while self.next < n {
            let at = self.next as f64 * self.step;
            let a = at as usize;
            let x = self.held[a - self.base];
            let y = self.held.get(a + 1 - self.base).copied().unwrap_or(x);
            self.make(x, y, at - a as f64, out);
        }
    }
}

/// Quiet stretches of at least 0.4 s as (start, end) seconds, to the millisecond, the way
/// ffmpeg's silencedetect says them: one still quiet at the end ends at infinity.
pub fn quiet(samples: &[i16], rate: u32) -> Vec<(f64, f64)> {
    let secs = |i: usize| (i as f64 / rate as f64 * 1000.0).round() / 1000.0;
    let long = (QUIET_FOR * rate as f64) as usize;
    let mut out = Vec::new();
    let mut from = None;
    for (i, s) in samples.iter().enumerate() {
        let is_quiet = (*s as i32).abs() < QUIET_BELOW;
        match (is_quiet, from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                if i - a >= long {
                    out.push((secs(a), secs(i)));
                }
                from = None;
            }
            _ => {}
        }
    }
    if let Some(a) = from.filter(|a| samples.len() - a >= long) {
        out.push((secs(a), f64::INFINITY));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/speech")
            .join(name)
    }

    #[test]
    fn every_format_decodes_to_16k_mono_with_its_gap() {
        for ext in ["mp3", "flac", "ogg", "m4a"] {
            let s = sound_16k(&fixture(&format!("tone-gap.{ext}"))).unwrap();
            let secs = s.len() as f64 / 16000.0;
            assert!((secs - 3.0).abs() < 0.1, "{ext}: {secs}");
            let q = quiet(&s, 16000);
            assert_eq!(q.len(), 1, "{ext}: {q:?}");
            assert!(
                (q[0].0 - 1.0).abs() < 0.1 && (q[0].1 - 2.0).abs() < 0.1,
                "{ext}: {q:?}"
            );
        }
    }

    #[test]
    fn resampling_in_pieces_is_resampling_in_one_go() {
        for rate in [8000u32, 11025, 16000, 22050, 44100, 48000] {
            let x: Vec<f32> = (0..rate as usize * 2)
                .map(|i| ((i as f32) * 0.05).sin() * 0.5)
                .collect();
            let mut whole = Vec::new();
            let mut r = Resampler::new(rate);
            r.push(&x, &mut whole);
            r.finish(&mut whole);
            assert_eq!(whole.len(), x.len() * 16000 / rate as usize, "{rate}");
            for sizes in [[1usize, 2, 3], [1000, 7, 4096], [517, 1, 90_000]] {
                let (mut part, mut r, mut at, mut k) = (Vec::new(), Resampler::new(rate), 0, 0);
                while at < x.len() {
                    let n = sizes[k % 3].min(x.len() - at);
                    r.push(&x[at..at + n], &mut part);
                    at += n;
                    k += 1;
                }
                r.finish(&mut part);
                assert_eq!(part, whole, "{rate} {sizes:?}");
            }
        }
    }

    #[test]
    fn a_stop_ends_the_decode_and_a_corrupt_file_is_just_unreadable() {
        let stop = AtomicBool::new(true);
        assert_eq!(
            sound_16k_with(&fixture("tone-gap.flac"), &stop).unwrap_err(),
            "Stopped."
        );
        let d = tempfile::tempdir().unwrap();
        for ext in ["mp3", "ogg", "m4a", "flac", "wav"] {
            let f = d.path().join(format!("bad.{ext}"));
            let junk: Vec<u8> = (0..5000u32).map(|i| (i * 7 + i / 3) as u8).collect();
            std::fs::write(&f, junk).unwrap();
            assert_eq!(
                sound_16k(&f).unwrap_err(),
                format!("Could not read the sound in bad.{ext}.")
            );
        }
    }

    #[test]
    fn silence_to_the_end_ends_at_infinity_and_short_pauses_do_not_count() {
        let mut s = vec![8000i16; 16000];
        s.extend(vec![0i16; 3200]); // 0.2 s: too short
        s.extend(vec![8000i16; 16000]);
        s.extend(vec![0i16; 16000]); // runs to the end
        assert_eq!(quiet(&s, 16000), vec![(2.2, f64::INFINITY)]);
        assert_eq!(quiet(&[0i16; 16000], 16000), vec![(0.0, f64::INFINITY)]);
    }

    #[test]
    fn a_sound_shorter_than_one_piece_and_a_quiet_one_keep_their_length() {
        // 0.5 s of 8 kHz mono wav: resampled up to 16 kHz, still half a second
        let mut w = crate::speak::wav_head(8000, 8000);
        w.extend((0..4000).flat_map(|i| (if i % 2 == 0 { 3000i16 } else { -3000 }).to_le_bytes()));
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("short.wav");
        std::fs::write(&f, w).unwrap();
        let s = sound_16k(&f).unwrap();
        assert!((s.len() as i64 - 8000).abs() <= 2, "{}", s.len());
    }

    #[test]
    fn a_file_that_is_not_sound_says_so() {
        assert_eq!(
            sound_16k(
                &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/docs/notes.txt")
            )
            .unwrap_err(),
            "Could not read the sound in notes.txt."
        );
    }

    #[test]
    fn videos_are_told_by_their_extension() {
        for n in ["a.mp4", "a.M4V", "a.mkv", "a.webm", "a.mov", "a.avi"] {
            assert!(is_video(Path::new(n)), "{n}");
        }
        for n in ["a.mp3", "a.m4a", "a", "mp4"] {
            assert!(!is_video(Path::new(n)), "{n}");
        }
    }
}
