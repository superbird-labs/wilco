//! The Settings page's commands: starting with the computer, the shortcuts,
//! how models sleep and how many are awake, where pictures go, what is kept,
//! and Quit. Desktop files change only here, when the person asks.
use crate::app::{Msg, Shared};
#[cfg(target_os = "linux")]
use crate::desktop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use wilco_core::{config, sheets};

/// Everything the Settings page shows, read fresh.
#[tauri::command]
pub fn settings() -> Result<serde_json::Value, String> {
    let cfg = config::load_or_create()?;
    #[cfg(target_os = "linux")]
    let root = desktop::config_root();
    // starting with the computer and the shortcuts are Omarchy's files; elsewhere not yet
    #[cfg(target_os = "linux")]
    let (autostart, ask, talk) = (
        desktop::autostart(&root),
        desktop::shortcut(&root, "ask"),
        desktop::shortcut(&root, "talk"),
    );
    // off Linux the shortcuts are Wilco's own; starting with the computer is not here yet
    #[cfg(not(target_os = "linux"))]
    let (autostart, (ask, talk)) = (None::<bool>, crate::panel::keys());
    let start_line = wilco_core::platform::can().start_with_computer;
    #[cfg(target_os = "linux")]
    let hypr = desktop::on_hyprland();
    #[cfg(not(target_os = "linux"))]
    let hypr = false;
    let shortcuts = wilco_core::platform::shortcuts(wilco_core::platform::Target::HERE, hypr);
    let sessions = sheets::list(&sheets::root()).len();
    let (_, sessions_bytes) = count(&sheets::root(), false);
    let pics = crate::pictures::pictures_dir();
    let (pictures, pictures_bytes) = count(&pics, true);
    let old = crate::pictures::old_pictures_dir();
    Ok(serde_json::json!({
        "autostart": autostart,
        "start_line": start_line,
        "shortcuts": shortcuts,
        "ask": ask,
        "talk": talk,
        "sleep_minutes": cfg.sleep_minutes,
        "models_at_once": cfg.models_at_once,
        "approvals": cfg.approvals,
        "light": cfg.light,
        "pictures_dir": pics,
        // the old name's folder, offered only while something is in it
        "old_pictures": (count(&old, true).0 > 0).then_some(old),
        "sessions": sessions,
        "sessions_bytes": sessions_bytes,
        "pictures": pictures,
        "pictures_bytes": pictures_bytes,
        "sessions_dir": sheets::root(),
        "config_file": config::config_path(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

/// Files (only pictures when `pictures`) under `dir` and their bytes, all the way down.
fn count(dir: &Path, pictures: bool) -> (u64, u64) {
    let (mut n, mut bytes) = (0, 0);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if meta.is_dir() {
            let (a, b) = count(&e.path(), pictures);
            (n, bytes) = (n + a, bytes + b);
        } else if !pictures || is_picture(&e.path()) {
            (n, bytes) = (n + 1, bytes + meta.len());
        }
    }
    (n, bytes)
}

fn is_picture(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_ascii_lowercase().as_str()))
}

/// The one approval switch as it is now, for the chips on the trail.
#[tauri::command]
pub fn approvals(state: tauri::State<Shared>) -> config::Approvals {
    *state.approvals().lock().unwrap()
}

/// The one approval switch, from now on: the running job sees it at its next step.
#[tauri::command]
pub fn set_approvals(
    approvals: config::Approvals,
    state: tauri::State<Shared>,
) -> Result<(), String> {
    config::set_approvals(approvals)?;
    *state.approvals().lock().unwrap() = approvals;
    crate::workshop::switched(&state);
    Ok(())
}

/// The page's light as it is now, for the panel opening.
#[tauri::command]
pub fn light() -> Result<config::Light, String> {
    Ok(config::load_or_create()?.light)
}

/// The page's light from now on: the windows' own theme and every open page follow at once.
#[tauri::command]
pub fn set_light(light: config::Light, app: AppHandle) -> Result<(), String> {
    config::set_light(light)?;
    app.set_theme(theme(light));
    let _ = tauri::Emitter::emit(&app, "light", light);
    Ok(())
}

/// The windows' own theme for a light; None follows the computer.
pub(crate) fn theme(light: config::Light) -> Option<tauri::Theme> {
    match light {
        config::Light::Night => Some(tauri::Theme::Dark),
        config::Light::Day => Some(tauri::Theme::Light),
        config::Light::System => None,
    }
}

#[cfg(target_os = "linux")]
#[tauri::command]
pub fn set_autostart(on: bool) -> Result<(), String> {
    desktop::set_autostart(
        &desktop::config_root(),
        on,
        &desktop::lua_command(""),
        desktop::hypr_check,
    )
}

#[cfg(target_os = "linux")]
/// `which` is ask or talk; no keys takes the shortcut away.
#[tauri::command]
pub fn set_shortcut(which: String, keys: Option<String>) -> Result<(), String> {
    desktop::shortcuts_allowed(desktop::on_hyprland())?;
    desktop::set_shortcut(
        &desktop::config_root(),
        &which,
        keys.as_deref(),
        desktop::lua_command,
        desktop::hypr_check,
    )
}

/// `which` is ask or talk; no keys takes the shortcut away. Saved, then bound at once.
#[cfg(not(target_os = "linux"))]
#[tauri::command]
pub fn set_shortcut(app: AppHandle, which: String, keys: Option<String>) -> Result<(), String> {
    if let Some(k) = keys.as_deref() {
        k.parse::<tauri_plugin_global_shortcut::Shortcut>()
            .map_err(|_| format!("{k} is not a shortcut Wilco can use. Try other keys."))?;
    }
    let (old_ask, old_talk) = crate::panel::keys();
    let (mut ask, mut talk) = (old_ask.clone(), old_talk.clone());
    match which.as_str() {
        "ask" => ask = keys,
        "talk" => talk = keys,
        _ => return Err(format!("There is no {which} shortcut.")),
    }
    // bound first, saved only if it took: a failed change leaves the old shortcuts working
    let back = |e: String| {
        let _ = crate::panel::bind(&app, old_ask.as_deref(), old_talk.as_deref());
        e
    };
    crate::panel::bind(&app, ask.as_deref(), talk.as_deref()).map_err(back)?;
    config::set_shortcuts(config::Shortcuts { ask, talk }).map_err(back)
}

static WAITING: AtomicBool = AtomicBool::new(false);

/// Saves how soon models sleep and how many are awake; the engine starts
/// again with them once nothing is under way.
#[tauri::command]
pub fn set_engine(sleep_minutes: u32, models_at_once: u8, app: AppHandle) -> Result<(), String> {
    config::set_engine(sleep_minutes, models_at_once)?;
    if WAITING.swap(true, Ordering::SeqCst) {
        return Ok(()); // one restart is already waiting, and reads the settings when it comes
    }
    std::thread::spawn(move || {
        loop {
            let st = app.state::<Shared>();
            let idle = crate::shelf::not_now(
                st.answering.lock().unwrap().is_some(),
                st.busy.load(Ordering::SeqCst),
                st.recorder.lock().unwrap().is_some(),
            )
            .is_none()
                && st.speaking.lock().unwrap().is_none();
            if idle {
                if let Some(tx) = st.engine.lock().unwrap().as_ref() {
                    let _ = tx.send(Msg::Restart("Using the new memory settings".into()));
                }
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        WAITING.store(false, Ordering::SeqCst);
    });
    Ok(())
}

/// The folder chooser; the folder picked is where pictures go from now on. None when closed.
#[tauri::command]
pub async fn pick_pictures_folder(app: AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "linux")]
    let (tx, rx) = std::sync::mpsc::channel();
    let start = crate::pictures::pictures_dir();
    #[cfg(not(target_os = "linux"))]
    let picked: Option<PathBuf> = {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .set_title("Where pictures go")
            .set_directory(start.parent().unwrap_or(&start))
            .blocking_pick_folder()
            .and_then(|f| f.into_path().ok())
    };
    #[cfg(target_os = "linux")]
    app.run_on_main_thread(move || {
        use gtk::prelude::*;
        let d = gtk::FileChooserDialog::with_buttons(
            Some("Where pictures go"),
            None::<&gtk::Window>,
            gtk::FileChooserAction::SelectFolder,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Use this folder", gtk::ResponseType::Accept),
            ],
        );
        let _ = d.set_current_folder(start.parent().unwrap_or(&start));
        let picked = (d.run() == gtk::ResponseType::Accept)
            .then(|| d.filename())
            .flatten();
        d.close();
        let _ = tx.send(picked);
    })
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let picked = rx.recv().map_err(|e| e.to_string())?;
    let Some(dir) = picked else {
        return Ok(None);
    };
    config::use_pictures_dir(&dir)?;
    Ok(Some(dir.to_string_lossy().into_owned()))
}

/// Moves the pictures from the old name's folder into today's; a name already
/// there is left where it was.
#[tauri::command]
pub fn move_old_pictures() -> Result<serde_json::Value, String> {
    let (moved, left) = move_pictures(
        &crate::pictures::old_pictures_dir(),
        &crate::pictures::pictures_dir(),
    )?;
    Ok(serde_json::json!({ "moved": moved, "left": left }))
}

pub(crate) fn move_pictures(from: &Path, to: &Path) -> Result<(u32, u32), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("Could not make {}: {e}", to.display()))?;
    let (mut moved, mut left) = (0, 0);
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let p = e.path();
        if !p.is_file() || !is_picture(&p) {
            continue;
        }
        let dest: PathBuf = to.join(e.file_name());
        // never over a picture already there
        if dest.exists() {
            left += 1;
            continue;
        }
        let gone = std::fs::rename(&p, &dest)
            .or_else(|_| copy_then_remove(&p, &dest, |f, t| std::fs::copy(f, t)));
        match gone {
            Ok(()) => moved += 1,
            Err(_) => left += 1,
        }
    }
    Ok((moved, left))
}

/// Another disk: copy, then remove the old one only once the copy is whole. A copy
/// that fails, or an old one that cannot be removed, takes the new copy away again:
/// the picture is then only where it was. `to` did not exist before.
fn copy_then_remove(
    from: &Path,
    to: &Path,
    copy: impl Fn(&Path, &Path) -> std::io::Result<u64>,
) -> std::io::Result<()> {
    let done = copy(from, to).and_then(|_| std::fs::remove_file(from));
    if done.is_err() {
        let _ = std::fs::remove_file(to);
    }
    done
}

/// Deletes every session; the pictures in the pictures folder stay.
#[tauri::command]
pub fn clear_sessions(app: AppHandle) -> Result<(), String> {
    let root = sheets::root();
    for s in sheets::list(&root) {
        crate::sheets::delete_sheet(s.id, app.clone())?;
    }
    Ok(())
}

/// Gives back the memory every model holds, but the one writing an answer.
pub(crate) fn unload_all(app: &AppHandle) {
    let st = app.state::<Shared>();
    let answering = st
        .answering
        .lock()
        .unwrap()
        .as_ref()
        .map(|(_, m)| m.clone());
    let (port, key) = st.shelf.engine();
    for m in wilco_core::live::list(port, &key).unwrap_or_default() {
        if m.state != wilco_core::live::State::Unloaded && answering.as_deref() != Some(&m.id) {
            let _ = wilco_core::live::unload(port, &key, &m.id);
        }
    }
}

#[tauri::command]
pub async fn unload_everything(app: AppHandle) {
    unload_all(&app)
}

/// Opens one of About's links in the browser; only these.
#[tauri::command]
pub fn open_link(which: String) -> Result<(), String> {
    let url = match which.as_str() {
        "source" => "https://github.com/superbird-labs/wilco",
        "issues" => "https://github.com/superbird-labs/wilco/issues",
        _ => return Err(format!("There is no link called {which}.")),
    };
    wilco_core::platform::fs::open_path(Path::new(url))
        .map_err(|e| format!("Could not open the link: {e}"))
}

/// Quit Wilco: the same as the menu's Quit.
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || crate::app::quit(&a));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_pictures_move_but_never_over_one_already_there() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("Super Power Horse"), d.path().join("Wilco"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("fox.png"), "old fox").unwrap();
        std::fs::write(from.join("same.png"), "old same").unwrap();
        std::fs::write(from.join("notes.txt"), "not a picture").unwrap();
        std::fs::write(to.join("same.png"), "new same").unwrap();
        assert_eq!(move_pictures(&from, &to).unwrap(), (1, 1));
        assert_eq!(
            std::fs::read_to_string(to.join("fox.png")).unwrap(),
            "old fox"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("same.png")).unwrap(),
            "new same"
        );
        assert!(from.join("same.png").exists() && from.join("notes.txt").exists());
        assert!(!from.join("fox.png").exists());
        // no old folder: nothing moved, no error
        assert_eq!(move_pictures(&d.path().join("none"), &to).unwrap(), (0, 0));
    }

    #[test]
    fn a_copy_to_another_disk_that_fails_leaves_no_half_picture_and_keeps_the_old_one() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("a.png"), d.path().join("b.png"));
        std::fs::write(&from, "the whole picture").unwrap();
        let half = |_: &Path, t: &Path| {
            std::fs::write(t, "the wh")?;
            Err(std::io::Error::other("disk full"))
        };
        assert!(copy_then_remove(&from, &to, half).is_err());
        assert!(!to.exists(), "no half picture left");
        assert_eq!(std::fs::read_to_string(&from).unwrap(), "the whole picture");
        copy_then_remove(&from, &to, |f, t| std::fs::copy(f, t)).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "the whole picture");
    }

    #[test]
    fn counting_finds_pictures_all_the_way_down() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a")).unwrap();
        std::fs::write(d.path().join("a/x.PNG"), "12345").unwrap();
        std::fs::write(d.path().join("y.txt"), "123").unwrap();
        assert_eq!(count(d.path(), true), (1, 5));
        assert_eq!(count(d.path(), false), (2, 8));
    }
}
