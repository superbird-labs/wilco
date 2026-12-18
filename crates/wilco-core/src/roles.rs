//! What each model can do, and the roles a model can be chosen for: from the
//! engine's own list when it has the model, else from the GGUF files.
use crate::gguf;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Can {
    /// Writes answers.
    pub talk: bool,
    /// Reads pictures.
    pub see: bool,
    /// Writes down speech.
    pub listen: bool,
    /// Says text aloud.
    pub voice: bool,
    /// Hears speech and answers aloud, in one model.
    pub both: bool,
}

/// Every role, in the order the panel lists them. talk-spoken is Talk's own
/// talk model (talk when not chosen); voice is not a gateway name: Speak's voice.
pub const ROLES: &[&str] = &[
    "talk",
    "talk-spoken",
    "quick",
    "talk-careful",
    "work",
    "see",
    "listen",
    "voice",
    "voice-to-voice",
];

pub fn fits(role: &str, can: &Can) -> bool {
    match role {
        "talk" | "talk-spoken" | "quick" | "talk-careful" | "work" => can.talk,
        "see" => can.see,
        "listen" => can.listen,
        "voice" => can.voice,
        "voice-to-voice" => can.both,
        _ => false,
    }
}

/// Speech models that write words and nothing else.
fn transcriber_arch(arch: &str) -> bool {
    matches!(arch, "cohere_asr_v2" | "whisper")
}

/// Voice models, for a projector that cannot be read.
fn voice_arch(arch: &str) -> bool {
    matches!(
        arch,
        "kokoro" | "pockettts" | "zonos3" | "qwen3tts" | "chatterbox" | "tiny-voca"
    )
}

/// From the engine's list. It counts a voice model's speaker encoder as audio
/// in, so hearing only counts for a model that also writes.
pub fn from_modalities(inputs: &[String], outputs: &[String], transcriber: bool) -> Can {
    let has = |v: &[String], m: &str| v.iter().any(|x| x == m);
    let writes = outputs.is_empty() || has(outputs, "text");
    let listen = transcriber || (has(inputs, "audio") && writes);
    let voice = has(outputs, "audio");
    Can {
        talk: writes && !transcriber,
        see: has(inputs, "image") && writes,
        listen,
        voice,
        both: listen && voice && !transcriber,
    }
}

/// From the files: the model's architecture and its projector's encoders.
pub fn from_files(model: &Path, mmproj: Option<&Path>) -> Can {
    let Some(meta) = gguf::read_meta(model) else {
        return Can::default();
    };
    let arch = meta.text("general.architecture").unwrap_or("");
    let mm = mmproj.and_then(gguf::read_meta).unwrap_or_default();
    let audio_kind = mm
        .text("clip.audio.projector_type")
        .or(mm.text("clip.projector_type"))
        .unwrap_or("");
    let duplex = arch == "moshi";
    // a speaker encoder (`*_spkenc`) only copies a voice, it hears no words
    let hears = duplex || (mm.flag("clip.has_audio_encoder") && !audio_kind.ends_with("_spkenc"));
    let vision = mm.flag("clip.has_vision_encoder");
    // Qwen3-TTS Base only copies a voice it is given; with no voice of its own it cannot speak
    let speaks = duplex
        || ((mm.flag("clip.has_gen_audio_encoder") || voice_arch(arch))
            && !(arch == "qwen3tts" && mm.voices.is_empty()));
    let voice_only =
        (voice_arch(arch) || mm.flag("clip.has_gen_audio_encoder")) && !hears && !vision;
    let transcriber = transcriber_arch(arch);
    let mut inputs = vec![];
    if vision {
        inputs.push("image".to_string());
    }
    if hears {
        inputs.push("audio".to_string());
    }
    let mut outputs = vec![];
    if !voice_only {
        outputs.push("text".to_string());
    }
    if speaks {
        outputs.push("audio".to_string());
    }
    if outputs.is_empty() {
        return Can::default();
    }
    from_modalities(&inputs, &outputs, transcriber)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::tests::projector;

    /// A model and its projector as headers, shaped like the real files on disk.
    fn files(arch: &str, mm: &[(&str, Option<&str>)], voices: &[&str]) -> Can {
        let d = tempfile::tempdir().unwrap();
        let model = d.path().join("m.gguf");
        std::fs::write(
            &model,
            projector(&[("general.architecture", Some(arch))], &[]),
        )
        .unwrap();
        if mm.is_empty() {
            return from_files(&model, None);
        }
        let p = d.path().join("mmproj.gguf");
        let mut keys = vec![("general.architecture", Some("clip"))];
        keys.extend_from_slice(mm);
        let names: Vec<String> = voices.iter().map(|v| format!("voice.{v}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        std::fs::write(&p, projector(&keys, &names)).unwrap();
        from_files(&model, Some(&p))
    }
    const YES: Option<&str> = None;

    #[test]
    fn the_real_models_on_this_laptop_are_known_by_their_files() {
        // cohere-transcribe-2.0-nano
        let cohere = files(
            "cohere_asr_v2",
            &[
                ("clip.has_audio_encoder", YES),
                ("clip.projector_type", Some("cohere_asr_v2")),
            ],
            &[],
        );
        assert_eq!(
            cohere,
            Can {
                listen: true,
                ..Can::default()
            }
        );
        // LFM3 1.7B, no projector
        assert_eq!(
            files("lfm3", &[], &[]),
            Can {
                talk: true,
                ..Can::default()
            }
        );
        // Qwen 3.6 35B with its picture projector
        let qwen = files(
            "qwen35moe",
            &[
                ("clip.has_vision_encoder", YES),
                ("clip.projector_type", Some("qwen3vl_merger")),
            ],
            &[],
        );
        assert_eq!(
            qwen,
            Can {
                talk: true,
                see: true,
                ..Can::default()
            }
        );
        // Gemma 4 E2B: pictures and speech in, words out
        let gemma = files(
            "gemma4",
            &[
                ("clip.has_vision_encoder", YES),
                ("clip.has_audio_encoder", YES),
                ("clip.audio.projector_type", Some("gemma4a")),
            ],
            &[],
        );
        assert_eq!(
            gemma,
            Can {
                talk: true,
                see: true,
                listen: true,
                ..Can::default()
            }
        );
        // Kokoro: one gen-audio projector whose type does not end in _gen, 54 speakers
        let kokoro = files(
            "kokoro",
            &[
                ("clip.has_gen_audio_encoder", YES),
                ("clip.gen.audio.projector_type", Some("kokoro")),
            ],
            &["af_heart"],
        );
        assert_eq!(
            kokoro,
            Can {
                voice: true,
                ..Can::default()
            }
        );
        // Pocket TTS
        let pocket = files(
            "pockettts",
            &[
                ("clip.has_gen_audio_encoder", YES),
                ("clip.gen.audio.projector_type", Some("pockettts_gen")),
            ],
            &["alba"],
        );
        assert_eq!(
            pocket,
            Can {
                voice: true,
                ..Can::default()
            }
        );
        // ZONOS3: its audio encoder only copies voices, it does not write down speech
        let zonos = files(
            "zonos3",
            &[
                ("clip.has_audio_encoder", YES),
                ("clip.audio.projector_type", Some("zonos3_spkenc")),
                ("clip.has_gen_audio_encoder", YES),
                ("clip.gen.audio.projector_type", Some("zonos3_gen")),
            ],
            &["Savannah_en-American_F_1"],
        );
        assert_eq!(
            zonos,
            Can {
                voice: true,
                ..Can::default()
            }
        );
        // Chatterbox: the model file says gpt2, only the projector tells
        let chatterbox = files(
            "gpt2",
            &[
                ("clip.has_audio_encoder", YES),
                ("clip.audio.projector_type", Some("chatterbox_spkenc")),
                ("clip.has_gen_audio_encoder", YES),
            ],
            &[],
        );
        assert_eq!(
            chatterbox,
            Can {
                voice: true,
                ..Can::default()
            }
        );
        // LFM3-Omni: hears, sees, writes and speaks
        let omni = files(
            "lfm3",
            &[
                ("clip.has_vision_encoder", YES),
                ("clip.has_audio_encoder", YES),
                ("clip.audio.projector_type", Some("lfm3a")),
                ("clip.has_gen_audio_encoder", YES),
                ("clip.gen.audio.projector_type", Some("lfm3a_gen")),
            ],
            &[],
        );
        assert_eq!(
            omni,
            Can {
                talk: true,
                see: true,
                listen: true,
                voice: true,
                both: true
            }
        );
        // Qwen3-TTS Base: copies a voice only, with no speaker of its own
        let qwen_tts = files(
            "qwen3tts",
            &[
                ("clip.has_audio_encoder", YES),
                ("clip.audio.projector_type", Some("qwen3tts_spkenc")),
                ("clip.has_gen_audio_encoder", YES),
            ],
            &[],
        );
        assert!(!qwen_tts.voice && !qwen_tts.talk);
        // Moshi hears and speaks at once
        assert!(files("moshi", &[], &[]).both);
    }

    #[test]
    fn the_engines_list_is_read_the_same_way() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // as /v1/models of llama.cpp b13265 lists them
        assert_eq!(
            from_modalities(&s(&["text", "audio"]), &s(&["text"]), true),
            Can {
                listen: true,
                ..Can::default()
            }
        );
        assert_eq!(
            from_modalities(&s(&["text", "audio"]), &s(&["audio"]), false),
            Can {
                voice: true,
                ..Can::default()
            }
        );
        assert_eq!(
            from_modalities(
                &s(&["text", "image", "audio"]),
                &s(&["text", "audio"]),
                false
            ),
            Can {
                talk: true,
                see: true,
                listen: true,
                voice: true,
                both: true
            }
        );
        assert_eq!(
            from_modalities(&s(&["image"]), &[], false),
            Can {
                talk: true,
                see: true,
                ..Can::default()
            }
        );
    }

    #[test]
    fn work_needs_a_talker() {
        let i = ROLES.iter().position(|r| *r == "work").unwrap();
        assert_eq!(ROLES[i - 1], "talk-careful");
        let talker = Can {
            talk: true,
            ..Can::default()
        };
        assert!(fits("work", &talker));
        let seer = Can {
            see: true,
            ..Can::default()
        };
        assert!(!fits("work", &seer));
    }

    #[test]
    fn a_model_is_offered_only_for_what_it_can_do() {
        let zonos = Can {
            voice: true,
            ..Can::default()
        };
        assert!(fits("voice", &zonos));
        for r in [
            "talk",
            "talk-spoken",
            "quick",
            "see",
            "listen",
            "voice-to-voice",
            "nonsense",
        ] {
            assert!(!fits(r, &zonos), "{r}");
        }
        let omni = Can {
            talk: true,
            see: true,
            listen: true,
            voice: true,
            both: true,
        };
        assert!(ROLES.iter().all(|r| fits(r, &omni)));
        assert!(!files("gpt2-unreadable-model-file", &[], &[]).voice);
        assert_eq!(
            from_files(Path::new("/nonexistent.gguf"), None),
            Can::default()
        );
    }

    #[test]
    #[ignore = "reads the real models on this computer"]
    fn the_real_files_on_disk() {
        let home = dirs::home_dir().unwrap();
        let spike = home.join(".cache/sph-voice-spike");
        let m = home.join("models");
        let check = |model: std::path::PathBuf, mm: std::path::PathBuf, want: Can| {
            if model.exists() {
                assert_eq!(from_files(&model, Some(&mm)), want, "{}", model.display());
            }
        };
        let voice = Can {
            voice: true,
            ..Can::default()
        };
        check(
            m.join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
            m.join("cohere-transcribe-2.0-nano-mmproj-Q8_0.gguf"),
            Can {
                listen: true,
                ..Can::default()
            },
        );
        check(
            m.join("gemma-4-E2B-it-GGUF/gemma-4-E2B-it-Q4_0.gguf"),
            m.join("gemma-4-E2B-it-GGUF/mmproj-gemma-4-E2B-it-Q8_0.gguf"),
            Can {
                talk: true,
                see: true,
                listen: true,
                ..Can::default()
            },
        );
        check(
            m.join("voices/Kokoro-82M-GGUF/Kokoro-82M-F32.gguf"),
            m.join("voices/Kokoro-82M-GGUF/mmproj-Kokoro-82M-F16.gguf"),
            voice,
        );
        check(
            spike.join("ZONOS3-Mini-GGUF/ZONOS3-Mini-Q8_0.gguf"),
            spike.join("ZONOS3-Mini-GGUF/mmproj-ZONOS3-Mini-F32.gguf"),
            voice,
        );
        check(
            spike.join("pocket-tts-without-voice-cloning/pocket-tts-en.gguf"),
            spike.join("pocket-tts-without-voice-cloning/mmproj-pocket-tts-en.gguf"),
            voice,
        );
        check(
            spike.join("chatterbox-turbo-GGUF/chatterbox-turbo-Q8_0.gguf"),
            spike.join("chatterbox-turbo-GGUF/mmproj-chatterbox-turbo-F16.gguf"),
            voice,
        );
        check(
            spike.join("Soprano-1.1-80M-GGUF/Soprano-1.1-80M-Q8_0.gguf"),
            spike.join("Soprano-1.1-80M-GGUF/mmproj-Soprano-1.1-80M-F16.gguf"),
            voice,
        );
        check(
            spike.join("LFM3-Omni-2B-GGUF/LFM3-Omni-2B-Q4_K_M.gguf"),
            spike.join("LFM3-Omni-2B-GGUF/mmproj-LFM3-Omni-2B-Q8_0.gguf"),
            Can {
                talk: true,
                see: true,
                listen: true,
                voice: true,
                both: true,
            },
        );
        check(
            spike.join("Qwen3-TTS-12Hz-1.7B-Base-GGUF/Qwen3-TTS-12Hz-1.7B-Base-Q4_K_M.gguf"),
            spike.join("Qwen3-TTS-12Hz-1.7B-Base-GGUF/mmproj-Qwen3-TTS-12Hz-1.7B-Base-Q8_0.gguf"),
            Can::default(),
        );
    }
}
