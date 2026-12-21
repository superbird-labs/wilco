//! Settings in `<config dir>/wilco/config.json`: the gateway port,
//! its key, where models live, and any friendly names the user changed.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The person's own name, face and character line for one model.
/// The person's one approval switch. Only the person sets it; nothing the model or a page
/// says reaches it. Older saves load: Ask for everything is Ask for risky, and the Workshop's
/// Free in the sandbox is Approve all.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Approvals {
    #[default]
    #[serde(alias = "everything")]
    Risky,
    #[serde(alias = "free")]
    All,
}

impl Approvals {
    pub fn label(self) -> &'static str {
        match self {
            Approvals::Risky => "Ask for risky",
            Approvals::All => "Approve all",
        }
    }
}

/// Night, Day, or whatever the computer is set to; a word Wilco does not know matches the computer.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Light {
    Night,
    Day,
    #[default]
    #[serde(other)]
    System,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub face: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_port")]
    pub gateway_port: u16,
    pub key: String,
    /// Friendly names the user set; they win over the defaults.
    #[serde(default)]
    pub aliases: Option<BTreeMap<String, String>>,
    #[serde(default = "default_models_dir")]
    pub models_dir: PathBuf,
    #[serde(default = "default_preset")]
    pub preset: Option<PathBuf>,
    /// Speak's voice model (its file name without .gguf); Kokoro when none.
    #[serde(default)]
    pub voice: Option<String>,
    /// Which of the voice's speakers; the voice's own default when none.
    #[serde(default)]
    pub speaker: Option<String>,
    /// Models taken off the list: their files stay, the engine leaves them out.
    #[serde(default)]
    pub hidden: Vec<String>,
    /// A quiet model gives its memory back after this many minutes; 0 never.
    #[serde(default = "default_sleep")]
    pub sleep_minutes: u32,
    /// How many models can be awake together.
    #[serde(default = "default_at_once")]
    pub models_at_once: u8,
    /// Where pictures go; `~/Pictures/Wilco` when none.
    #[serde(default)]
    pub pictures_dir: Option<PathBuf>,
    /// The one approval switch, for the Workshop, Use this computer and Browse.
    #[serde(default, alias = "browse_mode")]
    pub approvals: Approvals,
    /// The page's light: Night, Day or Match my computer.
    #[serde(default)]
    pub light: Light,
    /// The person's name, face and line per exact model id.
    #[serde(default)]
    pub looks: BTreeMap<String, Look>,
    /// The panel's shortcuts off Linux (Omarchy's own files hold them there); None: the defaults.
    #[serde(default)]
    pub shortcuts: Option<Shortcuts>,
}

/// Keys for asking and for talking out loud; None takes that shortcut away.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shortcuts {
    #[serde(default)]
    pub ask: Option<String>,
    #[serde(default)]
    pub talk: Option<String>,
}

fn default_sleep() -> u32 {
    10
}
fn default_at_once() -> u8 {
    2
}

fn default_port() -> u16 {
    4321
}
fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}
fn default_models_dir() -> PathBuf {
    home().join("models")
}
fn default_preset() -> Option<PathBuf> {
    Some(home().join(".config/llama/models.ini")).filter(|p| p.exists())
}

pub fn config_path() -> PathBuf {
    crate::folders::config_dir().join("config.json")
}

/// Reads the settings, or writes new ones (with a fresh key, readable only by
/// this user) when there are none. A damaged file is reported, never replaced,
/// so apps already using the key keep working once it is fixed.
pub fn load_or_create_at(path: &Path) -> Result<Config, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            format!(
                "The settings file {} is damaged ({e}). Fix or delete it.",
                path.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let c = Config {
                gateway_port: default_port(),
                key: crate::gateway::new_key(),
                aliases: None,
                models_dir: default_models_dir(),
                preset: default_preset(),
                voice: None,
                speaker: None,
                hidden: vec![],
                sleep_minutes: default_sleep(),
                models_at_once: default_at_once(),
                pictures_dir: None,
                approvals: Approvals::default(),
                light: Light::default(),
                looks: BTreeMap::new(),
                shortcuts: None,
            };
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let mut f = crate::platform::fs::create_private(path)
                .map_err(|e| format!("Could not save settings to {}: {e}", path.display()))?;
            f.write_all(serde_json::to_string_pretty(&c).unwrap().as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(c)
        }
        Err(e) => Err(format!("Could not read {}: {e}", path.display())),
    }
}

/// Changes the settings: written to a private temporary file and renamed
/// over the old one, so a crash never leaves half a settings file (and never
/// loses the key).
fn update_at(path: &Path, change: impl FnOnce(&mut Config)) -> Result<(), String> {
    let mut c = load_or_create_at(path)?;
    change(&mut c);
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = crate::platform::fs::create_private(&tmp)
        .map_err(|e| format!("Could not save settings to {}: {e}", tmp.display()))?;
    f.write_all(serde_json::to_string_pretty(&c).unwrap().as_bytes())
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("Could not save settings to {}: {e}", path.display()))
}

/// Remembers that `role` (talk, quick, see...) means model `id`.
pub fn choose_at(path: &Path, role: &str, id: &str) -> Result<(), String> {
    update_at(path, |c| {
        c.aliases
            .get_or_insert_with(BTreeMap::new)
            .insert(role.to_string(), id.to_string());
    })
}

/// Remembers Speak's voice, and which of its speakers.
pub fn choose_voice_at(path: &Path, voice: &str, speaker: Option<&str>) -> Result<(), String> {
    update_at(path, |c| {
        c.voice = Some(voice.to_string());
        c.speaker = speaker.map(String::from);
    })
}

pub fn choose_voice(voice: &str, speaker: Option<&str>) -> Result<(), String> {
    choose_voice_at(&config_path(), voice, speaker)
}

/// Models are looked for, and downloaded, in `dir` from now on.
pub fn use_models_dir_at(path: &Path, dir: &Path) -> Result<(), String> {
    update_at(path, |c| c.models_dir = dir.to_path_buf())
}

pub fn use_models_dir(dir: &Path) -> Result<(), String> {
    use_models_dir_at(&config_path(), dir)
}

/// Takes model `id` off the list (`listed` false), or puts it back.
pub fn list_at(path: &Path, id: &str, listed: bool) -> Result<(), String> {
    update_at(path, |c| {
        c.hidden.retain(|h| h != id);
        if !listed {
            c.hidden.push(id.to_string());
        }
    })
}

pub fn list(id: &str, listed: bool) -> Result<(), String> {
    list_at(&config_path(), id, listed)
}

/// How soon models sleep (5, 10, 30 or 60 minutes, 0 never) and how many are awake at once (1 to 3).
pub fn set_engine_at(path: &Path, sleep_minutes: u32, models_at_once: u8) -> Result<(), String> {
    if ![0, 5, 10, 30, 60].contains(&sleep_minutes) {
        return Err(format!(
            "Models cannot sleep after {sleep_minutes} minutes."
        ));
    }
    if !(1..=3).contains(&models_at_once) {
        return Err(format!("{models_at_once} models at once is not offered."));
    }
    update_at(path, |c| {
        c.sleep_minutes = sleep_minutes;
        c.models_at_once = models_at_once;
    })
}

pub fn set_engine(sleep_minutes: u32, models_at_once: u8) -> Result<(), String> {
    set_engine_at(&config_path(), sleep_minutes, models_at_once)
}

/// The approval switch, from now on.
pub fn set_approvals_at(path: &Path, a: Approvals) -> Result<(), String> {
    update_at(path, |c| c.approvals = a)
}

pub fn set_approvals(a: Approvals) -> Result<(), String> {
    set_approvals_at(&config_path(), a)
}

pub fn set_light_at(path: &Path, l: Light) -> Result<(), String> {
    update_at(path, |c| c.light = l)
}

pub fn set_light(l: Light) -> Result<(), String> {
    set_light_at(&config_path(), l)
}

pub fn set_shortcuts_at(path: &Path, keys: Shortcuts) -> Result<(), String> {
    update_at(path, |c| c.shortcuts = Some(keys))
}

pub fn set_shortcuts(keys: Shortcuts) -> Result<(), String> {
    set_shortcuts_at(&config_path(), keys)
}

/// Pictures go to `dir` from now on.
pub fn use_pictures_dir(dir: &Path) -> Result<(), String> {
    update_at(&config_path(), |c| c.pictures_dir = Some(dir.to_path_buf()))
}

/// Control characters (line breaks, tabs), bidi controls and line/paragraph separators.
pub(crate) fn unsafe_text(s: &str) -> bool {
    s.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}')
    })
}

/// Trims a field; empty becomes `None`; `max` counts characters.
fn clean(v: Option<String>, max: usize, err: &str) -> Result<Option<String>, String> {
    let v = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    match v {
        Some(s) if s.chars().count() > max => Err(err.to_string()),
        v => Ok(v),
    }
}

/// Keeps the person's look for model `id`; `None`, or a look with nothing
/// in it, goes back to the original. Checked before anything is written.
pub fn set_look_at(path: &Path, id: &str, look: Option<Look>) -> Result<(), String> {
    if id.is_empty() {
        return Err("A model needs a name to be given a look.".into());
    }
    if id.chars().count() > 512 {
        return Err("A model name can be up to 512 characters.".into());
    }
    let look = match look {
        None => None,
        Some(l) => {
            let name = clean(l.name, 40, "A name can be up to 40 characters.")?;
            if name.as_deref().is_some_and(unsafe_text) {
                return Err("A name cannot hold line breaks or tabs.".into());
            }
            let line = clean(l.line, 140, "A character line can be up to 140 characters.")?;
            if line.as_deref().is_some_and(unsafe_text) {
                return Err("A character line cannot hold line breaks or tabs.".into());
            }
            let face = clean(l.face, usize::MAX, "")?;
            if let Some(f) = &face {
                if f.len() > 40
                    || !f
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                {
                    return Err(format!("There is no face called \"{f}\"."));
                }
            }
            let l = Look { name, face, line };
            (l != Look::default()).then_some(l)
        }
    };
    update_at(path, |c| match look {
        Some(l) => {
            c.looks.insert(id.to_string(), l);
        }
        None => {
            c.looks.remove(id);
        }
    })
}

pub fn set_look(id: &str, look: Option<Look>) -> Result<(), String> {
    set_look_at(&config_path(), id, look)
}

pub fn choose(role: &str, id: &str) -> Result<(), String> {
    choose_at(&config_path(), role, id)
}

pub fn load_or_create() -> Result<Config, String> {
    load_or_create_at(&config_path())
}

pub fn merged_aliases(
    cfg: &Config,
    mut defaults: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    if let Some(user) = &cfg.aliases {
        defaults.extend(user.clone());
    }
    defaults
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_new_models_folder_is_kept_with_the_key() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let key = load_or_create_at(&p).unwrap().key;
        use_models_dir_at(&p, Path::new("/somewhere/models")).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(c.models_dir, Path::new("/somewhere/models"));
        assert_eq!(c.key, key);
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn first_load_creates_a_private_file_with_a_key() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/config.json");
        let c = load_or_create_at(&p).unwrap();
        assert!(c.key.starts_with("wilco-"));
        assert_eq!(c.gateway_port, 4321);
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn shortcuts_are_kept_and_an_old_file_has_none() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        assert_eq!(load_or_create_at(&p).unwrap().shortcuts, None);
        let keys = Shortcuts {
            ask: Some("Cmd+Shift+Space".into()),
            talk: None,
        };
        set_shortcuts_at(&p, keys.clone()).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().shortcuts, Some(keys));
    }

    #[test]
    fn second_load_keeps_the_key() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let a = load_or_create_at(&p).unwrap();
        let b = load_or_create_at(&p).unwrap();
        assert_eq!(a.key, b.key);
    }

    #[test]
    fn user_aliases_win() {
        let d = tempfile::tempdir().unwrap();
        let mut c = load_or_create_at(&d.path().join("c.json")).unwrap();
        c.aliases = Some(BTreeMap::from([(
            "talk".to_string(),
            "lfm3-1.7b".to_string(),
        )]));
        let defaults = BTreeMap::from([
            ("talk".to_string(), "minicpm".to_string()),
            ("quick".to_string(), "lfm3-1.7b".to_string()),
        ]);
        let m = merged_aliases(&c, defaults);
        assert_eq!(m["talk"], "lfm3-1.7b");
        assert_eq!(m["quick"], "lfm3-1.7b");
    }

    #[test]
    fn a_chosen_model_is_saved_privately_and_kept() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let c = load_or_create_at(&p).unwrap();
        choose_at(&p, "talk", "lfm3-1.7b").unwrap();
        let back = load_or_create_at(&p).unwrap();
        assert_eq!(back.key, c.key);
        assert_eq!(back.aliases.unwrap()["talk"], "lfm3-1.7b");
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        choose_at(&p, "quick", "nanbeige-3b").unwrap();
        let back = load_or_create_at(&p).unwrap().aliases.unwrap();
        assert_eq!(
            (back["talk"].as_str(), back["quick"].as_str()),
            ("lfm3-1.7b", "nanbeige-3b")
        );
    }

    #[test]
    fn the_voice_and_its_speaker_are_kept_with_the_roles() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        // a settings file from before voices could be chosen
        std::fs::write(
            &p,
            r#"{"key": "fox-old", "aliases": {"talk": "lfm3-1.7b"}}"#,
        )
        .unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!((c.voice, c.speaker), (None, None));
        choose_voice_at(&p, "pocket-tts-en", Some("alba")).unwrap();
        choose_at(&p, "talk-spoken", "lfm3-1.7b").unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(c.voice.as_deref(), Some("pocket-tts-en"));
        assert_eq!(c.speaker.as_deref(), Some("alba"));
        assert_eq!(c.key, "fox-old");
        assert_eq!(c.aliases.unwrap()["talk-spoken"], "lfm3-1.7b");
        choose_voice_at(&p, "Kokoro-82M-F32", None).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().speaker, None);
    }

    #[test]
    fn a_model_taken_off_the_list_stays_off_until_put_back() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, r#"{"key": "fox-old"}"#).unwrap();
        assert!(load_or_create_at(&p).unwrap().hidden.is_empty());
        list_at(&p, "huge-400b", false).unwrap();
        list_at(&p, "huge-400b", false).unwrap();
        list_at(&p, "lfm3", false).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(c.hidden, vec!["huge-400b", "lfm3"]);
        assert_eq!(c.key, "fox-old");
        list_at(&p, "huge-400b", true).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().hidden, vec!["lfm3"]);
    }

    #[test]
    fn sleep_and_models_at_once_default_and_take_only_the_offered_values() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, r#"{"key": "fox-old"}"#).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!((c.sleep_minutes, c.models_at_once), (10, 2));
        set_engine_at(&p, 0, 3).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(
            (c.sleep_minutes, c.models_at_once, c.key.as_str()),
            (0, 3, "fox-old")
        );
        assert!(set_engine_at(&p, 7, 2).is_err());
        assert!(set_engine_at(&p, 10, 0).is_err());
        assert!(set_engine_at(&p, 10, 4).is_err());
        assert_eq!(load_or_create_at(&p).unwrap().sleep_minutes, 0);
    }

    #[test]
    fn a_broken_file_is_an_error_not_a_new_key() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, "{oops").unwrap();
        assert!(load_or_create_at(&p).unwrap_err().contains("config.json"));
    }

    #[test]
    fn old_configs_load_with_one_approval_switch() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, r#"{"key": "fox-old"}"#).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().approvals, Approvals::Risky);
        // Browse's old switch: Ask for everything is Ask for risky now
        for old in ["everything", "risky"] {
            std::fs::write(
                &p,
                format!(r#"{{"key": "fox-old", "browse_mode": "{old}"}}"#),
            )
            .unwrap();
            assert_eq!(
                load_or_create_at(&p).unwrap().approvals,
                Approvals::Risky,
                "{old}"
            );
        }
        set_approvals_at(&p, Approvals::All).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!((c.approvals, c.key.as_str()), (Approvals::All, "fox-old"));
        // the Workshop's old modes, as job records and projects saved them
        let read = |w: &str| serde_json::from_str::<Approvals>(w).unwrap();
        assert_eq!(read(r#""everything""#), Approvals::Risky);
        assert_eq!(read(r#""free""#), Approvals::All);
        assert_eq!(serde_json::to_string(&Approvals::All).unwrap(), r#""all""#);
        assert_eq!(Approvals::All.label(), "Approve all");
    }

    #[test]
    fn light_is_kept_and_anything_else_matches_the_computer() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(&p, r#"{"key": "fox-old"}"#).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().light, Light::System);
        std::fs::write(&p, r#"{"key": "fox-old", "light": "dusk"}"#).unwrap();
        assert_eq!(load_or_create_at(&p).unwrap().light, Light::System);
        set_light_at(&p, Light::Day).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!((c.light, c.key.as_str()), (Light::Day, "fox-old"));
        for (l, w) in [
            (Light::Night, "night"),
            (Light::Day, "day"),
            (Light::System, "system"),
        ] {
            let text = serde_json::to_string(&l).unwrap();
            assert_eq!(text, format!(r#""{w}""#));
            assert_eq!(serde_json::from_str::<Light>(&text).unwrap(), l);
        }
    }

    #[test]
    fn a_look_is_kept_per_model_and_removed_by_none() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        std::fs::write(
            &p,
            r#"{"key": "fox-old", "aliases": {"talk": "a"}, "hidden": ["h"]}"#,
        )
        .unwrap();
        assert!(load_or_create_at(&p).unwrap().looks.is_empty());
        let look = Look {
            name: Some("Dusty".into()),
            face: Some("barber".into()),
            line: Some("Rides at dawn.".into()),
        };
        set_look_at(&p, "m1", Some(look.clone())).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["looks"]["m1"]["name"], "Dusty");
        assert_eq!(v["key"], "fox-old");
        assert_eq!(load_or_create_at(&p).unwrap().looks["m1"], look);
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(c.aliases.unwrap()["talk"], "a");
        assert_eq!(c.hidden, vec!["h"]);
        set_look_at(&p, "m1", None).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert!(c.looks.is_empty());
        assert_eq!(c.aliases.unwrap()["talk"], "a");
        assert_eq!(c.hidden, vec!["h"]);
    }

    #[test]
    fn a_look_is_cleaned_and_checked() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let look = |n: &str, f: &str, l: &str| Look {
            name: Some(n.into()),
            face: Some(f.into()),
            line: Some(l.into()),
        };
        set_look_at(&p, "m1", Some(look("  Dusty  ", "", ""))).unwrap();
        let c = load_or_create_at(&p).unwrap();
        assert_eq!(
            c.looks["m1"],
            Look {
                name: Some("Dusty".into()),
                ..Look::default()
            }
        );
        set_look_at(&p, "m1", Some(look("   ", "", ""))).unwrap();
        assert!(load_or_create_at(&p).unwrap().looks.is_empty());
        set_look_at(&p, "m2", Some(look("Ok", "", ""))).unwrap();
        let before = std::fs::read(&p).unwrap();
        let bad = [
            (
                look("a\nb", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look("a\tb", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look(&"x".repeat(41), "", ""),
                "A name can be up to 40 characters.",
            ),
            (
                look("", "", &"x".repeat(141)),
                "A character line can be up to 140 characters.",
            ),
            (
                look("a\u{7}b", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look("a\u{202e}b", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look("a\u{2066}b", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look("a\u{2028}b", "", ""),
                "A name cannot hold line breaks or tabs.",
            ),
            (
                look("", "", "a\nb"),
                "A character line cannot hold line breaks or tabs.",
            ),
            (
                look("", "", "a\u{202a}b"),
                "A character line cannot hold line breaks or tabs.",
            ),
            (
                look("", "", "a\u{2029}b"),
                "A character line cannot hold line breaks or tabs.",
            ),
            (look("", "../x", ""), "There is no face called \"../x\"."),
        ];
        for (l, msg) in bad {
            assert_eq!(set_look_at(&p, "m1", Some(l)), Err(msg.to_string()));
            assert_eq!(std::fs::read(&p).unwrap(), before);
        }
        set_look_at(&p, "m3", Some(look(&"é".repeat(40), "", &"x".repeat(140)))).unwrap();
    }

    #[test]
    fn a_look_needs_a_sane_model_id() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let l = || {
            Some(Look {
                name: Some("Ok".into()),
                ..Look::default()
            })
        };
        assert_eq!(
            set_look_at(&p, "", l()),
            Err("A model needs a name to be given a look.".to_string())
        );
        assert_eq!(
            set_look_at(&p, &"x".repeat(513), l()),
            Err("A model name can be up to 512 characters.".to_string())
        );
        set_look_at(&p, &"x".repeat(512), l()).unwrap();
    }
}
