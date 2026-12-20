//! Wilco's own player and recorder off Linux (`wilco play`, `wilco record`): the parts that are
//! plain data, so they are tested everywhere. The sound devices themselves are in the app.
use std::path::{Path, PathBuf};

use std::io::{self, Seek, SeekFrom, Write};
use std::process::Command;

/// `program` as a command; when it is Wilco's own program (the helper), with `verb` after it.
pub fn self_command(program: &Path, verb: &str) -> Command {
    let mut c = crate::platform::process::command(program);
    if crate::platform::helper_exe().is_some_and(|me| me == program) {
        c.arg(verb);
    }
    c
}

/// A 16-bit mono WAV being recorded. Its sizes are written after every write, so a recorder
/// killed at any moment leaves a file that opens.
pub struct WavOut {
    file: std::fs::File,
    bytes: u32,
    rate: u32,
}

impl WavOut {
    pub fn create(p: &Path, rate: u32) -> io::Result<WavOut> {
        let mut file = crate::platform::fs::create_private(p)?;
        file.write_all(&crate::speak::wav_head(rate, 0))?;
        Ok(WavOut {
            file,
            bytes: 0,
            rate,
        })
    }

    pub fn write(&mut self, s: &[i16]) -> io::Result<()> {
        let b: Vec<u8> = s.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.file.seek(SeekFrom::End(0))?;
        self.file.write_all(&b)?;
        self.bytes = self.bytes.saturating_add(b.len() as u32);
        self.file.seek(SeekFrom::Start(0))?;
        self.file
            .write_all(&crate::speak::wav_head(self.rate, self.bytes))
    }
}

/// Interleaved float frames of `channels` as mono 16-bit: the channels averaged.
pub fn to_mono_i16(samples: &[f32], channels: u16) -> Vec<i16> {
    let n = channels.max(1) as usize;
    samples
        .chunks(n)
        .map(|f| {
            let v = f.iter().sum::<f32>() / f.len() as f32;
            (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
        })
        .collect()
}

/// `s` at rate `from` as rate `to`, by straight lines between samples.
pub fn resample(s: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || s.is_empty() || from == 0 {
        return s.to_vec();
    }
    let n = (s.len() as u64 * to as u64 / from as u64) as usize;
    (0..n)
        .map(|i| {
            let at = i as f64 * from as f64 / to as f64;
            let (k, f) = (at as usize, at.fract());
            let a = s[k.min(s.len() - 1)] as f64;
            let b = s[(k + 1).min(s.len() - 1)] as f64;
            (a + (b - a) * f).round() as i16
        })
        .collect()
}

/// [`resample`] for sound that comes in pieces: where the next sample falls is carried from
/// one piece to the next, so pieces join without a click and none of the length is lost. Going
/// down, a short moving average first keeps tones the new rate cannot hold from folding back
/// in as false ones.
pub struct Resampler {
    from: u64,
    to: u64,
    /// The low-pass: its last `taps` inputs and their sum (1 tap: none).
    recent: std::collections::VecDeque<i32>,
    sum: i32,
    /// The filtered input kept from index `base`; `seen` came in all.
    held: Vec<i16>,
    base: u64,
    seen: u64,
    /// The index of the next sample out.
    next: u64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        let (from, to) = (from.max(1) as u64, to.max(1) as u64);
        // an even length cancels the highest tone outright
        let taps = if to < from {
            from.div_ceil(to).next_multiple_of(2) as usize
        } else {
            1
        };
        Resampler {
            from,
            to,
            recent: std::iter::repeat_n(0, taps).collect(),
            sum: 0,
            held: vec![],
            base: 0,
            seen: 0,
            next: 0,
        }
    }

    pub fn push(&mut self, s: &[i16], out: &mut Vec<i16>) {
        for &v in s {
            let f = if self.recent.len() == 1 {
                v
            } else {
                self.sum += v as i32 - self.recent.pop_front().unwrap_or(0);
                self.recent.push_back(v as i32);
                (self.sum / self.recent.len() as i32) as i16
            };
            self.held.push(f);
        }
        self.seen += s.len() as u64;
        self.emit(out, false);
    }

    /// The last samples, which needed to know that nothing more comes.
    pub fn finish(&mut self, out: &mut Vec<i16>) {
        self.emit(out, true);
    }

    fn emit(&mut self, out: &mut Vec<i16>, last: bool) {
        loop {
            let at = self.next * self.from;
            let k = at / self.to;
            // as many out as `resample` gives for all of it: seen * to / from
            if (last && self.next >= self.seen * self.to / self.from)
                || (!last && k + 1 >= self.seen)
            {
                break;
            }
            let f = (at % self.to) as f64 / self.to as f64;
            let a = self.held[(k - self.base) as usize] as f64;
            let b = self.held[((k + 1).min(self.seen - 1) - self.base) as usize] as f64;
            out.push((a + (b - a) * f).round() as i16);
            self.next += 1;
        }
        // only what the next sample out still needs is kept
        if self.seen > 0 {
            let from = (self.next * self.from / self.to).min(self.seen - 1);
            self.held.drain(..(from - self.base) as usize);
            self.base = from;
        }
    }
}

/// A sound device that, by its name, is worn on the head: talking over an answer is safe then.
pub fn sounds_like_headphones(device_name: &str) -> bool {
    let n = device_name.to_lowercase();
    [
        "headphone",
        "headset",
        "earbud",
        "airpods",
        "buds",
        "earphone",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// What `wilco record` is asked: the arguments `listen::Mic::start` gives pw-record.
#[derive(Debug, PartialEq)]
pub struct RecordArgs {
    pub rate: u32,
    pub channels: u16,
    pub target: Option<String>,
    pub file: PathBuf,
}

pub fn record_args(a: &[String]) -> Result<RecordArgs, String> {
    let (mut rate, mut channels, mut target, mut file) = (16000, 1, None, None);
    let mut it = a.iter();
    while let Some(x) = it.next() {
        let mut value = || it.next().ok_or(format!("{x} needs a value."));
        match x.as_str() {
            "--rate" => rate = value()?.parse().map_err(|_| "--rate needs a number.")?,
            "--channels" => {
                channels = value()?.parse().map_err(|_| "--channels needs a number.")?
            }
            "--target" => target = Some(value()?.clone()),
            // pw-record's own: the format is always s16 here, the rest is PipeWire's
            "--format" | "--latency" | "-P" => {
                value()?;
            }
            _ => file = Some(PathBuf::from(x)),
        }
    }
    Ok(RecordArgs {
        rate,
        channels,
        target,
        file: file.ok_or("Say which file to record into.")?,
    })
}

/// What `wilco play` is asked: `[--target T] -`, the sound coming on standard input.
#[derive(Debug, PartialEq)]
pub struct PlayArgs {
    pub target: Option<String>,
}

pub fn play_args(a: &[String]) -> Result<PlayArgs, String> {
    let mut target = None;
    let mut it = a.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--target" => target = Some(it.next().ok_or("--target needs a value.")?.clone()),
            "-" => {}
            other => return Err(format!("wilco play reads standard input, not {other}.")),
        }
    }
    Ok(PlayArgs { target })
}

/// A 16-bit WAV's rate, channels and where its sound starts, once `head` holds that much.
pub fn wav_format(head: &[u8]) -> Option<(u32, u16, usize)> {
    if head.len() < 12 || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return None;
    }
    let (mut pos, mut fmt) = (12, None);
    while pos + 8 <= head.len() {
        let size = u32::from_le_bytes(head[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = pos + 8;
        match &head[pos..pos + 4] {
            b"fmt " if body + 16 <= head.len() => {
                let ch = u16::from_le_bytes([head[body + 2], head[body + 3]]);
                let rate = u32::from_le_bytes(head[body + 4..body + 8].try_into().ok()?);
                let bits = u16::from_le_bytes([head[body + 14], head[body + 15]]);
                fmt = (bits == 16).then_some((rate, ch.max(1)));
            }
            b"data" => return fmt.map(|(r, c)| (r, c, body)),
            _ => {}
        }
        // a streamed WAV says u32::MAX: no chunk comes after its data
        pos = body.checked_add(size + (size & 1))?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        (d, p)
    }

    #[test]
    fn a_wav_cut_off_at_any_write_still_opens() {
        let (_d, p) = tmp("r.wav");
        let mut w = WavOut::create(&p, 16000).unwrap();
        w.write(&[1; 160]).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()), 36 + 320);
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 320);
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), 16000);
        w.write(&[2; 10]).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(b.len(), 44 + 340);
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 340);
    }

    #[test]
    fn stereo_float_becomes_mono_and_48k_becomes_16k() {
        assert_eq!(to_mono_i16(&[1.0, -1.0, 0.5, 0.5], 2), vec![0, 16383]);
        assert_eq!(resample(&vec![0; 48000], 48000, 16000).len(), 16000);
        assert_eq!(resample(&[0, 100], 8000, 16000), vec![0, 50, 100, 100]);
        assert_eq!(resample(&[5, 6], 16000, 16000), vec![5, 6]);
    }

    /// A sweep across the band, so a filter or a phase slip would show.
    fn sweep(n: usize) -> Vec<i16> {
        (0..n)
            .map(|i| ((i as f64 * i as f64 * 1e-5).sin() * 12000.0) as i16)
            .collect()
    }

    fn streamed(from: u32, to: u32, s: &[i16], piece: usize) -> Vec<i16> {
        let (mut r, mut out) = (Resampler::new(from, to), vec![]);
        for p in s.chunks(piece) {
            r.push(p, &mut out);
        }
        r.finish(&mut out);
        out
    }

    #[test]
    fn sound_resampled_in_pieces_is_the_same_as_in_one_go_and_exactly_as_long() {
        let s = sweep(44100);
        let whole = streamed(44100, 16000, &s, s.len());
        assert_eq!(whole.len(), 16000, "a second is a second");
        for piece in [1, 7, 1024, 4410] {
            assert_eq!(streamed(44100, 16000, &s, piece), whole, "{piece}");
        }
        // 1024 at 44.1 kHz is 371.5 at 16 kHz: the half is carried, never lost
        let s = sweep(1024 * 10);
        assert_eq!(
            streamed(44100, 16000, &s, 1024).len(),
            1024 * 10 * 16000 / 44100
        );
        for (from, to) in [
            (16000, 24000),
            (24000, 16000),
            (48000, 16000),
            (16000, 16000),
        ] {
            let s = sweep(9001);
            let whole = streamed(from, to, &s, s.len());
            assert_eq!(whole.len() as u64, 9001 * to as u64 / from as u64);
            assert_eq!(streamed(from, to, &s, 333), whole, "{from} to {to}");
        }
    }

    #[test]
    fn going_up_needs_no_filter_and_matches_the_plain_resample() {
        let s = sweep(5000);
        assert_eq!(streamed(16000, 24000, &s, 100), resample(&s, 16000, 24000));
        assert_eq!(streamed(16000, 16000, &s, 100), s);
    }

    #[test]
    fn going_down_what_cannot_be_kept_is_filtered_out_not_folded_back() {
        // the highest tone 48 kHz holds would come back as a loud false one at 16 kHz
        let s: Vec<i16> = (0..4800)
            .map(|i| if i % 2 == 0 { 10000 } else { -10000 })
            .collect();
        let out = streamed(48000, 16000, &s, 480);
        assert!(out[2..].iter().all(|v| v.abs() < 100), "{:?}", &out[..20]);
        // a steady sound goes through as it is
        let out = streamed(48000, 16000, &[3000; 4800], 480);
        assert!(out[2..].iter().all(|&v| v == 3000), "{:?}", &out[..20]);
    }

    #[test]
    fn headphones_by_name() {
        assert!(sounds_like_headphones("AirPods Pro"));
        assert!(sounds_like_headphones("Headset Earphone (Jabra)"));
        assert!(sounds_like_headphones("Galaxy Buds2"));
        assert!(!sounds_like_headphones("MacBook Pro Speakers"));
    }

    #[test]
    fn the_args_listen_passes_are_understood() {
        let a = record_args(
            &[
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "s16",
                "--latency",
                "20ms",
                "--target",
                "Mic 1",
                "-P",
                "{ node.dont-fallback = true }",
                "/t/m.wav",
            ]
            .map(String::from),
        )
        .unwrap();
        assert_eq!(
            (a.rate, a.channels, a.target.as_deref(), a.file.as_path()),
            (16000, 1, Some("Mic 1"), Path::new("/t/m.wav"))
        );
        assert!(record_args(&["--rate".into()]).is_err());
        assert!(
            record_args(&["--rate".into(), "16000".into()]).is_err(),
            "no file"
        );
    }

    #[test]
    fn the_args_speak_passes_are_understood() {
        let p = play_args(&["--target", "Desk speakers", "-"].map(String::from)).unwrap();
        assert_eq!(p.target.as_deref(), Some("Desk speakers"));
        assert_eq!(play_args(&["-".into()]).unwrap().target, None);
    }

    #[test]
    fn a_wav_says_its_rate_and_where_its_sound_starts() {
        let mut w = crate::speak::wav_head(24000, u32::MAX);
        assert_eq!(wav_format(&w), Some((24000, 1, 44)));
        assert_eq!(wav_format(&w[..30]), None, "not all there yet");
        w[34] = 8;
        assert_eq!(wav_format(&w), None, "8-bit is not played");
        assert_eq!(wav_format(b"not a wav at all"), None);
    }

    #[test]
    fn only_wilco_itself_gets_the_verb() {
        assert_eq!(
            self_command(Path::new("pw-play"), "play")
                .get_args()
                .count(),
            0
        );
    }
}
