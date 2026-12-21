//! Start with the computer and the shortcuts, in the person's Omarchy config
//! (`hypr/autostart.lua`, `hypr/bindings.lua` under the config root). Only
//! Wilco's own line changes; the file is backed up first (`<file>.bak.<time>`),
//! the change is checked, and put back when the check fails.
//! Never `/usr/share/omarchy`: those are Omarchy's own.
use std::path::{Path, PathBuf};
use wilco_core::platform::process::HeldStart;

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_root() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(Into::into)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        })
}

fn autostart_file(root: &Path) -> PathBuf {
    root.join("hypr/autostart.lua")
}
fn bindings_file(root: &Path) -> PathBuf {
    root.join("hypr/bindings.lua")
}

/// Wilco's autostart line, written or not by us: a `launch_on_start` of wilco itself
/// (`"wilco"`, or a path ending in `/wilco`), not commented out. `wilco-notes` is not ours.
fn is_our_start(line: &str) -> bool {
    let t = line.trim();
    !t.starts_with("--")
        && t.starts_with("o.launch_on_start(")
        && (t.ends_with("/wilco\")") || t.ends_with("(\"wilco\")"))
}

/// The command that starts wilco with `args`, as Lua: the copy in ~/.local/bin
/// when that is the one running, else whichever `wilco` is on the path.
pub fn lua_command(args: &str) -> String {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let local = std::env::current_exe()
        .is_ok_and(|e| e.starts_with(home.join(".local/bin")) && !home.as_os_str().is_empty());
    let tail = if args.is_empty() {
        String::new()
    } else {
        format!(" {args}")
    };
    if local {
        format!("os.getenv(\"HOME\") .. \"/.local/bin/wilco{tail}\"")
    } else {
        format!("\"wilco{tail}\"")
    }
}

/// A Hyprland session (Omarchy's): the only one whose config Wilco edits.
pub fn on_hyprland() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

/// Wilco's autostart entry for every other desktop: the freedesktop one.
fn xdg_autostart_file(root: &Path) -> PathBuf {
    root.join("autostart/wilco.desktop")
}

fn xdg_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Wilco\nExec={exec} --background\nX-GNOME-Autostart-enabled=true\n"
    )
}

/// What the login session should run: the AppImage file when this is one (`appimage`, its
/// `$APPIMAGE`: the running binary sits in a temporary mount that is gone after exit), else
/// `wilco` when the session will find it on its path, else where this copy runs from
/// (`~/.local/bin`), quoted for a `.desktop` file when it has spaces.
fn xdg_exec_for(on_path: bool, exe: &Path, appimage: Option<&str>) -> String {
    let p = match appimage.filter(|a| !a.is_empty()) {
        Some(a) => a.to_string(),
        None if on_path => return "wilco".into(),
        None => exe.display().to_string(),
    };
    if p.contains(' ') {
        format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        p
    }
}

fn xdg_exec() -> String {
    match std::env::current_exe() {
        // a bare `wilco` only for the packaged copy: a login session's path may lack ~/.local/bin
        Ok(exe) => xdg_exec_for(
            exe == Path::new("/usr/bin/wilco"),
            &exe,
            std::env::var("APPIMAGE").ok().as_deref(),
        ),
        Err(_) => "wilco".into(),
    }
}

/// Whether an autostart `.desktop` file starts its program: not `Hidden=true`, not disabled.
fn xdg_enabled(text: &str) -> bool {
    !text.lines().any(|l| {
        let l = l.trim().replace(' ', "");
        l.eq_ignore_ascii_case("Hidden=true")
            || l.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

/// Whether Wilco starts with the computer.
pub fn autostart(root: &Path) -> bool {
    autostart_in(root, on_hyprland())
}

/// [`autostart`] for a Hyprland session (`hypr`, the Lua file) or any other (the desktop file).
pub fn autostart_in(root: &Path, hypr: bool) -> bool {
    if hypr {
        return std::fs::read_to_string(autostart_file(root))
            .is_ok_and(|t| t.lines().any(is_our_start));
    }
    std::fs::read_to_string(xdg_autostart_file(root)).is_ok_and(|t| xdg_enabled(&t))
}

/// Turns starting with the computer on or off; doing it twice changes nothing.
pub fn set_autostart(
    root: &Path,
    on: bool,
    command: &str,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    set_autostart_in(root, on_hyprland(), on, command, check)
}

/// [`set_autostart`] for a Hyprland session (`hypr`: Lua with `command`, checked) or any other
/// (a desktop file under `<root>/autostart`, nothing to check).
pub fn set_autostart_in(
    root: &Path,
    hypr: bool,
    on: bool,
    command: &str,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    if !hypr {
        return set_xdg_autostart(root, on, &xdg_exec());
    }
    let file = autostart_file(root);
    let old = read(&file)?;
    let text = old.clone().unwrap_or_default();
    let has = text.lines().any(is_our_start);
    if has == on {
        return Ok(());
    }
    let new = if on {
        let mut t = text;
        if !t.is_empty() && !t.ends_with('\n') {
            t.push('\n');
        }
        t + &format!("o.launch_on_start({command})\n")
    } else {
        keep_lines(&text, |l| !is_our_start(l))
    };
    edit(&file, old, &new, check)
}

fn set_xdg_autostart(root: &Path, on: bool, exec: &str) -> Result<(), String> {
    let file = xdg_autostart_file(root);
    let say = |e: std::io::Error| format!("Could not change {}: {e}", file.display());
    if autostart_in(root, false) == on {
        return Ok(());
    }
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(say(e)),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(file.parent().unwrap_or(root)).map_err(say)?;
    write(&file, &xdg_entry(exec)).map_err(say)
}

/// Shortcuts are set only in Hyprland's config; elsewhere this is the line to show instead.
pub fn shortcuts_allowed(hypr: bool) -> Result<(), String> {
    if hypr {
        Ok(())
    } else {
        Err("Set a shortcut to run wilco toggle in your desktop's keyboard settings.".into())
    }
}

/// The two shortcuts: what each is for, its mark at the end of Wilco's line, and the command.
const SHORTCUTS: [(&str, &str, &str); 2] = [
    ("ask", "Ask Wilco", "toggle"),
    ("talk", "Talk to Wilco out loud", "talk"),
];

fn tag(which: &str) -> String {
    format!("-- wilco:{which}")
}

fn our_binding<'a>(text: &'a str, which: &str) -> Option<&'a str> {
    let tag = tag(which);
    text.lines().find(|l| l.trim_end().ends_with(&tag))
}

/// The keys of a shortcut ("SUPER + A"), when one is set.
pub fn shortcut(root: &Path, which: &str) -> Option<String> {
    let text = std::fs::read_to_string(bindings_file(root)).ok()?;
    let line = our_binding(&text, which)?;
    Some(line.split('"').nth(1)?.to_string())
}

/// Keys as Hyprland writes them, checked: at least one of Super, Ctrl or Alt,
/// then one key. They go into a Lua file, so nothing else gets through.
pub fn keys(raw: &str) -> Result<String, String> {
    const MODS: [&str; 4] = ["SUPER", "CTRL", "ALT", "SHIFT"];
    let parts: Vec<String> = raw.split('+').map(|p| p.trim().to_uppercase()).collect();
    let (key, mods) = parts
        .split_last()
        .ok_or("Press the keys for the shortcut.")?;
    let named = [
        "SPACE", "RETURN", "TAB", "SLASH", "PERIOD", "COMMA", "MINUS", "EQUAL",
    ];
    let key_ok = (key.len() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric()))
        || named.contains(&key.as_str())
        || key
            .strip_prefix('F')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=12).contains(&n));
    if !key_ok || mods.iter().any(|m| !MODS.contains(&m.as_str())) {
        return Err(format!("{raw} cannot be a shortcut."));
    }
    if !mods.iter().any(|m| m != "SHIFT") {
        return Err("Hold Super, Ctrl or Alt with the key.".into());
    }
    let mut out: Vec<&str> = MODS
        .iter()
        .copied()
        .filter(|m| mods.iter().any(|x| x == m))
        .collect();
    out.push(key);
    Ok(out.join(" + "))
}

/// Sets a shortcut (`ask` or `talk`) to `keys`, or takes it away with `None`.
/// It replaces Omarchy's own use of those keys while it is set.
pub fn set_shortcut(
    root: &Path,
    which: &str,
    raw: Option<&str>,
    command: impl Fn(&str) -> String,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let (_, what, args) = SHORTCUTS
        .iter()
        .find(|s| s.0 == which)
        .ok_or_else(|| format!("There is no shortcut called {which}."))?;
    let keys = raw.map(keys).transpose()?;
    let file = bindings_file(root);
    let old = read(&file)?;
    let text = old.clone().unwrap_or_default();
    if let Some(k) = &keys {
        for (other, other_what, _) in SHORTCUTS.iter().filter(|s| s.0 != which) {
            if our_binding(&text, other).and_then(|l| l.split('"').nth(1)) == Some(k) {
                return Err(format!(
                    "{k} is already the shortcut to {}.",
                    other_what.to_lowercase()
                ));
            }
        }
    }
    let line = keys.as_ref().map(|k| {
        format!(
            "o.rebind(\"{k}\", \"{what}\", {}) {}",
            command(args),
            tag(which)
        )
    });
    let tag = tag(which);
    let mut new = keep_lines(&text, |l| !l.trim_end().ends_with(&tag));
    if let Some(l) = line {
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        new += &l;
        new.push('\n');
    }
    if new == text {
        return Ok(());
    }
    edit(&file, old, &new, check)
}

fn keep_lines(text: &str, keep: impl Fn(&str) -> bool) -> String {
    text.split_inclusive('\n').filter(|l| keep(l)).collect()
}

fn read(file: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read {}: {e}", file.display())),
    }
}

/// Backs `file` up, writes `new`, and runs `check`; a failed check puts the old file back.
fn edit(
    file: &Path,
    old: Option<String>,
    new: &str,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let say = |e: std::io::Error| format!("Could not change {}: {e}", file.display());
    if old.is_some() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut bak = file.with_file_name(format!(
            "{}.bak.{secs}",
            file.file_name().unwrap_or_default().to_string_lossy()
        ));
        // two changes in one second keep both backups
        while bak.exists() {
            bak.set_extension(format!(
                "{}-",
                bak.extension().unwrap_or_default().to_string_lossy()
            ));
        }
        std::fs::copy(file, &bak).map_err(say)?;
    } else if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(say)?;
    }
    write(file, new).map_err(say)?;
    if let Err(e) = check() {
        let undone = match &old {
            Some(t) => write(file, t),
            None => std::fs::remove_file(file),
        };
        let _ = check(); // the desktop reads the old file again
        return Err(match undone {
            Ok(()) => format!("Hyprland did not take the change, so it is undone: {e}"),
            Err(u) => format!(
                "Hyprland did not take the change ({e}) and it could not be undone ({u}). The old file is beside it as {}.bak.*",
                file.display()
            ),
        });
    }
    Ok(())
}

/// Whole or not at all: a temporary file renamed over the old one. A linked
/// config (dotfiles) is written where the link points, so the link stays a link.
fn write(file: &Path, text: &str) -> std::io::Result<()> {
    let file = &std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let tmp = file.with_extension("lua.wilco-tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file)
}

/// The real check: Hyprland reads its config again and reports no errors.
/// Outside a Hyprland session, or without hyprctl, there is nothing to check against.
pub fn hypr_check() -> Result<(), String> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return Ok(());
    }
    let run = |args: &[&str]| {
        std::process::Command::new("hyprctl")
            .args(args)
            .output_held()
    };
    match run(&["reload"]) {
        Err(_) => return Ok(()),
        Ok(o) if !o.status.success() => {
            return Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
        }
        Ok(_) => {}
    }
    let o = run(&["configerrors"]).map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if said.is_empty() || said.eq_ignore_ascii_case("no errors") {
        Ok(())
    } else {
        Err(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_grid_entry_opens_the_panel_and_autostart_stays_hidden() {
        // GNOME has no bar: starting Wilco from the launcher must show something
        let d = include_str!("../../../packaging/wilco.desktop");
        let main = d.lines().find(|l| l.starts_with("Exec=")).unwrap();
        // not `wilco toggle`: the AppImage's AppRun appends its own arguments to the Exec line
        // (`--version` would start the app), so the plain command opens the panel in window mode
        assert_eq!(main, "Exec=wilco");
        assert_eq!(
            xdg_entry("wilco").lines().find(|l| l.starts_with("Exec=")),
            Some("Exec=wilco --background")
        );
    }
    use std::cell::Cell;

    const AUTOSTART: &str = "-- Extra autostart processes.\n-- o.launch_on_start(\"my-service\")\n";
    const BINDINGS: &str = "-- Keep only your personal keybinding overrides here.\n-- o.bind(\"SUPER + SHIFT + R\", \"SSH\", \"xdg-terminal-exec -e ssh your-server\")\no.bind(\"SUPER + U\", \"Surogate\", \"surogate-cmd\")\n";
    const CMD: &str = "os.getenv(\"HOME\") .. \"/.local/bin/wilco\"";

    // the Lua tests are about Hyprland whatever session the tests run in
    fn autostart(root: &Path) -> bool {
        autostart_in(root, true)
    }
    fn set_autostart(
        root: &Path,
        on: bool,
        command: &str,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        set_autostart_in(root, true, on, command, check)
    }

    const DESKTOP: &str =
        "[Desktop Entry]\nType=Application\nName=Wilco\nExec=wilco --background\nX-GNOME-Autostart-enabled=true\n";

    fn on(root: &Path) -> Result<(), String> {
        set_xdg_autostart(root, true, "wilco")
    }

    #[test]
    fn the_desktop_file_runs_wilco_from_where_it_is_when_the_path_would_not_find_it() {
        let exe = Path::new("/home/me/.local/bin/wilco");
        assert_eq!(xdg_exec_for(true, exe, None), "wilco");
        assert_eq!(xdg_exec_for(false, exe, None), "/home/me/.local/bin/wilco");
        assert_eq!(
            xdg_exec_for(false, Path::new("/home/a b/bin/wilco"), None),
            "\"/home/a b/bin/wilco\""
        );
        // an AppImage runs from a temporary mount: the file itself is what starts it again
        let mount = Path::new("/tmp/.mount_WilcoAbc/usr/bin/wilco");
        for on_path in [true, false] {
            assert_eq!(
                xdg_exec_for(on_path, mount, Some("/home/me/Apps/Wilco.AppImage")),
                "/home/me/Apps/Wilco.AppImage"
            );
        }
        assert_eq!(xdg_exec_for(true, mount, Some("")), "wilco");
    }

    #[test]
    fn off_hyprland_autostart_is_one_desktop_file_and_never_the_lua_one() {
        let d = tempfile::tempdir().unwrap();
        let file = xdg_autostart_file(d.path());
        assert_eq!(file, d.path().join("autostart/wilco.desktop"));
        assert!(!autostart_in(d.path(), false));
        set_autostart_in(d.path(), false, true, CMD, || Err("never asked".into())).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains("\nExec="));
        std::fs::remove_file(&file).unwrap();
        on(d.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), DESKTOP);
        assert!(autostart_in(d.path(), false));
        // twice changes nothing
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        set_autostart_in(d.path(), false, true, CMD, ok).unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
        assert!(!d.path().join("hypr").exists());
        // off removes only that file
        std::fs::write(d.path().join("autostart/other.desktop"), "x").unwrap();
        set_autostart_in(d.path(), false, false, CMD, ok).unwrap();
        assert!(!file.exists());
        assert!(d.path().join("autostart/other.desktop").exists());
        set_autostart_in(d.path(), false, false, CMD, ok).unwrap();
    }

    #[test]
    fn a_hidden_desktop_file_of_the_persons_reads_as_off() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("autostart")).unwrap();
        let file = xdg_autostart_file(d.path());
        std::fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Wilco\nExec=wilco\nHidden=true\n",
        )
        .unwrap();
        assert!(!autostart_in(d.path(), false));
        on(d.path()).unwrap();
        assert!(autostart_in(d.path(), false));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), DESKTOP);
    }

    #[test]
    fn on_hyprland_the_lua_file_is_still_the_one() {
        let d = root(Some(AUTOSTART), None);
        set_autostart_in(d.path(), true, true, CMD, ok).unwrap();
        assert!(autostart_in(d.path(), true));
        assert!(!xdg_autostart_file(d.path()).exists());
    }

    #[test]
    fn shortcuts_are_set_only_where_wilco_can_set_them() {
        assert!(shortcuts_allowed(true).is_ok());
        assert_eq!(
            shortcuts_allowed(false),
            Err(
                "Set a shortcut to run wilco toggle in your desktop's keyboard settings."
                    .to_string()
            )
        );
    }

    fn root(autostart: Option<&str>, bindings: Option<&str>) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("hypr")).unwrap();
        if let Some(t) = autostart {
            std::fs::write(autostart_file(d.path()), t).unwrap();
        }
        if let Some(t) = bindings {
            std::fs::write(bindings_file(d.path()), t).unwrap();
        }
        d
    }
    fn backups(d: &Path, name: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d.join("hypr"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(&format!("{name}.bak.")))
            .collect();
        v.sort();
        v
    }
    fn ok() -> Result<(), String> {
        Ok(())
    }
    fn cmd(args: &str) -> String {
        format!("\"wilco {args}\"")
    }

    #[test]
    fn autostart_on_adds_one_line_after_a_backup_and_off_takes_only_it_away() {
        let d = root(Some(AUTOSTART), None);
        assert!(!autostart(d.path()));
        set_autostart(d.path(), true, CMD, ok).unwrap();
        let on = std::fs::read_to_string(autostart_file(d.path())).unwrap();
        assert_eq!(
            on,
            format!("{AUTOSTART}o.launch_on_start(os.getenv(\"HOME\") .. \"/.local/bin/wilco\")\n")
        );
        assert!(autostart(d.path()));
        let b = backups(d.path(), "autostart.lua");
        assert_eq!(b.len(), 1);
        assert_eq!(
            std::fs::read_to_string(d.path().join("hypr").join(&b[0])).unwrap(),
            AUTOSTART
        );
        // the commented-out example is not ours and stays
        set_autostart(d.path(), false, CMD, ok).unwrap();
        assert_eq!(
            std::fs::read_to_string(autostart_file(d.path())).unwrap(),
            AUTOSTART
        );
        assert!(!autostart(d.path()));
    }

    #[test]
    fn autostart_twice_changes_nothing_and_makes_no_backup() {
        let d = root(Some(AUTOSTART), None);
        set_autostart(d.path(), true, CMD, ok).unwrap();
        set_autostart(d.path(), true, CMD, ok).unwrap();
        let t = std::fs::read_to_string(autostart_file(d.path())).unwrap();
        assert_eq!(t.matches("launch_on_start(os").count(), 1);
        assert_eq!(backups(d.path(), "autostart.lua").len(), 1);
        let d = root(Some(AUTOSTART), None);
        set_autostart(d.path(), false, CMD, ok).unwrap();
        assert!(backups(d.path(), "autostart.lua").is_empty());
    }

    #[test]
    fn another_program_named_like_wilco_is_never_ours() {
        let others = "o.launch_on_start(\"wilco-notes\")\no.launch_on_start(os.getenv(\"HOME\") .. \"/bin/wilco-notes --quiet\")\n";
        let d = root(Some(&format!("{AUTOSTART}{others}")), None);
        assert!(!autostart(d.path()));
        set_autostart(d.path(), true, CMD, ok).unwrap();
        assert!(autostart(d.path()));
        set_autostart(d.path(), false, CMD, ok).unwrap();
        assert_eq!(
            std::fs::read_to_string(autostart_file(d.path())).unwrap(),
            format!("{AUTOSTART}{others}")
        );
        for ours in [
            "o.launch_on_start(\"wilco\")",
            "o.launch_on_start(\"/usr/bin/wilco\")",
            "  o.launch_on_start(os.getenv(\"HOME\") .. \"/.local/bin/wilco\")  ",
        ] {
            assert!(is_our_start(ours), "{ours}");
        }
    }

    #[test]
    fn a_linked_config_stays_a_link_and_the_change_lands_in_the_real_file() {
        let d = root(None, None);
        let dots = d.path().join("dotfiles");
        std::fs::create_dir_all(&dots).unwrap();
        std::fs::write(dots.join("autostart.lua"), AUTOSTART).unwrap();
        std::os::unix::fs::symlink(dots.join("autostart.lua"), autostart_file(d.path())).unwrap();
        set_autostart(d.path(), true, CMD, ok).unwrap();
        let link = std::fs::symlink_metadata(autostart_file(d.path())).unwrap();
        assert!(link.file_type().is_symlink(), "still a link");
        assert!(std::fs::read_to_string(dots.join("autostart.lua"))
            .unwrap()
            .contains("launch_on_start(os"));
        // a failed check puts the old text back through the link too
        set_autostart(d.path(), false, CMD, || Err("x".into())).unwrap_err();
        assert!(std::fs::symlink_metadata(autostart_file(d.path()))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(autostart(d.path()));
    }

    #[test]
    fn the_line_the_owner_already_has_counts_as_ours() {
        let line = "o.launch_on_start(os.getenv(\"HOME\") .. \"/.local/bin/wilco\")\n";
        let d = root(Some(&format!("{AUTOSTART}{line}")), None);
        assert!(autostart(d.path()));
        set_autostart(d.path(), false, CMD, ok).unwrap();
        assert_eq!(
            std::fs::read_to_string(autostart_file(d.path())).unwrap(),
            AUTOSTART
        );
    }

    #[test]
    fn no_autostart_file_is_made_when_on_and_removed_when_the_check_fails() {
        let d = root(None, None);
        set_autostart(d.path(), true, CMD, ok).unwrap();
        assert!(autostart(d.path()));
        let d = root(None, None);
        let e = set_autostart(d.path(), true, CMD, || Err("line 1: bad".into())).unwrap_err();
        assert!(e.contains("undone") && e.contains("line 1: bad"), "{e}");
        assert!(!autostart_file(d.path()).exists());
    }

    #[test]
    fn a_failed_check_puts_the_old_file_back_and_checks_again() {
        let d = root(Some(AUTOSTART), None);
        let checks = Cell::new(0);
        let e = set_autostart(d.path(), true, CMD, || {
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                Err("bad".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(e.contains("undone"), "{e}");
        assert_eq!(checks.get(), 2);
        assert_eq!(
            std::fs::read_to_string(autostart_file(d.path())).unwrap(),
            AUTOSTART
        );
        assert_eq!(
            backups(d.path(), "autostart.lua").len(),
            1,
            "the backup stays"
        );
    }

    #[test]
    fn a_shortcut_is_added_replaced_and_removed_leaving_the_rest() {
        let d = root(None, Some(BINDINGS));
        assert_eq!(shortcut(d.path(), "ask"), None);
        set_shortcut(d.path(), "ask", Some("super + a"), cmd, ok).unwrap();
        let t = std::fs::read_to_string(bindings_file(d.path())).unwrap();
        assert_eq!(
            t,
            format!(
                "{BINDINGS}o.rebind(\"SUPER + A\", \"Ask Wilco\", \"wilco toggle\") -- wilco:ask\n"
            )
        );
        assert_eq!(shortcut(d.path(), "ask").as_deref(), Some("SUPER + A"));
        set_shortcut(d.path(), "talk", Some("SHIFT + SUPER + A"), cmd, ok).unwrap();
        assert_eq!(
            shortcut(d.path(), "talk").as_deref(),
            Some("SUPER + SHIFT + A")
        );
        set_shortcut(d.path(), "ask", Some("CTRL + ALT + SPACE"), cmd, ok).unwrap();
        let t = std::fs::read_to_string(bindings_file(d.path())).unwrap();
        assert_eq!(t.matches("wilco:ask").count(), 1);
        assert!(t.contains(
            "o.rebind(\"CTRL + ALT + SPACE\", \"Ask Wilco\", \"wilco toggle\") -- wilco:ask"
        ));
        assert!(t.contains("\"wilco talk\") -- wilco:talk"));
        assert_eq!(backups(d.path(), "bindings.lua").len(), 3);
        set_shortcut(d.path(), "ask", None, cmd, ok).unwrap();
        set_shortcut(d.path(), "talk", None, cmd, ok).unwrap();
        assert_eq!(
            std::fs::read_to_string(bindings_file(d.path())).unwrap(),
            BINDINGS
        );
        // nothing set: taking it away again changes nothing
        set_shortcut(d.path(), "ask", None, cmd, ok).unwrap();
        assert_eq!(backups(d.path(), "bindings.lua").len(), 5);
    }

    #[test]
    fn a_failed_check_puts_the_bindings_back() {
        let d = root(None, Some(BINDINGS));
        let e =
            set_shortcut(d.path(), "ask", Some("SUPER + A"), cmd, || Err("x".into())).unwrap_err();
        assert!(e.contains("undone"));
        assert_eq!(
            std::fs::read_to_string(bindings_file(d.path())).unwrap(),
            BINDINGS
        );
    }

    #[test]
    fn only_real_keys_reach_the_file() {
        assert_eq!(keys("Super + Shift + a").unwrap(), "SUPER + SHIFT + A");
        assert_eq!(keys("ALT+F5").unwrap(), "ALT + F5");
        for bad in [
            "",
            "A",
            "SHIFT + A",
            "SUPER + \") os.execute(\"rm",
            "SUPER + F13",
            "META + A",
            "SUPER + AB",
        ] {
            assert!(keys(bad).is_err(), "{bad}");
        }
        let d = root(None, Some(BINDINGS));
        assert!(set_shortcut(d.path(), "ask", Some("SUPER + \"x"), cmd, ok).is_err());
        assert!(set_shortcut(d.path(), "nope", Some("SUPER + A"), cmd, ok).is_err());
        assert_eq!(
            std::fs::read_to_string(bindings_file(d.path())).unwrap(),
            BINDINGS
        );
    }

    #[test]
    fn the_two_shortcuts_cannot_share_keys() {
        let d = root(None, Some(BINDINGS));
        set_shortcut(d.path(), "ask", Some("SUPER + A"), cmd, ok).unwrap();
        let e = set_shortcut(d.path(), "talk", Some("SUPER + A"), cmd, ok).unwrap_err();
        assert!(e.contains("ask wilco"), "{e}");
    }

    #[test]
    fn the_command_is_lua() {
        let c = lua_command("toggle");
        assert!(c.ends_with("wilco toggle\""), "{c}");
        assert!(lua_command("").ends_with("wilco\""));
    }
}
