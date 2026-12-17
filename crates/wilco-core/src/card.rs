//! What each model is, in full: what its file says about itself (context,
//! size, quantization, chat template, projector), merged with a bundled table
//! for the models we know (languages, maker, licence, what it is good at),
//! taken from each model's card on Hugging Face. Plus the language a question
//! is written in, to offer a model that lists it.
use crate::gguf::{self, Meta};
use crate::roles;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Facts {
    pub maker: Option<String>,
    /// The languages it lists, by name.
    pub languages: Vec<String>,
    /// The same, as codes (en, el...), for the language check.
    #[serde(skip)]
    pub codes: Vec<String>,
    /// What the card says when it lists none.
    pub languages_said: Option<String>,
    pub tools: Option<bool>,
    /// Where `tools` comes from: "model card" or "chat template".
    pub tools_from: Option<String>,
    /// Its chat template can think before answering.
    pub thinks: bool,
    /// Writes answers (a transcriber only writes down speech).
    pub talks: bool,
    pub sees: bool,
    pub hears: bool,
    pub speaks: bool,
    /// The context it was trained for, in tokens.
    pub context: Option<u64>,
    /// Parameters, as the file says: "15B-A2.5B".
    pub params: Option<String>,
    pub quant: Option<String>,
    pub licence: Option<String>,
    pub good_at: Option<String>,
    /// The model card the table's facts come from.
    pub card: Option<String>,
}

struct Known {
    /// Matched against the model's id and file name, letters and digits only.
    key: &'static str,
    maker: &'static str,
    languages: &'static [&'static str],
    said: Option<&'static str>,
    /// None: the card does not say.
    tools: Option<bool>,
    licence: &'static str,
    good_at: &'static str,
    card: &'static str,
}

// Every fact below is from the card at `card` (read 2026-12-17); what a card does not say is None or empty.
const KNOWN: &[Known] = &[
    // https://huggingface.co/openbmb/MiniCPM5-15B-A2.5B — language: en, zh; tool-calling mode; apache-2.0
    Known {
        key: "minicpm5",
        maker: "OpenBMB",
        languages: &["en", "zh"],
        said: None,
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "Everyday answers, writing, code and tool use, on the device",
        card: "https://huggingface.co/openbmb/MiniCPM5-15B-A2.5B",
    },
    // https://huggingface.co/Qwen/Qwen3.6-35B-A3B — no language list; tool call parser documented; apache-2.0
    Known {
        key: "qwen3635ba3b",
        maker: "Qwen",
        languages: &[],
        said: None,
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "Careful reasoning, code and agents; reads pictures",
        card: "https://huggingface.co/Qwen/Qwen3.6-35B-A3B",
    },
    // https://huggingface.co/google/gemma-4-26B-A4B-it — "35+ languages, pre-trained on 140+"; native function calling; text and image
    Known {
        key: "gemma426b",
        maker: "Google DeepMind",
        languages: &[],
        said: Some("35 or more, not listed by name"),
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "Reasoning, code and pictures",
        card: "https://huggingface.co/google/gemma-4-26B-A4B-it",
    },
    // https://huggingface.co/google/gemma-4-E2B-it — as above; text, image and audio in
    Known {
        key: "gemma4e2b",
        maker: "Google DeepMind",
        languages: &[],
        said: Some("35 or more, not listed by name"),
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "A small model that reads pictures and hears speech",
        card: "https://huggingface.co/google/gemma-4-E2B-it",
    },
    // https://huggingface.co/unsloth/Inkling-2-Mini-GGUF — "English, general multilingual support"; tool use in its limits; apache-2.0; 1M context
    Known {
        key: "inkling2mini",
        maker: "Thinking Machines",
        languages: &[],
        said: Some("English, and other languages less well"),
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "General use with text and pictures, and a very long memory",
        card: "https://huggingface.co/unsloth/Inkling-2-Mini-GGUF",
    },
    // https://huggingface.co/LiquidAI/LFM3-Omni-2B — 16 text languages; tool calling from spoken requests; LFM Open License v1.0
    Known {
        key: "lfm3omni",
        maker: "Liquid AI",
        languages: &[
            "en", "ar", "zh", "fr", "de", "it", "ja", "ko", "pt", "es", "vi", "th", "id", "hi",
            "ru", "pl",
        ],
        said: None,
        tools: Some(true),
        licence: "LFM Open License v1.0",
        good_at: "Hears, sees and answers aloud, in one model",
        card: "https://huggingface.co/LiquidAI/LFM3-Omni-2B",
    },
    // https://huggingface.co/LiquidAI/LFM3-1.7B — 16 languages; tool calling; LFM Open License v1.0
    Known {
        key: "lfm317b",
        maker: "Liquid AI",
        languages: &[
            "en", "ar", "zh", "fr", "de", "it", "ja", "ko", "pt", "es", "vi", "th", "id", "hi",
            "ru", "pl",
        ],
        said: None,
        tools: Some(true),
        licence: "LFM Open License v1.0",
        good_at: "Quick answers, tool calls and structured output",
        card: "https://huggingface.co/LiquidAI/LFM3-1.7B",
    },
    // https://huggingface.co/Nanbeige/Nanbeige4.3-3B — language: en, zh; tool-use template; apache-2.0
    Known {
        key: "nanbeige",
        maker: "Nanbeige",
        languages: &["en", "zh"],
        said: None,
        tools: Some(true),
        licence: "Apache 2.0",
        good_at: "A small agent model: code, tools and office work",
        card: "https://huggingface.co/Nanbeige/Nanbeige4.3-3B",
    },
    // https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano — 14 languages; speech recognition; apache-2.0
    Known {
        key: "coheretranscribe",
        maker: "Cohere Labs",
        languages: &[
            "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
        ],
        said: None,
        tools: None,
        licence: "Apache 2.0",
        good_at: "Writes down speech, with the time of each word",
        card: "https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano",
    },
    // https://huggingface.co/hexgrad/Kokoro-82M — "Languages: Multiple", its metadata names en; apache-2.0
    Known {
        key: "kokoro",
        maker: "hexgrad",
        languages: &[],
        said: Some("Several, English named on the card"),
        tools: None,
        licence: "Apache 2.0",
        good_at: "Reads text aloud",
        card: "https://huggingface.co/hexgrad/Kokoro-82M",
    },
    // https://huggingface.co/black-forest-labs/flux-3-image-klein — language: en; flux-kommunity-license
    Known {
        key: "flux3imageklein",
        maker: "Black Forest Labs",
        languages: &["en"],
        said: None,
        tools: None,
        licence: "FLUX Kommunity License",
        good_at: "Draws pictures from words, and edits them",
        card: "https://huggingface.co/black-forest-labs/flux-3-image-klein",
    },
];

const NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ar", "Arabic"),
    ("zh", "Chinese"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pt", "Portuguese"),
    ("es", "Spanish"),
    ("vi", "Vietnamese"),
    ("th", "Thai"),
    ("id", "Indonesian"),
    ("hi", "Hindi"),
    ("ru", "Russian"),
    ("pl", "Polish"),
    ("el", "Greek"),
    ("nl", "Dutch"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("he", "Hebrew"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
    ("ro", "Romanian"),
];

/// "el" is "Greek"; a code we have no name for stays as it is.
pub fn language_name(code: &str) -> String {
    NAMES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(code.to_string(), |(_, n)| n.to_string())
}

/// llama.cpp's file types, as people know them.
fn quant_name(t: u64) -> Option<&'static str> {
    Some(match t {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        36 => "TQ1_0",
        37 => "TQ2_0",
        38 => "MXFP4",
        _ => return None,
    })
}

fn squash(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn known(names: &[&str]) -> Option<&'static Known> {
    let names: Vec<String> = names.iter().map(|n| squash(n)).collect();
    KNOWN
        .iter()
        .find(|k| names.iter().any(|n| n.contains(k.key)))
}

/// What the file says, before the table.
fn from_meta(meta: &Meta, can: roles::Can) -> Facts {
    let arch = meta.text("general.architecture").unwrap_or("");
    let template = meta.text("tokenizer.chat_template").unwrap_or("");
    let tools = template.contains("tools");
    let codes: Vec<String> = meta.list("general.languages").to_vec();
    let licence = meta
        .text("general.license.name")
        .or(meta.text("general.license"))
        .filter(|l| *l != "other")
        .map(str::to_string);
    Facts {
        maker: meta
            .text("general.organization")
            .or(meta.text("general.base_model.0.organization"))
            .map(str::to_string),
        languages: codes.iter().map(|c| language_name(c)).collect(),
        codes,
        tools: tools.then_some(true),
        tools_from: tools.then(|| "chat template".to_string()),
        thinks: template.contains("enable_thinking") || template.contains("<think>"),
        talks: can.talk,
        sees: can.see,
        hears: can.listen,
        speaks: can.voice,
        context: meta.number(&format!("{arch}.context_length")),
        params: meta.text("general.size_label").map(str::to_string),
        quant: meta
            .number("general.file_type")
            .and_then(quant_name)
            .map(str::to_string),
        licence,
        ..Facts::default()
    }
}

/// The table wins where it speaks: it was read from the model's card.
fn merge(mut f: Facts, k: &Known) -> Facts {
    f.maker = Some(k.maker.into());
    if !k.languages.is_empty() {
        f.codes = k.languages.iter().map(|c| c.to_string()).collect();
        f.languages = k.languages.iter().map(|c| language_name(c)).collect();
    }
    f.languages_said = k.said.map(str::to_string);
    if let Some(t) = k.tools {
        f.tools = Some(t);
        f.tools_from = Some("model card".into());
    }
    f.licence = Some(k.licence.into());
    f.good_at = Some(k.good_at.into());
    f.card = Some(k.card.into());
    f
}

/// Everything known about the model in `model` (with its projector), called `id`.
/// Read once per file and size: the header holds the whole tokenizer.
pub fn facts(id: &str, model: &Path, mmproj: Option<&Path>) -> Facts {
    type Seen = HashMap<(String, PathBuf, Option<PathBuf>), (u64, Facts)>;
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let len = std::fs::metadata(model).map_or(0, |m| m.len());
    let key = (
        id.to_string(),
        model.to_path_buf(),
        mmproj.map(Path::to_path_buf),
    );
    if let Some((l, f)) = SEEN.lock().unwrap().as_ref().and_then(|s| s.get(&key)) {
        if *l == len {
            return f.clone();
        }
    }
    let meta = gguf::read_meta(model).unwrap_or_default();
    let mut f = from_meta(&meta, roles::from_files(model, mmproj));
    let file = model
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if let Some(k) = known(&[id, &file]) {
        f = merge(f, k);
    }
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, (len, f.clone()));
    f
}

// The small words of each language. A word in several lists counts for each, so
// on its own it decides nothing; a language needs two more than any other.
const WORDS: &[(&str, &[&str])] = &[
    (
        "en",
        &[
            "the", "what", "how", "why", "who", "you", "and", "does", "this", "with", "please",
            "are", "my", "which", "would", "should", "could", "there", "about", "have", "your",
            "is", "it", "in", "of",
        ],
    ),
    (
        "fr",
        &[
            "le", "la", "les", "est", "quoi", "comment", "pourquoi", "vous", "je", "une", "des",
            "et", "pas", "bonjour", "merci", "avec", "pour", "dans", "sont", "mais", "en", "du",
            "que", "qui", "il",
        ],
    ),
    (
        "de",
        &[
            "der", "die", "das", "ist", "und", "nicht", "ich", "wie", "warum", "ein", "eine",
            "mit", "sie", "bitte", "danke", "auf", "wir", "kann", "sind", "es", "in", "du", "was",
        ],
    ),
    (
        "es",
        &[
            "el", "la", "los", "las", "qué", "que", "cómo", "por", "para", "una", "del", "está",
            "hola", "dónde", "gracias", "cuál", "gusta", "muy", "pero", "con", "en", "es", "me",
        ],
    ),
    (
        "it",
        &[
            "il", "la", "le", "che", "è", "perché", "non", "gli", "della", "sono", "ciao", "cosa",
            "dove", "grazie", "chi", "una", "per", "in", "me", "con",
        ],
    ),
    (
        "pt",
        &[
            "os", "que", "é", "não", "você", "olá", "onde", "isso", "obrigado", "obrigada", "uma",
            "qual", "em", "com", "para", "por", "me", "da", "do",
        ],
    ),
    (
        "nl",
        &[
            "het", "een", "wat", "hoe", "niet", "ik", "waarom", "van", "dat", "jij", "bedankt",
            "de", "en", "is", "in",
        ],
    ),
    (
        "pl",
        &[
            "jest",
            "nie",
            "jak",
            "co",
            "się",
            "czy",
            "dlaczego",
            "gdzie",
            "proszę",
            "dziękuję",
            "to",
        ],
    ),
    (
        "ro",
        &[
            "și", "şi", "este", "pentru", "care", "nu", "să", "cu", "într", "la", "ce", "de", "în",
            "mai", "sunt", "unde", "cum", "cel", "cea", "din",
        ],
    ),
];

// Scripts several languages share: named only when the language's own words are there.
const RUSSIAN: &[&str] = &[
    "что",
    "это",
    "почему",
    "где",
    "который",
    "которая",
    "сколько",
    "такое",
    "можно",
    "мне",
    "меня",
    "вы",
    "ты",
    "есть",
    "сейчас",
    "какой",
    "какая",
];
/// Letters of Ukrainian, Belarusian, Serbian and Macedonian, never Russian.
const NOT_RUSSIAN: &str = "іїєґўђјљњћџѓќѕ";
const ARABIC: &[&str] = &[
    "في",
    "من",
    "ما",
    "هل",
    "كم",
    "كيف",
    "أين",
    "لماذا",
    "الآن",
    "هذا",
    "هذه",
    "على",
    "إلى",
    "عن",
    "هو",
    "هي",
];
/// Letters of Persian, Urdu and Pashto, never Arabic.
const NOT_ARABIC: &str = "پچژگکیٹڈڑںےۓ";
const HINDI: &[&str] = &[
    "है",
    "हैं",
    "क्या",
    "में",
    "का",
    "की",
    "के",
    "नहीं",
    "आप",
    "मैं",
    "यह",
    "कैसे",
    "कहाँ",
    "क्यों",
    "हम",
    "तुम",
    "और",
];

/// The language `text` is written in, when it can be told: by the script most of
/// its letters are in (with the language's own words for a shared script), else,
/// for four words or more, by the small words of one language. None when unsure.
pub fn language_of(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| {
            c.is_whitespace()
                || (c.is_ascii_punctuation() && c != '\'')
                || "¿¡«»“”„…;·،؟।".contains(c)
        })
        .filter(|w| !w.is_empty())
        .collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let (mut letters, mut counts) = (0, HashMap::<&str, usize>::new());
    for c in text.chars() {
        let script = match c as u32 {
            0x0370..=0x03FF | 0x1F00..=0x1FFF => "greek",
            0x0400..=0x04FF => "cyrillic",
            0x0590..=0x05FF => "hebrew",
            0x0600..=0x06FF => "arabic",
            0x0900..=0x097F => "devanagari",
            0x0E00..=0x0E7F => "thai",
            0x3040..=0x30FF => "kana",
            0xAC00..=0xD7AF => "hangul",
            0x4E00..=0x9FFF => "han",
            _ if c.is_alphabetic() => "latin",
            _ => continue,
        };
        letters += 1;
        *counts.entry(script).or_default() += 1;
    }
    let n = |s: &str| counts.get(s).copied().unwrap_or(0);
    let most = |k: usize| k * 2 > letters;
    if most(n("han") + n("kana")) {
        return Some(if n("kana") > 0 { "ja" } else { "zh" });
    }
    let script = counts.iter().find(|(_, k)| most(**k)).map(|(s, _)| *s)?;
    match script {
        "greek" => Some("el"),
        "hebrew" => Some("he"),
        "thai" => Some("th"),
        "hangul" => Some("ko"),
        "cyrillic" => {
            (has(RUSSIAN) && !lower.contains(|c| NOT_RUSSIAN.contains(c))).then_some("ru")
        }
        "arabic" => (has(ARABIC) && !text.contains(|c| NOT_ARABIC.contains(c))).then_some("ar"),
        "devanagari" => has(HINDI).then_some("hi"),
        "latin" if words.len() >= 4 => {
            let mut scores: Vec<(&str, usize)> = WORDS
                .iter()
                .map(|(l, ws)| (*l, words.iter().filter(|w| ws.contains(w)).count()))
                .collect();
            // ș and ț are Romanian's own letters
            if lower.contains(['ș', 'ş', 'ț', 'ţ']) {
                scores.iter_mut().find(|(l, _)| *l == "ro").unwrap().1 += 2;
            }
            scores.sort_by_key(|a| std::cmp::Reverse(a.1));
            (scores[0].1 >= 2 && scores[0].1 >= scores[1].1 + 2).then_some(scores[0].0)
        }
        _ => None,
    }
}

/// When the chosen model lists languages and not `lang`: Some, with the first
/// of `others` that lists it, if any. None when it lists `lang`, or lists none.
pub fn better<'a>(
    lang: &str,
    chosen: &Facts,
    others: impl IntoIterator<Item = (&'a str, &'a Facts)>,
) -> Option<Option<&'a str>> {
    if chosen.codes.is_empty() || chosen.codes.iter().any(|c| c == lang) {
        return None;
    }
    Some(
        others
            .into_iter()
            .find(|(_, f)| f.codes.iter().any(|c| c == lang))
            .map(|(id, _)| id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::tests::{kv_str, kv_u32, put_str};

    /// A text model's header, as llama.cpp writes it.
    fn header(keys: &[(&str, &str)], numbers: &[(&str, u32)], langs: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GGUF");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        let n = keys.len() + numbers.len() + usize::from(!langs.is_empty()) + 1;
        out.extend_from_slice(&(n as u64).to_le_bytes());
        for (k, v) in keys {
            kv_str(&mut out, k, v);
        }
        for (k, v) in numbers {
            kv_u32(&mut out, k, *v);
        }
        // a long word list the reader must skip, like the tokenizer's
        put_str(&mut out, "tokenizer.ggml.tokens");
        out.extend_from_slice(&9u32.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&3u64.to_le_bytes());
        for t in ["a", "b", "c"] {
            put_str(&mut out, t);
        }
        if !langs.is_empty() {
            put_str(&mut out, "general.languages");
            out.extend_from_slice(&9u32.to_le_bytes());
            out.extend_from_slice(&8u32.to_le_bytes());
            out.extend_from_slice(&(langs.len() as u64).to_le_bytes());
            for l in langs {
                put_str(&mut out, l);
            }
        }
        out
    }

    fn write(d: &tempfile::TempDir, name: &str, bytes: Vec<u8>) -> PathBuf {
        let p = d.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn a_files_header_says_context_size_quant_languages_licence_and_template() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            &d,
            "Someone-7B-Q4_K_M.gguf",
            header(
                &[
                    ("general.architecture", "lfm3"),
                    ("general.size_label", "7B"),
                    ("general.license", "other"),
                    ("general.license.name", "lfm1.0"),
                    ("general.base_model.0.organization", "LiquidAI"),
                    (
                        "tokenizer.chat_template",
                        "{% if tools %}...{% endif %}{% if enable_thinking %}",
                    ),
                ],
                &[("lfm3.context_length", 262144), ("general.file_type", 15)],
                &["en", "el", "xx"],
            ),
        );
        let f = facts("someone", &p, None);
        assert_eq!(f.context, Some(262144));
        assert_eq!(f.params.as_deref(), Some("7B"));
        assert_eq!(f.quant.as_deref(), Some("Q4_K_M"));
        assert_eq!(f.licence.as_deref(), Some("lfm1.0"));
        assert_eq!(f.maker.as_deref(), Some("LiquidAI"));
        assert_eq!(f.languages, ["English", "Greek", "xx"]);
        assert_eq!(f.codes, ["en", "el", "xx"]);
        assert_eq!(
            (f.tools, f.tools_from.as_deref(), f.thinks),
            (Some(true), Some("chat template"), true)
        );
        assert!(f.talks && !f.sees && !f.hears && !f.speaks && f.card.is_none());
    }

    #[test]
    fn a_template_without_tools_says_nothing_about_them() {
        let d = tempfile::tempdir().unwrap();
        let p = write(
            &d,
            "x.gguf",
            header(
                &[
                    ("general.architecture", "llama"),
                    ("general.license", "apache-2.0"),
                    ("tokenizer.chat_template", "{{ messages }}"),
                ],
                &[],
                &[],
            ),
        );
        let f = facts("x", &p, None);
        assert_eq!((f.tools, f.tools_from, f.thinks), (None, None, false));
        assert_eq!(f.licence.as_deref(), Some("apache-2.0"));
        assert!(f.languages.is_empty());
    }

    #[test]
    fn a_known_model_takes_its_cards_facts_and_keeps_the_files() {
        let d = tempfile::tempdir().unwrap();
        // the preset's id says nothing; the file name does
        let p = write(
            &d,
            "MiniCPM5-15B-A2.5B-Q4_K_M.gguf",
            header(
                &[
                    ("general.architecture", "minicpm5_moe"),
                    ("general.size_label", "15B-A2.5B"),
                    ("tokenizer.chat_template", "plain"),
                ],
                &[("minicpm5_moe.context_length", 524288)],
                &[],
            ),
        );
        let f = facts("talk-model", &p, None);
        assert_eq!(f.languages, ["English", "Chinese"]);
        assert_eq!(
            (f.tools, f.tools_from.as_deref()),
            (Some(true), Some("model card"))
        );
        assert_eq!(f.licence.as_deref(), Some("Apache 2.0"));
        assert_eq!(f.maker.as_deref(), Some("OpenBMB"));
        assert_eq!(
            f.card.as_deref(),
            Some("https://huggingface.co/openbmb/MiniCPM5-15B-A2.5B")
        );
        assert_eq!(
            (f.context, f.params.as_deref()),
            (Some(524288), Some("15B-A2.5B"))
        );
    }

    #[test]
    fn a_card_that_lists_no_languages_says_so_and_keeps_the_files_list() {
        let f = merge(
            Facts {
                codes: vec!["en".into()],
                languages: vec!["English".into()],
                ..Facts::default()
            },
            known(&["gemma-4-26B-A4B-it-UD-IQ4_XS.gguf"]).unwrap(),
        );
        assert_eq!(f.languages, ["English"]);
        assert_eq!(
            f.languages_said.as_deref(),
            Some("35 or more, not listed by name")
        );
        assert!(known(&["gemma-4-E2B-it-Q4_0"]).unwrap().key == "gemma4e2b");
        assert!(known(&["lfm3-1.7b"]).unwrap().key == "lfm317b");
        assert!(known(&["nanbeige-3b"]).unwrap().key == "nanbeige");
        assert!(known(&["cohere-transcribe-nano"]).unwrap().key == "coheretranscribe");
        assert!(known(&["qwen3.6-35b-a3b-fast"]).unwrap().key == "qwen3635ba3b");
        assert!(known(&["some-new-model"]).is_none());
    }

    #[test]
    fn the_language_of_a_question() {
        assert_eq!(language_of("Τι ώρα είναι;"), Some("el"));
        assert_eq!(
            language_of("Πού είναι το πλησιέστερο φαρμακείο;"),
            Some("el")
        );
        assert_eq!(language_of("Который час?"), Some("ru"));
        assert_eq!(language_of("今何時ですか"), Some("ja"));
        assert_eq!(language_of("现在几点了"), Some("zh"));
        assert_eq!(language_of("¿Qué hora es en Madrid?"), Some("es"));
        assert_eq!(language_of("Me gusta la playa en verano"), Some("es"));
        assert_eq!(language_of("Wie spät ist es, bitte?"), Some("de"));
        assert_eq!(language_of("What time is it in Athens?"), Some("en"));
        assert_eq!(language_of("Pourquoi le ciel est bleu ?"), Some("fr"));
        assert_eq!(
            language_of("Merg la piață și la magazin pentru pâine"),
            Some("ro")
        );
        assert_eq!(
            language_of("Care este cel mai bun drum spre mare?"),
            Some("ro")
        );
        for unsure in [
            "ok",
            "12 + 4",
            "What is π to 10 digits?",
            "Who painted Van Gogh's Starry Night?",
            "Is MIT good?",
            "El Paso weather",
            "Die Hard cast",
            "chi square test",
            "Explain c and c++",
        ] {
            assert_eq!(language_of(unsure), None, "{unsure}");
        }
    }

    #[test]
    fn a_script_shared_by_many_languages_names_one_only_when_its_words_say_so() {
        // Ukrainian and Bulgarian write in Cyrillic too
        assert_eq!(language_of("Котра година?"), None);
        assert_eq!(language_of("Колко е часът?"), None);
        assert_eq!(language_of("Что это такое?"), Some("ru"));
        // Persian and Urdu write in the Arabic script
        assert_eq!(language_of("ساعت چند است؟"), None);
        assert_eq!(language_of("كم الساعة الآن؟"), Some("ar"));
        // Marathi and Nepali write in Devanagari
        assert_eq!(language_of("आप कैसे हैं?"), Some("hi"));
        assert_eq!(language_of("तुझे नाव काय आहे?"), None);
    }

    #[test]
    fn a_model_that_does_not_list_the_language_gets_a_better_one_offered() {
        let f = |codes: &[&str]| Facts {
            codes: codes.iter().map(|c| c.to_string()).collect(),
            ..Facts::default()
        };
        let (mini, lfm, cohere, gemma) = (f(&["en", "zh"]), f(&["en", "de"]), f(&["el"]), f(&[]));
        let others = [("gemma", &gemma), ("lfm", &lfm), ("cohere", &cohere)];
        assert_eq!(better("de", &mini, others), Some(Some("lfm")));
        assert_eq!(better("el", &mini, others), Some(Some("cohere")));
        assert_eq!(better("ja", &mini, others), Some(None));
        assert_eq!(better("en", &mini, others), None);
        // a model whose card lists no languages is never told it lacks one
        assert_eq!(better("de", &gemma, others), None);
    }
}
