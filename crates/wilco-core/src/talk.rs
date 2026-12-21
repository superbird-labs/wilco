//! Talk: a spoken turn. The microphone ends by itself once you have spoken
//! and gone quiet, and an answer is said sentence by sentence while it is
//! still being written, with the marks of its formatting left unsaid.
// used on some OSes, or only by tests on some
#[allow(unused_imports)]
use crate::platform::process::HeldStart;
use std::path::Path;

/// What the microphone has heard so far.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Heard {
    Listening,
    /// Speech, then a long enough quiet: the turn is over.
    Over,
    /// Nothing said for the first eight seconds.
    Nothing,
    /// The person started speaking over the app's voice.
    CutIn,
}

/// 20 ms of sound at 16 kHz.
const FRAME: usize = 320;
/// Frames of quiet after speech that end the turn: 1.2 s.
const QUIET_END: usize = 60;
/// Frames of sound that count as having said something: 0.2 s, so a click is not speech.
const SPOKE: usize = 10;
/// Frames with nothing said before giving up: 8 s, which also ends a hands-free conversation.
const NOTHING: usize = 400;

/// What tells speech from other sound, and a finished question from a pause:
/// Silero VAD and Smart Turn in `ears`, a stand-in in tests.
pub trait Judge {
    /// A new turn: whatever the models remember of the last one is forgotten.
    fn reset(&mut self);
    /// How sure it is that a chunk of 512 samples (32 ms) is speech, 0 to 1.
    fn speech(&mut self, chunk: &[f32]) -> f32;
    /// How sure it is that the speaker has finished, from at most the last 8 s.
    fn finished(&mut self, audio: &[f32]) -> f32;
    /// The models could not run: what they said since means nothing.
    fn failed(&self) -> bool {
        false
    }
}

/// Samples per chunk the speech model reads: 32 ms.
pub const CHUNK: usize = 512;
/// Not speech for this long (416 ms) after speech: ask whether the question is over.
/// Shorter, and a second sentence after a finished one is lost at the breath between them.
const PAUSE: usize = 13;
/// The same after cutting in over the voice (800 ms).
const PAUSE_AFTER_CUT: usize = 25;
/// A pause judged unfinished still ends the turn after 3 s.
const PAUSE_LONGEST: usize = 94;
/// Speech for this long (128 ms) counts as having said something.
const VOICED: usize = 4;
/// How sure the speech model must be of a chunk for it to be sure speech.
const SURE: f32 = 0.8;
/// A turn needs this many chunks of sure speech in a row (160 ms); without them it
/// is not a turn: the listening goes on, and the turn starts after it. Measured on
/// Silero (`ears::measure`): the app's own voice saying one word ("Yes.", "No.",
/// "Yeah.") gives 11 to 16 in a row; a mains hum, a fan, pink or brown noise give
/// none; a steady tone, loud or soft, and chords changing give at most 1, when they
/// start or change.
// shortcut: music with a beat fools Silero after some seconds (runs of 100 in a row
// on chords pulsing at 2 Hz); the words filter and the sureness on the page catch what
// it makes of them; look at the loudness rising and falling at syllable rate if it bites
const SURE_RUN: usize = 5;
/// The most audio the turn model reads.
const LAST: usize = 8 * 16000;
/// Speech over the app's voice for this long (96 ms) is the person cutting in.
/// At 64 ms, what the echo canceller leaves of the voice set it off by itself.
const CUT_IN: usize = 3;
/// How loud, of full scale, speech over the voice must be to count: the leaks seen
/// reached 0.18, a person cutting in 0.3 to 1.
// shortcut: fixed, so a soft speaker or a quiet microphone must speak up or press the
// microphone; measure what the canceller leaves of the voice if that bites
const CUT_IN_LOUD: f32 = 0.25;
/// The question cut in over the voice is kept from this long (0.5 s) before the cut.
const BEFORE_CUT: usize = 8000;

/// The end-of-turn detector, fed 16 kHz mono samples as they are recorded.
/// With a [`Judge`] it ends when the models say the question is finished;
/// without one, by loudness: 1.2 s quieter than speech after it.
pub struct Turn<'a> {
    part: Vec<i16>,
    floor: f32,
    loud: usize,
    quiet: usize,
    frames: usize,
    level: f32,
    judge: Option<&'a mut dyn Judge>,
    /// The recent audio, for the turn model, and the chunk being filled.
    audio: Vec<f32>,
    chunk: usize,
    chunks: usize,
    voiced: usize,
    pause: usize,
    in_speech: bool,
    asked: bool,
    /// The app's own voice is playing, and how long the person has spoken over it.
    voice: bool,
    over: usize,
    /// Cut in: the voice is being stopped, and counts as over.
    cut: bool,
    /// Samples heard, and the one the person's turn starts at.
    heard: usize,
    start: usize,
    /// The speech model's sureness summed over the chunks heard as speech.
    sure_sum: f32,
    /// Chunks of sure speech in a row, and whether the turn has had SURE_RUN of them.
    run: usize,
    spoke: bool,
}

impl<'a> Turn<'a> {
    pub fn new() -> Turn<'a> {
        Turn::build(None)
    }

    pub fn with(judge: &'a mut dyn Judge) -> Turn<'a> {
        judge.reset();
        Turn::build(Some(judge))
    }

    fn build(judge: Option<&'a mut dyn Judge>) -> Turn<'a> {
        Turn {
            part: Vec::with_capacity(FRAME),
            floor: f32::INFINITY,
            loud: 0,
            quiet: 0,
            frames: 0,
            level: 0.0,
            judge,
            audio: Vec::new(),
            chunk: 0,
            chunks: 0,
            voiced: 0,
            pause: 0,
            in_speech: false,
            asked: false,
            voice: false,
            over: 0,
            cut: false,
            heard: 0,
            start: 0,
            sure_sum: 0.0,
            run: 0,
            spoke: false,
        }
    }

    pub fn hear(&mut self, samples: &[i16]) -> Heard {
        if self.judge.is_some() {
            return self.judged(samples);
        }
        for &s in samples {
            if let Some(rms) = self.frame(s) {
                // above the room's own noise; a voice at a laptop is well over -30 dBFS
                let loud = rms > (self.floor * 4.0).clamp(0.01, 0.03);
                if loud {
                    self.loud += 1;
                    self.quiet = 0;
                } else {
                    self.quiet += 1;
                }
                if self.loud >= SPOKE && self.quiet >= QUIET_END {
                    return Heard::Over;
                }
                if self.loud < SPOKE && self.frames >= NOTHING {
                    return Heard::Nothing;
                }
            }
        }
        Heard::Listening
    }

    /// One more sample for the meter; a frame's loudness once one is complete.
    fn frame(&mut self, s: i16) -> Option<f32> {
        self.part.push(s);
        if self.part.len() < FRAME {
            return None;
        }
        let sum: f32 = self
            .part
            .iter()
            .map(|&x| (x as f32 / 32768.0).powi(2))
            .sum();
        let rms = (sum / FRAME as f32).sqrt();
        self.part.clear();
        self.frames += 1;
        self.floor = self.floor.min(rms);
        self.level = ((20.0 * rms.max(1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
        Some(rms)
    }

    fn judged(&mut self, samples: &[i16]) -> Heard {
        let mut heard = Heard::Listening;
        for (i, &s) in samples.iter().enumerate() {
            self.frame(s);
            self.audio.push(s as f32 / 32768.0);
            self.heard += 1;
            self.chunk += 1;
            if self.chunk < CHUNK {
                continue;
            }
            self.chunk = 0;
            self.chunks += 1;
            let judge = self.judge.as_mut().expect("judged");
            let p = judge.speech(&self.audio[self.audio.len() - CHUNK..]);
            if judge.failed() {
                // back to the quiet rule for the rest of the turn
                self.judge = None;
                return match self.hear(&samples[i + 1..]) {
                    Heard::Listening => heard,
                    h => h,
                };
            }
            if self.voice {
                // while the app speaks only the person cutting in counts, not a pause or the quiet,
                // and only loud: the start of an answer can leak through the echo canceller as speech
                let chunk = &self.audio[self.audio.len() - CHUNK..];
                let loud = chunk.iter().any(|x| x.abs() >= CUT_IN_LOUD);
                // and only sure: a tone or chords starting can seem speech for a chunk
                self.over = if p >= SURE && loud { self.over + 1 } else { 0 };
                if self.over < CUT_IN {
                    // nothing before what a cut-in keeps is ever read
                    let keep = CUT_IN * CHUNK + BEFORE_CUT;
                    if self.audio.len() > keep {
                        self.audio.drain(..self.audio.len() - keep);
                    }
                    continue;
                }
                (self.voice, self.cut) = (false, true);
                self.start = self.heard.saturating_sub(CUT_IN * CHUNK + BEFORE_CUT);
                self.audio
                    .drain(..self.audio.len().saturating_sub(CUT_IN * CHUNK + BEFORE_CUT));
                (self.chunks, self.voiced, self.in_speech) = (0, self.over, true);
                (self.sure_sum, self.spoke) = (self.over as f32 * p, true);
                // the rest of what was read is already the person's turn
                heard = Heard::CutIn;
                continue;
            }
            // a little less sure is enough to stay in speech than to start it, as Silero advises
            self.in_speech = p >= 0.5 || (self.in_speech && p >= 0.35);
            self.run = if p >= SURE { self.run + 1 } else { 0 };
            self.spoke |= self.run >= SURE_RUN;
            if self.in_speech {
                self.voiced += 1;
                self.sure_sum += p;
                self.pause = 0;
                self.asked = false;
            } else if self.voiced >= VOICED {
                self.pause += 1;
            }
            // cutting in often starts with "sorry," or "wait," and a breath: that is not the question
            let pause = if self.cut { PAUSE_AFTER_CUT } else { PAUSE };
            if self.voiced >= VOICED && self.pause >= pause && !self.asked {
                self.asked = true;
                let from = self.audio.len().saturating_sub(LAST);
                let f = judge.finished(&self.audio[from..]);
                if f >= 0.5 && self.enough() {
                    return Heard::Over;
                }
            }
            if self.pause >= PAUSE_LONGEST && self.enough() {
                return Heard::Over;
            }
            if !self.spoke && self.chunks * CHUNK >= NOTHING * FRAME {
                return Heard::Nothing;
            }
            // only the last 8 s are ever read
            if self.audio.len() > 2 * LAST {
                self.audio.drain(..self.audio.len() - LAST);
            }
        }
        heard
    }

    /// Over a pause: was there speech enough for a turn? If not, it is forgotten
    /// and the turn starts again from here.
    fn enough(&mut self) -> bool {
        if self.spoke {
            return true;
        }
        (self.voiced, self.pause, self.asked, self.sure_sum) = (0, 0, false, 0.0);
        self.start = self.heard;
        false
    }

    /// How loud the latest sound was, 0 to 1, for the meter.
    pub fn level(&self) -> f32 {
        self.level
    }

    /// Whether the app's own voice is playing. When it ends, the person's turn starts.
    pub fn voice(&mut self, on: bool) {
        if self.voice && !on {
            self.start = self.heard;
            (self.chunks, self.voiced, self.pause, self.in_speech) = (0, 0, 0, false);
            (self.sure_sum, self.run, self.spoke) = (0.0, 0, false);
        }
        self.voice = on && !self.cut;
    }

    /// The sample the person's turn starts at.
    pub fn start(&self) -> usize {
        self.start
    }

    /// How sure the speech model was, on average, while the person spoke: 0 to 1.
    pub fn sure(&self) -> f32 {
        match (&self.judge, self.voiced) {
            (None, _) => return 1.0,
            // models listening and nothing they took for speech
            (_, 0) => return 0.0,
            _ => {}
        }
        self.sure_sum / self.voiced as f32
    }
}

/// What the page is told when the words heard were not speech.
pub const MISHEARD: &str = "Didn't catch that.";

/// Words a speech model writes from noise or from nothing at all.
/// Words people say too ("Thank you.", "Bye.") are dropped only when the speech
/// model was not `sure` (0 to 1) it heard speech.
pub fn misheard(text: &str, sure: f32) -> bool {
    // what speech models write from noise and silence, and what people say as an answer too
    const MADE_UP: &[&str] = &["blank_audio", "music", "silence", "applause", "noise"];
    const ALSO_SAID: &[&str] = &[
        "thank you",
        "thank you very much",
        "thanks",
        "thank you for watching",
        "thanks for watching",
        "you",
        "bye",
    ];
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c == '-')
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '_')
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let joined = words.join(" ");
    let fillers = ["uh", "um", "hmm", "hm", "mm", "er", "ah", "oh"];
    words.is_empty()
        || MADE_UP.contains(&joined.as_str())
        || (sure < SURE && ALSO_SAID.contains(&joined.as_str()))
        || words.iter().all(|w| fillers.contains(&w.as_str()))
        // one phrase over and over: what a speech model loops on in noise
        || (1..=words.len() / 3).any(|n| {
            words.len().is_multiple_of(n) && words.chunks(n).all(|c| c == &words[..n])
        })
}

impl Default for Turn<'_> {
    fn default() -> Self {
        Turn::new()
    }
}

/// The samples added to a growing 16-bit WAV file since the last read.
#[derive(Default)]
pub struct Tail {
    at: Option<u64>,
}

impl Tail {
    pub fn read(&mut self, wav: &Path) -> Vec<i16> {
        use std::io::{Read, Seek};
        let Ok(mut f) = std::fs::File::open(wav) else {
            return vec![];
        };
        if self.at.is_none() {
            let mut head = Vec::new();
            let _ = f.by_ref().take(4096).read_to_end(&mut head);
            let mut pos = 12;
            while pos + 8 <= head.len() {
                let size = u32::from_le_bytes(head[pos + 4..pos + 8].try_into().unwrap()) as usize;
                if &head[pos..pos + 4] == b"data" {
                    self.at = Some(pos as u64 + 8);
                    break;
                }
                pos += 8 + size + size % 2;
            }
        }
        let Some(at) = self.at else { return vec![] };
        let mut bytes = Vec::new();
        if f.seek(std::io::SeekFrom::Start(at)).is_err() || f.read_to_end(&mut bytes).is_err() {
            return vec![];
        }
        bytes.truncate(bytes.len() & !1);
        self.at = Some(at + bytes.len() as u64);
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect()
    }
}

/// The longest one spoken turn may last: a room that never goes quiet (a
/// television, music) would otherwise keep the microphone on for good.
pub const TURN_LONGEST: std::time::Duration = std::time::Duration::from_secs(120);

/// Listens on `mic` until the turn is over, and says where in the recording
/// the person's turn starts, and how sure the speech model was that it was speech: once it was spoken and then finished (judged by
/// `judge`, or by its quiet without one), or as `ended` says (it waits a moment
/// for the person to end it: true keeps the recording, false throws it away,
/// None). `voice(false)` says whether the app's own voice is playing; while it
/// is, only a cut-in counts, and `voice(true)` stops it.
pub fn wait_turn(
    mic: &crate::listen::Mic,
    ended: &mut dyn FnMut() -> Option<bool>,
    level: &mut dyn FnMut(f32),
    longest: std::time::Duration,
    judge: Option<&mut dyn Judge>,
    voice: &mut dyn FnMut(bool) -> bool,
) -> Result<Option<(usize, f32)>, String> {
    let mut turn = match judge {
        Some(j) => Turn::with(j),
        None => Turn::new(),
    };
    let mut tail = Tail::default();
    let mut began = std::time::Instant::now();
    // the person's own turn is timed from when the voice ended; this from when the microphone opened
    let opened = std::time::Instant::now();
    loop {
        if let Some(keep) = ended() {
            return Ok(keep.then(|| (turn.start(), turn.sure())));
        }
        let on = voice(false);
        if on {
            began = std::time::Instant::now();
            if opened.elapsed() > longest {
                return Err("Nothing was heard.".into());
            }
        }
        if began.elapsed() > longest {
            return Ok(Some((turn.start(), turn.sure())));
        }
        turn.voice(on);
        let heard = turn.hear(&tail.read(mic.file()));
        if !on {
            level(turn.level());
        }
        match heard {
            Heard::Listening => {}
            Heard::CutIn => {
                voice(true);
            }
            Heard::Over => return Ok(Some((turn.start(), turn.sure()))),
            Heard::Nothing => return Err("Nothing was heard.".into()),
        }
    }
}

/// A copy of the 16 kHz mono recording `wav` from sample `start` on, beside it.
pub fn trim(wav: &Path, start: usize) -> Result<std::path::PathBuf, String> {
    let samples = Tail::default().read(wav);
    let out = wav.with_extension("turn.wav");
    std::fs::write(&out, wav_bytes(samples.get(start..).unwrap_or(&[])))
        .map_err(|e| format!("Could not keep the recording: {e}"))?;
    Ok(out)
}

/// 16 kHz mono 16-bit samples as a WAV file.
pub(crate) fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let mut w = crate::speak::wav_head(16000, samples.len() as u32 * 2);
    w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    w
}

/// An answer as it streams in, cut into sentences fit to be said.
#[derive(Default)]
pub struct Spoken {
    raw: String,
    /// How much of the speakable text has been handed out.
    said: usize,
}

impl Spoken {
    /// The sentences that `words` completed.
    pub fn push(&mut self, words: &str) -> Vec<String> {
        self.raw.push_str(words);
        self.take(false)
    }

    /// Whatever is left, once the answer is over.
    pub fn finish(&mut self) -> Vec<String> {
        self.take(true)
    }

    fn take(&mut self, done: bool) -> Vec<String> {
        let clean = speakable(&self.raw, done);
        let rest = clean.get(self.said..).unwrap_or("");
        let (pieces, used) = crate::speak::cut(rest, done);
        self.said += used;
        pieces
            .iter()
            .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect()
    }
}

/// Markdown as it would be read aloud: marks, code and links left out, each
/// line a sentence of its own. `done` says the last line is complete; until
/// then the text only grows at its end, so sentences already said stay said.
fn speakable(md: &str, done: bool) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in md.split_inclusive('\n') {
        let complete = done || line.ends_with('\n');
        let t = line.trim();
        if t.starts_with("```") {
            if !code {
                out.push_str("The code is on the sheet.\n");
            }
            code = !code;
            continue;
        }
        if code || (t.contains('-') && t.chars().all(|c| "|-: ".contains(c))) {
            continue;
        }
        let t = t.trim_start_matches(['#', '>', ' ']);
        let t = ["- ", "* ", "+ "]
            .iter()
            .find_map(|m| t.strip_prefix(m))
            .or_else(|| {
                let n = t.find(|c: char| !c.is_ascii_digit()).filter(|&n| n > 0)?;
                t[n..].strip_prefix(". ").or(t[n..].strip_prefix(") "))
            })
            .unwrap_or(t);
        let mut text = String::new();
        let mut chars = t.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '*' | '`' | '[' => {}
                '|' => text.push(' '),
                // a link's address, up to its ")" (or the end, while it is still coming)
                ']' if chars.peek() == Some(&'(') => {
                    for c in chars.by_ref() {
                        if c == ')' {
                            break;
                        }
                    }
                }
                _ => text.push(c),
            }
        }
        let words: Vec<&str> = text
            .split_whitespace()
            .filter(|w| {
                !(w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www."))
            })
            .collect();
        let text = words.join(" ");
        if text.is_empty() {
            continue;
        }
        out.push_str(&text);
        if complete {
            if !text.ends_with(['.', '!', '?', ':', ';', ',', '…']) {
                out.push('.');
            }
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16000;

    fn tone(secs: f32, amp: f32) -> Vec<i16> {
        (0..(secs * RATE as f32) as usize)
            .map(|i| ((i as f32 * 0.07).sin() * amp * 32767.0) as i16)
            .collect()
    }

    /// Feeds `s` in 100 ms pieces, as the recording grows; the seconds at which it said Over or Nothing.
    fn run(s: &[i16]) -> Option<(Heard, f32)> {
        let mut t = Turn::new();
        for (i, c) in s.chunks(RATE / 10).enumerate() {
            match t.hear(c) {
                Heard::Listening => {}
                h => return Some((h, (i + 1) as f32 / 10.0)),
            }
        }
        None
    }

    fn wav(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 1, 0]);
        w.extend_from_slice(&16000u32.to_le_bytes());
        w.extend_from_slice(&32000u32.to_le_bytes());
        w.extend_from_slice(&[2, 0, 16, 0]);
        w.extend_from_slice(b"data\0\0\0\0"); // sizes unknown while it records
        w.extend_from_slice(&data);
        w
    }

    #[test]
    fn speech_then_a_long_quiet_ends_the_turn_about_1_2_s_after_the_speech() {
        let s = [tone(0.5, 0.0005), tone(1.5, 0.2), tone(3.0, 0.0005)].concat();
        let (h, at) = run(&s).unwrap();
        assert_eq!(h, Heard::Over);
        assert!((3.1..=3.4).contains(&at), "ended at {at} s");
    }

    #[test]
    fn short_pauses_between_words_do_not_end_it() {
        let s = [
            tone(1.0, 0.2),
            tone(0.8, 0.0),
            tone(1.0, 0.2),
            tone(0.9, 0.001),
            tone(0.5, 0.2),
        ]
        .concat();
        assert_eq!(run(&s), None);
    }

    #[test]
    fn quiet_before_anything_is_said_never_ends_it_early() {
        assert_eq!(run(&tone(4.0, 0.0005)), None);
        // a click is not speech
        let s = [tone(1.0, 0.0), tone(0.05, 0.5), tone(3.0, 0.0)].concat();
        assert_eq!(run(&s), None);
    }

    #[test]
    fn nothing_said_for_eight_seconds_gives_up() {
        let (h, at) = run(&tone(12.0, 0.0005)).unwrap();
        assert_eq!(h, Heard::Nothing);
        assert!((7.9..=8.2).contains(&at), "gave up at {at} s");
    }

    #[test]
    fn a_noisy_room_is_not_speech_but_a_voice_over_it_is() {
        let noise = |secs| tone(secs, 0.03);
        let s = [noise(1.0), tone(1.0, 0.3), noise(3.0)].concat();
        let (h, at) = run(&s).unwrap();
        assert_eq!(h, Heard::Over);
        assert!((3.1..=3.4).contains(&at), "ended at {at} s");
    }

    /// A stand-in for the models: speech is anything louder than 0.1, and a
    /// pause is finished when `finished` says so.
    struct Fake {
        finished: f32,
        asked: usize,
    }

    /// Models that cannot run: they say nothing is speech.
    struct Broken;

    impl Judge for Broken {
        fn reset(&mut self) {}
        fn speech(&mut self, _: &[f32]) -> f32 {
            0.0
        }
        fn finished(&mut self, _: &[f32]) -> f32 {
            0.0
        }
        fn failed(&self) -> bool {
            true
        }
    }

    #[test]
    fn models_that_cannot_run_leave_the_turn_to_the_quiet_rule() {
        let s = [tone(0.5, 0.0005), tone(1.5, 0.2), tone(3.0, 0.0005)].concat();
        let mut broken = Broken;
        let mut t = Turn::with(&mut broken);
        let first = s
            .chunks(RATE / 10)
            .enumerate()
            .find_map(|(i, c)| match t.hear(c) {
                Heard::Listening => None,
                h => Some((h, (i + 1) as f32 / 10.0)),
            });
        let (h, at) = first.unwrap();
        assert_eq!(h, Heard::Over, "not \"Nothing was heard\"");
        assert!(
            (3.0..=3.5).contains(&at),
            "1.2 s of quiet after the speech, at {at} s"
        );
    }

    #[test]
    fn under_the_voice_only_what_a_cut_in_keeps_is_held() {
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let mut t = Turn::with(&mut j);
        t.voice(true);
        for c in tone(30.0, 0.0005).chunks(1600) {
            assert_eq!(t.hear(c), Heard::Listening);
        }
        assert!(
            t.audio.len() <= BEFORE_CUT + (CUT_IN + 1) * CHUNK,
            "{} samples held",
            t.audio.len()
        );
    }

    impl Judge for Fake {
        fn reset(&mut self) {}
        fn speech(&mut self, chunk: &[f32]) -> f32 {
            let peak = chunk.iter().fold(0f32, |m, x| m.max(x.abs()));
            if peak > 0.1 {
                0.9
            } else {
                0.05
            }
        }
        fn finished(&mut self, audio: &[f32]) -> f32 {
            assert!(audio.len() <= 8 * RATE, "at most the last 8 s");
            self.asked += 1;
            self.finished
        }
    }

    fn run_with(s: &[i16], judge: &mut Fake) -> Option<(Heard, f32)> {
        let mut t = Turn::with(judge);
        for (i, c) in s.chunks(RATE / 10).enumerate() {
            match t.hear(c) {
                Heard::Listening => {}
                h => return Some((h, (i + 1) as f32 / 10.0)),
            }
        }
        None
    }

    #[test]
    fn a_finished_question_ends_the_turn_under_half_a_second_after_the_speech() {
        let s = [tone(0.5, 0.0005), tone(1.5, 0.2), tone(3.0, 0.0005)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let (h, at) = run_with(&s, &mut j).unwrap();
        assert_eq!(h, Heard::Over);
        assert!((2.4..=2.6).contains(&at), "ended at {at} s");
        assert_eq!(j.asked, 1);
    }

    #[test]
    fn a_pause_mid_thought_waits_and_the_rest_is_heard() {
        // "what is the capital of ... France": 1.5 s of quiet in the middle
        let s = [
            tone(1.0, 0.2),
            tone(1.5, 0.0005),
            tone(0.8, 0.2),
            tone(4.0, 0.0005),
        ]
        .concat();
        let mut j = Fake {
            finished: 0.1,
            asked: 0,
        };
        let (h, at) = run_with(&s, &mut j).unwrap();
        assert_eq!(h, Heard::Over);
        // never at the first pause; the second, also judged unfinished, ends after 3 s of quiet
        assert!((6.2..=6.4).contains(&at), "ended at {at} s");
        assert_eq!(j.asked, 2, "asked once per pause");
    }

    #[test]
    fn noise_that_is_not_speech_never_counts() {
        // a fan or a television hum: loud to a meter, not speech to the model
        let s = tone(12.0, 0.05);
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let (h, at) = run_with(&s, &mut j).unwrap();
        assert_eq!(h, Heard::Nothing);
        assert!((7.9..=8.2).contains(&at), "gave up at {at} s");
        assert_eq!(j.asked, 0);
    }

    /// Feeds `s` in 32 ms pieces with the app's voice on until `voice_off` s;
    /// what it heard, and when.
    fn run_over_voice(s: &[i16], voice_off: f32, judge: &mut Fake) -> Vec<(Heard, f32)> {
        let mut t = Turn::with(judge);
        let mut seen = vec![];
        for (i, c) in s.chunks(CHUNK).enumerate() {
            let at = (i + 1) as f32 * CHUNK as f32 / RATE as f32;
            t.voice(at <= voice_off);
            match t.hear(c) {
                Heard::Listening => {}
                h => {
                    seen.push((h, at));
                    if h != Heard::CutIn {
                        break;
                    }
                }
            }
        }
        seen.push((Heard::Listening, t.start() as f32 / RATE as f32));
        seen
    }

    #[test]
    fn speaking_over_the_voice_cuts_in_within_a_tenth_of_a_second() {
        // the voice plays (its echo taken out, so quiet here); at 2 s the person speaks
        let s = [tone(2.0, 0.0005), tone(1.5, 0.5), tone(1.0, 0.0005)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let seen = run_over_voice(&s, 10.0, &mut j);
        let (h, at) = seen[0];
        assert_eq!(h, Heard::CutIn);
        assert!((2.0..=2.15).contains(&at), "cut in at {at} s");
        // then it is a turn like any other, and the question starts a moment before the cut
        assert_eq!(seen[1].0, Heard::Over);
        let start = seen.last().unwrap().1;
        assert!((1.4..2.0).contains(&start), "starts at {start} s");
    }

    #[test]
    fn a_word_then_a_breath_after_cutting_in_is_not_the_whole_turn() {
        // "Sorry," over the voice, half a second's breath, then the question
        let s = [
            tone(2.0, 0.0005),
            tone(0.5, 0.5),
            tone(0.5, 0.0005),
            tone(1.5, 0.5),
            tone(2.0, 0.0005),
        ]
        .concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let seen = run_over_voice(&s, 10.0, &mut j);
        assert_eq!(seen[0].0, Heard::CutIn);
        assert_eq!(seen[1].0, Heard::Over);
        assert!(
            (4.9..=5.4).contains(&seen[1].1),
            "over at {} s, not at the breath",
            seen[1].1
        );
    }

    #[test]
    fn what_the_echo_canceller_leaves_of_the_voice_never_cuts_in() {
        // the start of an answer leaks through, softer than a person, though it is speech
        let s = [tone(1.0, 0.0005), tone(2.0, 0.15), tone(1.0, 0.0005)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let seen = run_over_voice(&s, 10.0, &mut j);
        assert!(seen.iter().all(|(h, _)| *h != Heard::CutIn), "{seen:?}");
    }

    #[test]
    fn quiet_while_the_voice_plays_is_not_counted_as_nothing_said() {
        // 10 s of the voice, then the person answers 2 s after it ended
        let s = [tone(12.0, 0.0005), tone(1.0, 0.2), tone(1.0, 0.0005)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let seen = run_over_voice(&s, 10.0, &mut j);
        assert_eq!(seen[0].0, Heard::Over, "{seen:?}");
        let start = seen.last().unwrap().1;
        assert!(
            (9.9..10.1).contains(&start),
            "starts when the voice ended: {start}"
        );
        // and nothing said for 8 s after the voice gives up
        let seen = run_over_voice(&tone(20.0, 0.0005), 10.0, &mut j);
        assert_eq!(seen[0].0, Heard::Nothing);
        assert!((17.9..18.2).contains(&seen[0].1), "{seen:?}");
    }

    #[test]
    fn a_click_of_speech_is_not_a_question() {
        let s = [tone(1.0, 0.0), tone(0.05, 0.5), tone(3.0, 0.0)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        assert_eq!(run_with(&s, &mut j), None);
    }

    #[test]
    fn a_blip_is_not_a_turn_but_a_one_word_answer_is() {
        // a cough, a click of a word from the next room: 0.1 s, then quiet
        let s = [tone(0.5, 0.0005), tone(0.1, 0.3), tone(9.0, 0.0005)].concat();
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let (h, at) = run_with(&s, &mut j).unwrap();
        assert_eq!(h, Heard::Nothing, "never Over: the blip is not a question");
        assert!((7.9..=8.2).contains(&at), "gave up at {at} s");
        // "Yes.": the app's own voice says it with 0.4 s of speech, Silero sure of 0.35 s of it
        let s = [tone(0.5, 0.0005), tone(0.3, 0.3), tone(2.0, 0.0005)].concat();
        assert_eq!(run_with(&s, &mut j).map(|h| h.0), Some(Heard::Over));
        // the blip, then a real question: the question is the turn, from its start
        let s = [
            tone(0.5, 0.0005),
            tone(0.1, 0.3),
            tone(1.5, 0.0005),
            tone(1.0, 0.3),
            tone(2.0, 0.0005),
        ]
        .concat();
        let mut t = Turn::with(&mut j);
        let over = s
            .chunks(RATE / 10)
            .find_map(|c| (t.hear(c) == Heard::Over).then_some(()));
        assert!(over.is_some());
        let start = t.start() as f32 / RATE as f32;
        assert!(
            (0.6..2.1).contains(&start),
            "starts after the blip: {start}"
        );
    }

    /// Like Silero on a hum, a tone or music: speech-ish for moments, never sure.
    struct Unsure;
    impl Judge for Unsure {
        fn reset(&mut self) {}
        fn speech(&mut self, chunk: &[f32]) -> f32 {
            if chunk.iter().any(|x| x.abs() > 0.1) {
                0.7
            } else {
                0.05
            }
        }
        fn finished(&mut self, _: &[f32]) -> f32 {
            0.9
        }
    }

    #[test]
    fn sound_the_speech_model_is_never_sure_of_is_not_a_turn_nor_a_cut_in() {
        // music with a beat: on and off, half-heartedly speech, for 10 s
        let beat: Vec<i16> = (0..10)
            .flat_map(|_| [tone(0.6, 0.3), tone(0.4, 0.0005)].concat())
            .collect();
        let mut u = Unsure;
        let mut t = Turn::with(&mut u);
        let mut seen = None;
        for (i, c) in beat.chunks(RATE / 10).enumerate() {
            match t.hear(c) {
                Heard::Listening => {}
                h => {
                    seen = Some((h, (i + 1) as f32 / 10.0));
                    break;
                }
            }
        }
        let (h, at) = seen.unwrap();
        assert_eq!(h, Heard::Nothing);
        assert!((7.9..=8.2).contains(&at), "gave up at {at} s");
        // a loud steady tone over the app's voice never cuts in
        let mut t = Turn::with(&mut u);
        t.voice(true);
        assert!(tone(5.0, 0.5)
            .chunks(CHUNK)
            .all(|c| t.hear(c) == Heard::Listening));
    }

    #[test]
    fn how_sure_the_speech_model_was_is_kept_for_the_turn() {
        let s = [tone(0.3, 0.0005), tone(1.0, 0.3), tone(2.0, 0.0005)].concat();
        let mut u = Unsure;
        let mut t = Turn::with(&mut u);
        // ended by the person (pressing again) while it spoke: kept, with how unsure it was
        s[..(1.3 * RATE as f32) as usize]
            .chunks(1600)
            .for_each(|c| {
                t.hear(c);
            });
        assert!((0.65..0.75).contains(&t.sure()), "{}", t.sure());
        let mut j = Fake {
            finished: 0.9,
            asked: 0,
        };
        let mut t = Turn::with(&mut j);
        assert!(s.chunks(1600).any(|c| t.hear(c) == Heard::Over));
        assert!(t.sure() > 0.85, "{}", t.sure());
        assert_eq!(Turn::new().sure(), 1.0, "no models: nothing to doubt");
    }

    #[test]
    fn what_speech_models_make_up_from_noise_is_not_a_question() {
        // never speech, however sure
        for junk in [
            "",
            "  ",
            ".",
            "...",
            "?",
            "Uh.",
            "Hmm...",
            "Um, uh.",
            "[BLANK_AUDIO]",
            "(music)",
            "Thank you. Thank you. Thank you.",
            "the the the the",
            "I'm going to go to the store. I'm going to go to the store. I'm going to go to the store.",
        ] {
            assert!(misheard(junk, 1.0), "{junk:?} should be dropped");
        }
        // what speech models write from noise, but people say too: dropped only when unsure
        for maybe in [
            "Thank you.",
            "Thank you for watching!",
            "thanks for watching",
            "you",
            "You.",
            "Bye.",
            "Thanks.",
        ] {
            assert!(misheard(maybe, 0.6), "{maybe:?} unsure should be dropped");
            assert!(
                !misheard(maybe, 0.97),
                "{maybe:?} said clearly is an answer"
            );
        }
        for real in [
            "Yes.",
            "No.",
            "Okay.",
            "Yeah.",
            "What is the capital of France?",
            "Draw me a picture of a fox.",
            "Thank you, and what about Rome?",
            "No, no, I meant the other one.",
            "Describe it.",
        ] {
            assert!(!misheard(real, 0.6), "{real:?} is speech");
        }
    }

    #[test]
    fn the_level_follows_the_sound() {
        let mut t = Turn::new();
        t.hear(&tone(0.1, 0.0005));
        let quiet = t.level();
        t.hear(&tone(0.1, 0.3));
        assert!(t.level() > 0.6 && quiet < 0.2, "{quiet} {}", t.level());
    }

    #[test]
    fn the_tail_of_a_growing_wav_is_read_piece_by_piece() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.wav");
        let all = wav(&[1, 2, 3, -4, 5]);
        let mut tail = Tail::default();
        assert!(tail.read(&p).is_empty(), "no file yet");
        std::fs::write(&p, &all[..30]).unwrap();
        assert!(tail.read(&p).is_empty(), "header not complete");
        std::fs::write(&p, &all[..44 + 3]).unwrap();
        assert_eq!(tail.read(&p), [1], "half a sample waits");
        std::fs::write(&p, &all).unwrap();
        assert_eq!(tail.read(&p), [2, 3, -4, 5]);
        assert!(tail.read(&p).is_empty());
    }

    #[test]
    fn a_turn_cut_in_over_the_voice_is_kept_from_where_it_starts() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("microphone.wav");
        std::fs::write(&p, wav(&[9, 9, 9, 1, 2, 3])).unwrap();
        let out = trim(&p, 3).unwrap();
        assert_eq!(Tail::default().read(&out), [1, 2, 3]);
        assert_eq!(&std::fs::read(&out).unwrap()[40..44], &6u32.to_le_bytes());
    }

    fn said(pieces: &[&str]) -> Vec<String> {
        let mut s = Spoken::default();
        let mut out = vec![];
        for p in pieces {
            out.extend(s.push(p));
        }
        out.extend(s.finish());
        out
    }

    #[test]
    fn a_sentence_is_ready_as_soon_as_it_ends_in_the_stream() {
        let mut s = Spoken::default();
        assert!(s.push("The capital of France is").is_empty());
        assert!(
            s.push(" Paris, a city on the Seine.").is_empty(),
            "the end may be 1.5"
        );
        assert_eq!(
            s.push(" It"),
            ["The capital of France is Paris, a city on the Seine."]
        );
        assert!(s.push(" has about two million people").is_empty());
        assert_eq!(s.finish(), ["It has about two million people."]);
        assert!(s.finish().is_empty());
    }

    #[test]
    fn pieces_split_anywhere_come_out_the_same() {
        let text = "Version 1.5 is out today, with many fixes. Dr. Smith wrote most of it! Thanks.";
        let whole = said(&[text]);
        let bytes: Vec<String> = text.chars().map(String::from).collect();
        let refs: Vec<&str> = bytes.iter().map(String::as_str).collect();
        assert_eq!(said(&refs), whole);
        assert_eq!(
            whole,
            [
                "Version 1.5 is out today, with many fixes.",
                "Dr. Smith wrote most of it! Thanks."
            ]
        );
    }

    #[test]
    fn markdown_marks_are_not_said() {
        let md = "## Paris\n\nParis is **the capital** of *France*, and `the` largest city.\n\n- The Louvre museum\n- The Eiffel tower\n1. First, take the metro\n2) Then walk\n> A quote here\n\n| a | b |\n|---|---|\n| one | two |\n";
        let all = said(&[md]).join(" ");
        assert!(!all.contains(['*', '#', '`', '|', '>']), "{all}");
        assert!(
            !all.contains("1.") && !all.contains("2)") && !all.contains("---"),
            "{all}"
        );
        assert!(
            all.contains("Paris is the capital of France, and the largest city."),
            "{all}"
        );
        assert!(
            all.contains("The Louvre museum. The Eiffel tower."),
            "{all}"
        );
        assert!(all.contains("First, take the metro. Then walk."), "{all}");
    }

    #[test]
    fn code_and_links_are_not_read_out() {
        let md = "Run this to list files:\n```sh\nls -la /tmp. echo done.\n```\nSee [the manual](https://example.com/a.b) or https://x.org/y for more. That is all for now, enjoy it.";
        let all = said(&[md]).join(" ");
        assert!(!all.contains("ls -la") && !all.contains("echo"), "{all}");
        assert!(
            !all.contains("http") && !all.contains("example.com") && !all.contains("x.org"),
            "{all}"
        );
        assert!(all.contains("The code is on the sheet."), "{all}");
        assert!(all.contains("See the manual or for more."), "{all}");
        // streamed a few letters at a time, it is the same
        let bytes: Vec<String> = md
            .chars()
            .collect::<Vec<_>>()
            .chunks(3)
            .map(|c| c.iter().collect())
            .collect();
        let refs: Vec<&str> = bytes.iter().map(String::as_str).collect();
        assert_eq!(said(&refs).join(" "), all);
    }

    #[test]
    fn an_answer_of_only_code_says_where_it_is() {
        assert_eq!(
            said(&["```\nfn main() {}\n```"]),
            ["The code is on the sheet."]
        );
        assert!(said(&["  \n\n"]).is_empty());
    }

    #[cfg(unix)]
    /// A gateway that streams `pieces` 150 ms apart as a chat answer, and keeps the question.
    fn fake_model(pieces: &'static [&'static str]) -> (u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            // the question: its head, then as many bytes as it says
            let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if n == 0 || body.len() >= len {
                    let _ = tx.send(text);
                    break;
                }
            }
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for p in pieces {
                let v = serde_json::json!({"choices": [{"delta": {"content": p}}]});
                let _ = s.write_all(format!("data: {v}\n\n").as_bytes());
                let _ = s.flush();
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            let _ = s.write_all(b"data: [DONE]\n\n");
        });
        (port, rx)
    }

    #[cfg(unix)]
    /// A speech model that hears `words` in anything.
    fn fake_ears(words: &'static str) -> u16 {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        std::thread::spawn(move || {
            for mut req in server.incoming_requests() {
                let mut body = vec![];
                let _ = req.as_reader().read_to_end(&mut body);
                let text = serde_json::json!({ "text": words }).to_string();
                let _ = req.respond(tiny_http::Response::from_string(text));
            }
        });
        port
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[cfg(unix)]
    fn nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    #[cfg(unix)]
    #[test]
    fn a_room_that_never_goes_quiet_ends_the_turn_at_the_longest() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        // a television: loud from start to end
        std::fs::write(dir.join("tv.wav"), wav(&tone(20.0, 0.3))).unwrap();
        let recorder = script(
            dir,
            "pw-record",
            &format!(
                "for a; do out=$a; done; cat '{}' > \"$out\"; exec sleep 30",
                dir.join("tv.wav").display()
            ),
        );
        let mic = crate::listen::Mic::start(&recorder, None).unwrap();
        let t = std::time::Instant::now();
        let keep = wait_turn(
            &mic,
            &mut || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                None
            },
            &mut |_| {},
            std::time::Duration::from_secs(1),
            None,
            &mut |_| false,
        );
        assert_eq!(keep, Ok(Some((0, 1.0))));
        assert!(
            t.elapsed() < std::time::Duration::from_secs(4),
            "{:?}",
            t.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_voice_that_never_ends_still_closes_the_microphone_at_the_longest() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        std::fs::write(dir.join("quiet.wav"), wav(&tone(1.0, 0.0005))).unwrap();
        let recorder = script(
            dir,
            "pw-record",
            &format!(
                "for a; do out=$a; done; cat '{}' > \"$out\"; exec sleep 30",
                dir.join("quiet.wav").display()
            ),
        );
        let mic = crate::listen::Mic::start(&recorder, None).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let keep = wait_turn(
                &mic,
                &mut || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    None
                },
                &mut |_| {},
                std::time::Duration::from_secs(1),
                None,
                // the voice is said for ever: a model that never answers, say
                &mut |_| true,
            );
            let _ = tx.send(keep);
        });
        let keep = rx.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(keep, Ok(Err("Nothing was heard.".to_string())));
    }

    #[cfg(unix)]
    #[test]
    fn a_spoken_turn_is_heard_answered_and_said_while_the_answer_is_still_written() {
        use std::sync::atomic::AtomicBool;
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .output_held()
            .is_err()
        {
            return eprintln!("skipped: no ffmpeg");
        }
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        // the recorder: a moment of quiet, a question, then quiet until it is told to stop
        let said = [tone(0.3, 0.0005), tone(0.8, 0.3), tone(2.0, 0.0005)].concat();
        std::fs::write(dir.join("said.wav"), wav(&said)).unwrap();
        let recorder = script(
            dir,
            "pw-record",
            &format!(
                "for a; do out=$a; done; cat '{}' > \"$out\"; exec sleep 30",
                dir.join("said.wav").display()
            ),
        );
        let mic = crate::listen::Mic::start(&recorder, None).unwrap();
        let t = std::time::Instant::now();
        let keep = wait_turn(
            &mic,
            &mut || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                None
            },
            &mut |_| {},
            TURN_LONGEST,
            None,
            &mut |_| false,
        );
        assert_eq!(
            keep,
            Ok(Some((0, 1.0))),
            "the quiet after the question ends the turn"
        );
        assert!(
            t.elapsed() < std::time::Duration::from_secs(3),
            "{:?}",
            t.elapsed()
        );
        let (_scratch, file) = mic.finish().unwrap();

        let ears = fake_ears("What is the capital of France?");
        let stop = AtomicBool::new(false);
        let question =
            crate::listen::listen(&file, ears, "k", "listen", &mut |_, _| {}, &stop).unwrap();
        assert_eq!(question, "What is the capital of France?");

        let (model, asked) = fake_model(&[
            "**Paris** is the capital",
            " of France, on the Seine.",
            " It has a famous `tower`",
            " and many [museums](https://x.org).",
        ]);
        let (tx, rx) = std::sync::mpsc::channel();
        let (ended_tx, ended_rx) = std::sync::mpsc::channel();
        let mut spoken = Spoken::default();
        let mut tx = Some(tx);
        let _asking = crate::ask::ask(
            model,
            "k",
            "talk",
            vec![("user".into(), question)],
            move |p| {
                let rest = match p {
                    crate::ask::Piece::Words(w) => spoken.push(&w),
                    _ => {
                        let _ = ended_tx.send(nanos());
                        let rest = spoken.finish();
                        for s in rest {
                            let _ = tx.as_ref().unwrap().send(s);
                        }
                        tx = None; // the answer is over: nothing more to say
                        return;
                    }
                };
                for s in rest {
                    let _ = tx.as_ref().unwrap().send(s);
                }
            },
        );
        let tts = script(
            dir,
            "llama-tts",
            r#"while [ $# -gt 0 ]; do case "$1" in -p) t="$2"; shift;; -o) o="$2"; shift;; esac; shift; done
printf '%s|' "$t" > "$o""#,
        );
        let log = dir.join("played");
        let player = script(
            dir,
            "pw-play",
            &format!(
                "printf '%s %s\\n' \"$(date +%s%N)\" \"$(cat \"$1\")\" >> '{}'",
                log.display()
            ),
        );
        let voice = crate::speak::Voice {
            model: dir.join("k.gguf"),
            mmproj: dir.join("mm.gguf"),
            speaker: None,
        };
        crate::speak::speak_from(&tts, &voice, None, rx, &player, None, &stop, &mut |_| {})
            .unwrap();

        assert!(asked
            .recv()
            .unwrap()
            .contains("What is the capital of France?"));
        let played = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<(u128, &str)> = played
            .lines()
            .map(|l| {
                let (t, w) = l.split_once(' ').unwrap();
                (t.parse().unwrap(), w)
            })
            .collect();
        assert_eq!(
            lines.iter().map(|l| l.1).collect::<Vec<_>>(),
            [
                "Paris is the capital of France, on the Seine.|",
                "It has a famous tower and many museums.|"
            ]
        );
        let ended = ended_rx.recv().unwrap();
        assert!(
            lines[0].0 < ended,
            "the first sentence is said before the answer is over"
        );
    }
}
