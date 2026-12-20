// Minimal GGUF metadata reader: parses only the header key/value block (never
// tensor data). A file it can read is a text model; picture models and
// projectors lack these keys. std only.
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct GgufInfo {
    pub n_layers: u32,
    pub n_ctx_train: u32,
    pub n_kv_heads: u32,
    pub head_dim: u32,
}

enum Val {
    U32(u32),
    U64(u64),
    Str(String),
    List(Vec<String>),
    Other,
}

fn read_u32<R: Read>(r: &mut R) -> Option<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> Option<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).ok()?;
    Some(u64::from_le_bytes(b))
}

// The file says how long each string and list is: past these, it is not read into memory.
const MOST_BYTES: u64 = 1 << 20;
const MOST_ITEMS: u64 = 256;

/// A string up to [`MOST_BYTES`]; a longer one is skipped and comes back as None.
fn read_str_or_skip<R: Read>(r: &mut R) -> Option<Option<String>> {
    let len = read_u64(r)?;
    if len > MOST_BYTES {
        skip_n(r, len)?;
        return Some(None);
    }
    let mut buf = Vec::new();
    r.take(len).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 == len).then(|| Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// A key or a name: one too long to be real ends the reading.
fn read_str<R: Read>(r: &mut R) -> Option<String> {
    read_str_or_skip(r)?
}

fn skip_n<R: Read>(r: &mut R, n: u64) -> Option<()> {
    let mut rem = n;
    let mut buf = [0u8; 4096];
    while rem > 0 {
        let take = rem.min(4096) as usize;
        r.read_exact(&mut buf[..take]).ok()?;
        rem -= take as u64;
    }
    Some(())
}

// Byte size of a fixed-width GGUF scalar type, if it is one.
fn fixed_size(t: u32) -> Option<u64> {
    match t {
        0 | 1 | 7 => Some(1), // u8, i8, bool
        2 | 3 => Some(2),     // u16, i16
        4..=6 => Some(4),     // u32, i32, f32
        10..=12 => Some(8),   // u64, i64, f64
        _ => None,
    }
}

fn skip_value<R: Read>(r: &mut R, t: u32) -> Option<()> {
    if let Some(sz) = fixed_size(t) {
        return skip_n(r, sz);
    }
    match t {
        8 => {
            let len = read_u64(r)?;
            skip_n(r, len)
        }
        9 => {
            let et = read_u32(r)?;
            let n = read_u64(r)?;
            if let Some(sz) = fixed_size(et) {
                skip_n(r, n.checked_mul(sz)?)
            } else {
                for _ in 0..n {
                    skip_value(r, et)?;
                }
                Some(())
            }
        }
        _ => None,
    }
}

// An array of strings, kept; any other array is skipped.
fn read_list<R: Read>(r: &mut R) -> Option<Val> {
    let et = read_u32(r)?;
    let n = read_u64(r)?;
    if et != 8 || n > MOST_ITEMS {
        for _ in 0..n {
            skip_value(r, et)?;
        }
        return Some(Val::Other);
    }
    (0..n)
        .map(|_| read_str(r))
        .collect::<Option<_>>()
        .map(Val::List)
}

// Read a metadata value, keeping the scalar/string kinds we may need and
// skipping (without allocating) arrays and floats we don't.
fn read_value<R: Read>(r: &mut R, t: u32) -> Option<Val> {
    match t {
        4 | 5 => Some(Val::U32(read_u32(r)?)),
        0 | 1 | 7 => {
            let mut b = [0u8; 1];
            r.read_exact(&mut b).ok()?;
            Some(Val::U32(b[0] as u32))
        }
        2 | 3 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).ok()?;
            Some(Val::U32(u16::from_le_bytes(b) as u32))
        }
        10 | 11 => Some(Val::U64(read_u64(r)?)),
        8 => Some(read_str_or_skip(r)?.map_or(Val::Other, Val::Str)),
        6 => {
            skip_n(r, 4)?;
            Some(Val::Other)
        }
        12 => {
            skip_n(r, 8)?;
            Some(Val::Other)
        }
        9 => {
            let et = read_u32(r)?;
            let n = read_u64(r)?;
            // per-layer counts (hybrid models' kv heads): the largest is what memory needs
            if matches!(et, 4 | 5) {
                let mut max = 0;
                for _ in 0..n {
                    max = max.max(read_u32(r)?);
                }
                return Some(Val::U32(max));
            }
            if let Some(sz) = fixed_size(et) {
                skip_n(r, n.checked_mul(sz)?)?;
            } else {
                for _ in 0..n {
                    skip_value(r, et)?;
                }
            }
            Some(Val::Other)
        }
        _ => None,
    }
}

/// What a GGUF says about itself: its text and number keys (true is 1), and
/// the speakers a voice model carries (its `voice.<name>` tensors).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Meta {
    texts: HashMap<String, String>,
    numbers: HashMap<String, u64>,
    lists: HashMap<String, Vec<String>>,
    pub voices: Vec<String>,
}

impl Meta {
    pub fn text(&self, k: &str) -> Option<&str> {
        self.texts.get(k).map(String::as_str)
    }
    pub fn number(&self, k: &str) -> Option<u64> {
        self.numbers.get(k).copied()
    }
    /// A list of words, kept only for the keys in [`LISTS`].
    pub fn list(&self, k: &str) -> &[String] {
        self.lists.get(k).map_or(&[], Vec::as_slice)
    }
    pub fn flag(&self, k: &str) -> bool {
        self.numbers.get(k).is_some_and(|v| *v != 0)
    }
}

/// The word lists worth keeping; the tokenizer's lists are far too long to read for nothing.
const LISTS: &[&str] = &["general.languages"];

fn read_kv(path: &Path) -> Option<(BufReader<File>, u64, HashMap<String, Val>)> {
    let mut r = BufReader::new(File::open(path).ok()?);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).ok()?;
    if &magic != b"GGUF" {
        return None;
    }
    let _version = read_u32(&mut r)?;
    let tensor_count = read_u64(&mut r)?;
    let kv_count = read_u64(&mut r)?;
    let mut map: HashMap<String, Val> = HashMap::new();
    for _ in 0..kv_count {
        let key = read_str(&mut r)?;
        let vtype = read_u32(&mut r)?;
        let val = if vtype == 9 && LISTS.contains(&key.as_str()) {
            read_list(&mut r)?
        } else {
            read_value(&mut r, vtype)?
        };
        map.insert(key, val);
    }
    Some((r, tensor_count, map))
}

/// The keys and the speaker names; reads the header only, never the weights.
pub fn read_meta(path: &Path) -> Option<Meta> {
    let (mut r, tensors, map) = read_kv(path)?;
    let mut m = Meta::default();
    for (k, v) in map {
        match v {
            Val::Str(s) => {
                m.texts.insert(k, s);
            }
            Val::U32(n) => {
                m.numbers.insert(k, n as u64);
            }
            Val::U64(n) => {
                m.numbers.insert(k, n);
            }
            Val::List(l) => {
                m.lists.insert(k, l);
            }
            Val::Other => {}
        }
    }
    for _ in 0..tensors {
        let name = read_str(&mut r)?;
        let dims = read_u32(&mut r)?;
        skip_n(&mut r, dims as u64 * 8 + 4 + 8)?;
        if let Some(v) = name.strip_prefix("voice.") {
            m.voices.push(v.to_string());
        }
    }
    Some(m)
}

pub fn read_info(path: &Path) -> Option<GgufInfo> {
    let (_, _, map) = read_kv(path)?;

    let get_u32 = |k: &str| -> Option<u32> {
        match map.get(k)? {
            Val::U32(v) => Some(*v),
            Val::U64(v) => Some(*v as u32),
            _ => None,
        }
    };
    let arch = match map.get("general.architecture")? {
        Val::Str(s) => s.clone(),
        _ => return None,
    };
    let n_layers = get_u32(&format!("{arch}.block_count"))?;
    let n_ctx_train = get_u32(&format!("{arch}.context_length"))?;
    let n_kv_heads = get_u32(&format!("{arch}.attention.head_count_kv"))?;
    let head_dim = get_u32(&format!("{arch}.attention.key_length")).or_else(|| {
        let n_embd = get_u32(&format!("{arch}.embedding_length"))?;
        let n_head = get_u32(&format!("{arch}.attention.head_count"))?;
        n_embd.checked_div(n_head)
    })?;
    Some(GgufInfo {
        n_layers,
        n_ctx_train,
        n_kv_heads,
        head_dim,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    // --- synthetic GGUF builder (little-endian) ---
    pub(crate) fn put_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    pub(crate) fn kv_str(out: &mut Vec<u8>, key: &str, val: &str) {
        put_str(out, key);
        out.extend_from_slice(&8u32.to_le_bytes()); // type STRING
        put_str(out, val);
    }
    pub(crate) fn kv_u32(out: &mut Vec<u8>, key: &str, val: u32) {
        put_str(out, key);
        out.extend_from_slice(&4u32.to_le_bytes()); // type UINT32
        out.extend_from_slice(&val.to_le_bytes());
    }

    pub(crate) fn synthetic_gguf() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes()); // version
        out.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
        out.extend_from_slice(&6u64.to_le_bytes()); // kv_count
        kv_str(&mut out, "general.architecture", "llama");
        kv_u32(&mut out, "llama.block_count", 4);
        kv_u32(&mut out, "llama.context_length", 2048);
        kv_u32(&mut out, "llama.attention.head_count_kv", 2);
        kv_u32(&mut out, "llama.embedding_length", 64);
        kv_u32(&mut out, "llama.attention.head_count", 8);
        out
    }

    #[test]
    fn reads_synthetic_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        std::fs::File::create(&p)
            .unwrap()
            .write_all(&synthetic_gguf())
            .unwrap();
        let info = read_info(&p).unwrap();
        assert_eq!(info.n_layers, 4);
        assert_eq!(info.n_ctx_train, 2048);
        assert_eq!(info.n_kv_heads, 2);
        assert_eq!(info.head_dim, 8); // embedding_length 64 / head_count 8
    }

    #[test]
    fn per_layer_head_counts_take_the_largest() {
        // LFM3 and other hybrids list kv heads per layer, 0 for layers without attention
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&5u64.to_le_bytes());
        kv_str(&mut out, "general.architecture", "lfm3");
        kv_u32(&mut out, "lfm3.block_count", 3);
        kv_u32(&mut out, "lfm3.context_length", 4096);
        put_str(&mut out, "lfm3.attention.head_count_kv");
        out.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
        out.extend_from_slice(&4u32.to_le_bytes()); // of UINT32
        out.extend_from_slice(&3u64.to_le_bytes());
        for v in [0u32, 4, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        kv_u32(&mut out, "lfm3.attention.key_length", 128);
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.gguf");
        std::fs::write(&p, out).unwrap();
        let info = read_info(&p).unwrap();
        assert_eq!((info.n_kv_heads, info.head_dim), (4, 128));
    }

    /// The header of a real projector, as `llama.cpp` writes it: keys, then tensor infos.
    pub(crate) fn projector(keys: &[(&str, Option<&str>)], tensors: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
        out.extend_from_slice(&(keys.len() as u64).to_le_bytes());
        for (k, v) in keys {
            match v {
                Some(v) => kv_str(&mut out, k, v),
                None => {
                    put_str(&mut out, k);
                    out.extend_from_slice(&7u32.to_le_bytes()); // BOOL
                    out.push(1);
                }
            }
        }
        for t in tensors {
            put_str(&mut out, t);
            out.extend_from_slice(&2u32.to_le_bytes()); // dims
            out.extend_from_slice(&256u64.to_le_bytes());
            out.extend_from_slice(&1u64.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // F32
            out.extend_from_slice(&0u64.to_le_bytes()); // offset
        }
        out
    }

    #[test]
    fn reads_a_projectors_keys_and_its_voices() {
        // ZONOS3 Mini's projector, as it is on disk
        let bytes = projector(
            &[
                ("general.architecture", Some("clip")),
                ("clip.has_audio_encoder", None),
                ("clip.audio.projector_type", Some("zonos3_spkenc")),
                ("clip.has_gen_audio_encoder", None),
                ("clip.gen.audio.projector_type", Some("zonos3_gen")),
                (
                    "clip.gen.audio.default_voice",
                    Some("Savannah_en-American_F_1"),
                ),
            ],
            &[
                "a.spk.fe.head.conv.weight",
                "voice.Cillian_en-Irish_M_1",
                "voice.Savannah_en-American_F_1",
            ],
        );
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("mmproj.gguf");
        std::fs::write(&p, bytes).unwrap();
        let m = read_meta(&p).unwrap();
        assert_eq!(m.text("general.architecture"), Some("clip"));
        assert!(m.flag("clip.has_gen_audio_encoder") && m.flag("clip.has_audio_encoder"));
        assert!(!m.flag("clip.has_vision_encoder"));
        assert_eq!(m.text("clip.audio.projector_type"), Some("zonos3_spkenc"));
        assert_eq!(
            m.voices,
            ["Cillian_en-Irish_M_1", "Savannah_en-American_F_1"]
        );
        assert_eq!(read_meta(&d.path().join("none.gguf")), None);
    }

    /// A header that claims `n` of something it does not hold, then ends.
    fn claims(kind: u32, n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&1u64.to_le_bytes());
        put_str(&mut out, "general.languages");
        out.extend_from_slice(&kind.to_le_bytes());
        if kind == 9 {
            out.extend_from_slice(&8u32.to_le_bytes()); // of STRING
        }
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(b"en");
        out
    }

    #[test]
    fn a_header_claiming_a_huge_string_or_list_ends_without_reading_it() {
        let d = tempfile::tempdir().unwrap();
        for bytes in [claims(8, 1 << 40), claims(9, 1 << 40), claims(9, u64::MAX)] {
            let p = d.path().join("liar.gguf");
            std::fs::write(&p, bytes).unwrap();
            let t = std::time::Instant::now();
            assert_eq!(read_meta(&p), None);
            assert_eq!(read_info(&p), None);
            assert!(t.elapsed().as_secs() < 2);
        }
    }

    #[test]
    fn overlong_values_are_dropped_and_the_rest_still_read() {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&3u64.to_le_bytes());
        kv_str(&mut out, "tokenizer.chat_template", &"x".repeat(2 << 20));
        put_str(&mut out, "general.languages");
        out.extend_from_slice(&9u32.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&300u64.to_le_bytes());
        for _ in 0..300 {
            put_str(&mut out, "en");
        }
        kv_u32(&mut out, "general.file_type", 15);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.gguf");
        std::fs::write(&p, out).unwrap();
        let m = read_meta(&p).unwrap();
        assert_eq!(m.text("tokenizer.chat_template"), None);
        assert!(m.list("general.languages").is_empty());
        assert_eq!(m.number("general.file_type"), Some(15));
    }

    #[test]
    fn garbage_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.gguf");
        std::fs::write(&p, b"not a gguf file at all").unwrap();
        assert_eq!(read_info(&p), None);
    }
}
