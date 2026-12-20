//! Where the settings and the data live, and the move from the old name:
//! Super Power Horse kept them in `super-power-horse` folders, Wilco in
//! `wilco`. On the first start an old folder is moved (renamed on the same
//! disk, never copied); when both exist the new one is used and nothing is
//! deleted.
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const OLD: &str = "super-power-horse";
pub const NEW: &str = "wilco";

struct Dirs {
    config: PathBuf,
    data: PathBuf,
}

static DIRS: OnceLock<Dirs> = OnceLock::new();

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}
fn config_base() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| home().join(".config"))
}
fn data_base() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// The settings folder: `<config dir>/wilco`, or the old one when it could not be moved.
pub fn config_dir() -> PathBuf {
    DIRS.get()
        .map_or_else(|| config_base().join(NEW), |d| d.config.clone())
}

/// The data folder: `<data dir>/wilco`, or the old one when it could not be moved.
pub fn data_dir() -> PathBuf {
    DIRS.get()
        .map_or_else(|| data_base().join(NEW), |d| d.data.clone())
}

/// Settles the folders once, before anything reads the settings or the data,
/// and returns what happened, for the log. `app_running`: an app (of either
/// name) is running, so nothing is moved from under it.
pub fn start(app_running: bool) -> Vec<String> {
    let mut notes = vec![];
    let mut pick = |base: PathBuf| {
        let (old, new) = (base.join(OLD), base.join(NEW));
        if app_running {
            // the folder in use stays where it is until the app quits
            return if !new.exists() && old.exists() {
                old
            } else {
                new
            };
        }
        let (dir, note) = settle(&old, &new, |a, b| std::fs::rename(a, b));
        notes.extend(note);
        dir
    };
    let config = pick(config_base());
    let (old_data, data) = (data_base().join(OLD), pick(data_base()));
    if data != old_data && !old_data.exists() {
        match rewrite_paths(&config.join("config.json"), &old_data, &data) {
            Ok(true) => notes.push(format!(
                "Settings that pointed into {} now point into {}",
                old_data.display(),
                data.display()
            )),
            Ok(false) => {}
            Err(e) => notes.push(format!("Could not update the settings' folders: {e}")),
        }
    }
    let _ = DIRS.set(Dirs { config, data });
    notes
}

/// The folder to use: `new`, after moving `old` there when only `old` exists.
/// A move that fails (another disk: EXDEV) leaves `old` in use, and says so.
pub fn settle(
    old: &Path,
    new: &Path,
    rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> (PathBuf, Option<String>) {
    // both: the new one wins, the old one is left as it is; neither: the new one
    if new.symlink_metadata().is_ok() || old.symlink_metadata().is_err() {
        return (new.to_path_buf(), None);
    }
    if let Some(parent) = new.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match rename(old, new) {
        Ok(()) => (
            new.to_path_buf(),
            Some(format!("Moved {} to {}", old.display(), new.display())),
        ),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => (
            old.to_path_buf(),
            Some(format!(
                "{} is on another disk than {}, so it was not moved (it is never copied); still using {}",
                old.display(),
                new.parent().unwrap_or(new).display(),
                old.display()
            )),
        ),
        Err(e) => (
            old.to_path_buf(),
            Some(format!(
                "Could not move {} to {} ({e}); still using {}",
                old.display(),
                new.display(),
                old.display()
            )),
        ),
    }
}

/// Points every setting inside `old` into `new` instead. Written to a
/// private temporary file and renamed over, so the key is never lost.
/// Returns whether anything changed.
pub fn rewrite_paths(file: &Path, old: &Path, new: &Path) -> std::io::Result<bool> {
    let text = match std::fs::read_to_string(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r?,
    };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(false); // a damaged file is reported by the settings, never replaced here
    };
    fn walk(v: &mut serde_json::Value, old: &Path, new: &Path) -> bool {
        match v {
            serde_json::Value::String(s) => match Path::new(s.as_str()).strip_prefix(old) {
                Ok(rest) => {
                    let moved = match rest.as_os_str().is_empty() {
                        true => new.to_path_buf(),
                        false => new.join(rest),
                    };
                    *s = moved.to_string_lossy().into_owned();
                    true
                }
                Err(_) => false,
            },
            serde_json::Value::Array(a) => a.iter_mut().fold(false, |c, x| walk(x, old, new) | c),
            serde_json::Value::Object(o) => {
                o.values_mut().fold(false, |c, x| walk(x, old, new) | c)
            }
            _ => false,
        }
    }
    if !walk(&mut v, old, new) {
        return Ok(false);
    }
    let tmp = file.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(serde_json::to_string_pretty(&v).unwrap().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, file)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join(OLD), t.path().join(NEW));
        (t, old, new)
    }

    #[test]
    fn only_the_old_folder_is_moved_to_the_new_name() {
        let (_t, old, new) = layout();
        std::fs::create_dir_all(old.join("sheets/a")).unwrap();
        std::fs::write(old.join("sheets/a/sheet.json"), "{}").unwrap();
        let (dir, note) = settle(&old, &new, |a, b| std::fs::rename(a, b));
        assert_eq!(dir, new);
        assert!(note.unwrap().starts_with("Moved "));
        assert!(!old.exists(), "moved, not copied");
        assert_eq!(
            std::fs::read_to_string(new.join("sheets/a/sheet.json")).unwrap(),
            "{}"
        );
    }

    #[test]
    fn when_both_exist_the_new_one_wins_and_nothing_is_deleted() {
        let (_t, old, new) = layout();
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("config.json"), "old").unwrap();
        std::fs::write(new.join("config.json"), "new").unwrap();
        let (dir, note) = settle(&old, &new, |_, _| panic!("nothing is moved"));
        assert_eq!((dir, note), (new.clone(), None));
        assert_eq!(
            std::fs::read_to_string(old.join("config.json")).unwrap(),
            "old"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("config.json")).unwrap(),
            "new"
        );
    }

    #[test]
    fn another_disk_leaves_the_old_folder_in_use_and_says_so() {
        let (_t, old, new) = layout();
        std::fs::create_dir_all(&old).unwrap();
        let (dir, note) = settle(&old, &new, |_, _| {
            Err(std::io::Error::from_raw_os_error(libc::EXDEV))
        });
        assert_eq!(dir, old);
        assert!(note.unwrap().contains("another disk"));
        assert!(old.exists() && !new.exists(), "never copied");
    }

    #[test]
    fn neither_folder_means_the_new_one() {
        let (_t, old, new) = layout();
        assert_eq!(
            settle(&old, &new, |_, _| panic!("nothing is moved")),
            (new, None)
        );
    }

    #[cfg(unix)]
    #[test]
    fn settings_pointing_into_the_old_data_folder_follow_it() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("config.json");
        std::fs::write(
            &file,
            r#"{"key": "horse-kept", "models_dir": "/h/.local/share/super-power-horse/models",
                "preset": "/h/.config/llama/models.ini", "hidden": ["/h/.local/share/super-power-horse"],
                "other": "/h/.local/share/super-power-horse-not-it"}"#,
        )
        .unwrap();
        let (old, new) = (
            Path::new("/h/.local/share/super-power-horse"),
            Path::new("/h/.local/share/wilco"),
        );
        assert!(rewrite_paths(&file, old, new).unwrap());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(v["key"], "horse-kept", "the key is kept as it is");
        assert_eq!(v["models_dir"], "/h/.local/share/wilco/models");
        assert_eq!(v["preset"], "/h/.config/llama/models.ini");
        assert_eq!(v["hidden"][0], "/h/.local/share/wilco");
        assert_eq!(v["other"], "/h/.local/share/super-power-horse-not-it");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // nothing more to change: the file is left alone
        assert!(!rewrite_paths(&file, old, new).unwrap());
    }
}
