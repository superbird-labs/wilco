//! The Library's own commands: the person's looks, and models from a link or
//! from this computer. Anything the panel sends back is checked again here.
use crate::app::Shared;
use crate::shelf::{check_known, fetch_then_restart, Fetch};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use wilco_core::{config, hub, link};

/// Free space kept after a download.
const MARGIN: u64 = 1 << 30;

/// A file that is too big for this computer, or has no room on the disk, is refused.
pub(crate) fn room_for(size: u64, fit: hub::Fit, free: u64) -> Result<(), String> {
    if fit == hub::Fit::TooBig {
        return Err("That file is too big for this computer.".into());
    }
    if size.checked_add(MARGIN).is_none_or(|need| free < need) {
        return Err("There is not enough free space in the models folder for this file.".into());
    }
    Ok(())
}

/// Bytes a hub pick still has to fetch: what is not already on disk, counting a part left by a stopped try.
pub(crate) fn remaining(models_dir: &Path, pick: &hub::Pick) -> u64 {
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let dir = models_dir.join(name(&pick.repo));
    let len = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
    pick.files
        .iter()
        .map(|f| {
            let dest = dir.join(name(&f.path));
            if len(dest.clone()) == f.size {
                return 0;
            }
            let mut part = dest.into_os_string();
            part.push(".part");
            f.size - len(part.into()).min(f.size)
        })
        .sum()
}

/// A local file: too big is refused whether it is copied or linked; only a copy needs the room.
fn local_room(size: u64, fit: hub::Fit, free: u64, symlink: bool) -> Result<(), String> {
    room_for(size, fit, if symlink { u64::MAX } else { free })
}

/// A new look needs a model that is here; clearing one never does.
fn look_allowed(ids: &[String], id: &str, look: &Option<config::Look>) -> Result<(), String> {
    if look.is_some() {
        check_known(ids, id)
    } else {
        Ok(())
    }
}

/// Free bytes where `dir` is (or would be made): the nearest folder that exists.
pub(crate) fn free_space(dir: &Path) -> u64 {
    let Some(at) = dir.ancestors().find(|p| p.is_dir()) else {
        return 0;
    };
    wilco_core::platform::fs::free_space(at).unwrap_or(0)
}

#[tauri::command]
pub fn looks() -> Result<BTreeMap<String, config::Look>, String> {
    Ok(config::load_or_create()?.looks)
}

/// Keeps the person's name, face and line for a model; `None` goes back to the original.
#[tauri::command]
pub fn set_look(
    id: String,
    look: Option<config::Look>,
    state: State<'_, Shared>,
) -> Result<(), String> {
    look_allowed(&state.shelf.routes().read().unwrap().ids, &id, &look)?;
    config::set_look(&id, look)
}

/// What a link is, before anything is fetched.
#[tauri::command]
pub async fn probe_link(url: String, state: State<'_, Shared>) -> Result<link::LinkFile, String> {
    let (vram, ram, _) = state.shelf.room_now();
    link::probe(&url, vram, ram)
}

/// Fetches a link's file. The link is probed again here, never taken from the panel.
#[tauri::command]
pub fn download_link(
    url: String,
    size: u64,
    on: Channel<Fetch>,
    app: AppHandle,
) -> Result<(), String> {
    let name = link::check(&url)?;
    fetch_then_restart(
        app,
        on,
        format!("Downloading {name}"),
        true,
        move |vram, ram, dir, progress, stop| {
            let file = link::probe(&url, vram, ram)?;
            if file.size != size {
                return Err("The file changed since you looked. Look again.".into());
            }
            room_for(file.size, file.fit, free_space(dir))?;
            link::download(&file, dir, progress, stop).map(|_| ())
        },
    )
}

/// The file chooser for a model on this computer. None when closed.
#[tauri::command]
pub async fn pick_model_file(
    app: AppHandle,
    state: State<'_, Shared>,
) -> Result<Option<link::LocalFile>, String> {
    #[cfg(not(target_os = "linux"))]
    let picked: Option<std::path::PathBuf> = {
        use tauri_plugin_dialog::DialogExt;
        app.dialog()
            .file()
            .set_title("Add a model from this computer")
            .add_filter("Models (*.gguf)", &["gguf"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
    };
    #[cfg(target_os = "linux")]
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(target_os = "linux")]
    app.run_on_main_thread(move || {
        use gtk::prelude::*;
        let d = gtk::FileChooserDialog::with_buttons(
            Some("Add a model from this computer"),
            None::<&gtk::Window>,
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Choose", gtk::ResponseType::Accept),
            ],
        );
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Models (*.gguf)"));
        filter.add_pattern("*.gguf");
        d.add_filter(filter);
        let picked = (d.run() == gtk::ResponseType::Accept)
            .then(|| d.filename())
            .flatten();
        d.close();
        let _ = tx.send(picked);
    })
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let picked = rx.recv().map_err(|e| e.to_string())?;
    let Some(path) = picked else {
        return Ok(None);
    };
    let (vram, ram, _) = state.shelf.room_now();
    link::local_file(&path, vram, ram).map(Some)
}

/// Adds a file from this computer: a copy, or with `symlink` a link to where it is.
/// It is checked again here and never moved.
#[tauri::command]
pub fn add_file(
    path: String,
    symlink: bool,
    on: Channel<Fetch>,
    app: AppHandle,
) -> Result<(), String> {
    let src = PathBuf::from(path);
    let file = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let name = format!("{} {file}", if symlink { "Adding" } else { "Copying" });
    fetch_then_restart(
        app,
        on,
        name,
        true,
        move |vram, ram, dir, progress, stop| {
            let f = link::local_file(&src, vram, ram)?;
            local_room(f.size, f.fit, free_space(dir), symlink)?;
            link::add_file(&src, dir, symlink, progress, stop).map(|_| ())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wilco_core::hub::Fit;

    #[test]
    fn a_file_must_fit_and_have_room_on_disk() {
        let gib = 1u64 << 30;
        assert_eq!(room_for(2 * gib, Fit::Fast, 10 * gib), Ok(()));
        assert_eq!(room_for(2 * gib, Fit::Slower, 10 * gib), Ok(()));
        assert_eq!(
            room_for(2 * gib, Fit::TooBig, 10 * gib),
            Err("That file is too big for this computer.".to_string())
        );
        assert_eq!(
            room_for(2 * gib, Fit::Fast, 2 * gib),
            Err("There is not enough free space in the models folder for this file.".to_string())
        );
        assert_eq!(room_for(2 * gib, Fit::Fast, 3 * gib), Ok(()));
        assert!(room_for(u64::MAX, Fit::Fast, u64::MAX).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_local_file_that_is_too_big_is_refused_copied_or_linked() {
        let gib = 1u64 << 30;
        for symlink in [false, true] {
            assert_eq!(
                local_room(2 * gib, Fit::TooBig, 100 * gib, symlink),
                Err("That file is too big for this computer.".to_string())
            );
        }
        // a link takes no space, a copy does
        assert_eq!(local_room(2 * gib, Fit::Fast, 0, true), Ok(()));
        assert!(local_room(2 * gib, Fit::Fast, 0, false).is_err());
    }

    #[test]
    fn only_a_new_look_needs_a_model_that_is_here() {
        let ids = vec!["here".to_string()];
        let some = Some(config::Look::default());
        assert!(look_allowed(&ids, "gone", &some).is_err());
        assert!(look_allowed(&ids, "here", &some).is_ok());
        assert!(look_allowed(&ids, "gone", &None).is_ok());
    }

    #[test]
    fn only_the_bytes_still_to_fetch_need_room() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("m");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.gguf.part"), vec![0u8; 300]).unwrap();
        std::fs::write(dir.join("b.gguf"), vec![0u8; 200]).unwrap();
        let f = |p: &str, size| hub::HubFile {
            path: p.into(),
            size,
            sha256: String::new(),
        };
        let pick = hub::Pick {
            repo: "o/m".into(),
            quant: "Q4".into(),
            files: vec![f("sub/a.gguf", 1000), f("b.gguf", 200), f("c.gguf", 50)],
            size: 1250,
            fit: hub::Fit::Fast,
        };
        assert_eq!(remaining(d.path(), &pick), 700 + 50);
        assert_eq!(remaining(&d.path().join("none"), &pick), 1250);
    }

    #[test]
    fn free_space_is_read_for_a_folder_not_yet_made() {
        let d = tempfile::tempdir().unwrap();
        assert!(free_space(&d.path().join("not/yet")) > 0);
    }
}
