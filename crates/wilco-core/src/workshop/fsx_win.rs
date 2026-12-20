//! Windows: opening files under the project without following a link out of it. Each name on
//! the way is opened as itself (`FILE_FLAG_OPEN_REPARSE_POINT`) and a link or junction is
//! refused; every folder on the way stays open without delete sharing, so none can be renamed,
//! removed or swapped for a link while it is held. Unix has the same API in `tools::fsx`.
use crate::workshop::paths::{first_is_private, OUTSIDE, PRIVATE};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_READONLY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const FILE_READ_ATTRIBUTES: u32 = 0x80;

/// Why a walk stopped: a path that leads out, at a link, at something not a folder (the path
/// so far), or a name gone.
pub(crate) enum Stop {
    Outside,
    Link(String),
    NotDir(String),
    Gone,
    Io(io::Error),
}

impl Stop {
    pub(crate) fn io(self) -> io::Error {
        match self {
            Stop::Outside => io::Error::other(OUTSIDE),
            Stop::Link(at) => io::Error::other(format!("{at} is a link")),
            Stop::NotDir(at) => io::Error::other(format!("{at} is not a folder")),
            Stop::Gone => io::ErrorKind::NotFound.into(),
            Stop::Io(e) => e,
        }
    }
}

/// The folders on the way held open, and the full path of the last name under them.
pub(crate) struct Held {
    _dirs: Vec<File>,
    pub at: PathBuf,
}

/// `p` itself, a link not followed: to read, or only to look at. Without `share_delete` it
/// can't be renamed or removed while open.
pub(crate) fn open_as_is(p: &Path, read: bool, share_delete: bool) -> io::Result<File> {
    let mut share = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;
    if share_delete {
        share |= FILE_SHARE_DELETE.0;
    }
    let mut o = fs::OpenOptions::new();
    match read {
        true => o.read(true),
        false => o.access_mode(FILE_READ_ATTRIBUTES),
    };
    o.share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(p)
}

/// A symlink or junction (a name-surrogate reparse tag), as std reads the tag. Other reparse
/// points are files and folders like any: OneDrive's on-demand files, dedup, WSL's.
pub(crate) fn is_link(m: &fs::Metadata) -> bool {
    m.file_type().is_symlink()
}

/// Names that are devices, not files, whatever their extension (`nul.txt` is NUL).
const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

/// A name Windows would read as another: a stream (`a:b`), trailing dots or spaces (`.git.`
/// is `.git`), a short name (`GIT~1` may be `.git`), or a device (`NUL`, `com1.txt`).
fn aliased(name: &str) -> bool {
    let b = name.as_bytes();
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_lowercase();
    let port = ["com", "lpt"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    });
    name.contains(':')
        || name.ends_with(['.', ' '])
        || b.windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
        || DEVICES.contains(&stem.as_str())
        || port
}

/// The plain names of `rel`; None for `..`, a root, or a name Windows reads as another.
fn names(rel: &Path) -> Option<Vec<&std::ffi::OsStr>> {
    rel.components()
        .filter(|c| *c != Component::CurDir)
        .map(|c| match c {
            Component::Normal(n) if !aliased(&n.to_string_lossy()) => Some(n),
            _ => None,
        })
        .collect()
}

/// Holds the project and each folder of `rel` but its last name, none a link; with `make`,
/// missing folders are made.
pub(crate) fn hold(root: &Path, rel: &Path, make: bool) -> Result<Held, Stop> {
    let names = names(rel).ok_or(Stop::Outside)?;
    let mut at = root.to_path_buf();
    let mut dirs = vec![open_as_is(&at, false, false).map_err(Stop::Io)?];
    let Some((last, path)) = names.split_last() else {
        return Ok(Held { _dirs: dirs, at });
    };
    let mut shown = PathBuf::new();
    for n in path {
        at.push(n);
        shown.push(n);
        let mut d = open_as_is(&at, false, false);
        if make && matches!(&d, Err(e) if e.kind() == io::ErrorKind::NotFound) {
            let _ = fs::create_dir(&at);
            d = open_as_is(&at, false, false);
        }
        let d = match d {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Stop::Gone),
            r => r.map_err(Stop::Io)?,
        };
        let m = d.metadata().map_err(Stop::Io)?;
        let said = || shown.to_string_lossy().replace('\\', "/");
        if is_link(&m) {
            return Err(Stop::Link(said()));
        }
        if !m.is_dir() {
            return Err(Stop::NotDir(said()));
        }
        dirs.push(d);
    }
    at.push(last);
    Ok(Held { _dirs: dirs, at })
}

fn says(e: io::Error) -> String {
    format!("Could not change the file: {e}.")
}

fn link(rel: &str) -> String {
    format!("{rel} is a link. Wilco does not write through links.")
}

/// `hold`'s stop said plainly about `rel`.
fn stopped(rel: &str, s: Stop) -> String {
    match s {
        Stop::Link(at) => link(&at),
        Stop::NotDir(at) => format!("{at} is not a folder."),
        Stop::Gone => format!("{rel} is not there."),
        Stop::Outside => OUTSIDE.into(),
        Stop::Io(e) => format!("Could not read {rel}: {e}."),
    }
}

/// `rel` itself, under its held folders: (held, what is there; None when nothing is).
fn at(root: &Path, rel: &str, make: bool) -> Result<(Held, Option<fs::Metadata>), String> {
    let held = hold(root, Path::new(rel), make).map_err(|s| stopped(rel, s))?;
    let m = fs::symlink_metadata(&held.at).ok();
    Ok((held, m))
}

/// For reading: no link on the way or at the end is followed (stricter than unix, which
/// follows one that stays inside), and nothing in `.git` or `.wilco` is opened.
pub fn open_read(root: &Path, rel: &str) -> Result<File, String> {
    if first_is_private(Path::new(rel)) {
        return Err(PRIVATE.into());
    }
    let (held, _) = at(root, rel, false)?;
    let file = open_as_is(&held.at, true, true).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("{rel} is not there."),
        _ => format!("Could not read {rel}: {e}."),
    })?;
    let m = file
        .metadata()
        .map_err(|e| format!("Could not read {rel}: {e}."))?;
    if is_link(&m) {
        return Err(link(rel));
    }
    if m.is_dir() {
        return Err(format!("{rel} is a folder. Use list_files for folders."));
    }
    if !m.is_file() {
        return Err(format!("{rel} is not a plain file."));
    }
    Ok(file)
}

/// The names in folder `rel` and whether each is a folder (a link never is), listed while the
/// folder and every one above it is held.
pub fn list_dir(root: &Path, rel: &str) -> Result<Vec<(OsString, bool)>, String> {
    if !rel.is_empty() && first_is_private(Path::new(rel)) {
        return Err(PRIVATE.into());
    }
    let (held, m) = at(root, rel, false)?;
    let m = m.ok_or_else(|| format!("{rel} is not there."))?;
    if is_link(&m) {
        return Err(link(rel));
    }
    let shown = if rel.is_empty() { "the project" } else { rel };
    let fail = |e: io::Error| format!("Could not list {shown}: {e}.");
    let _dir = open_as_is(&held.at, false, false).map_err(fail)?;
    let mut v = vec![];
    for e in fs::read_dir(&held.at).map_err(fail)? {
        let e = e.map_err(fail)?;
        let t = e.file_type().map_err(fail)?;
        v.push((e.file_name(), t.is_dir() && !t.is_symlink()));
    }
    Ok(v)
}

/// The bytes of `rel` for an edit: no link followed on the way.
pub fn read_here(root: &Path, rel: &str, max: u64) -> Result<Vec<u8>, String> {
    let (held, m) = at(root, rel, false)?;
    match m {
        None => return Err(format!("{rel} is not there.")),
        Some(m) if is_link(&m) => return Err(link(rel)),
        Some(_) => {}
    }
    let file =
        open_as_is(&held.at, true, true).map_err(|e| format!("Could not read {rel}: {e}."))?;
    let m = file.metadata().map_err(says)?;
    if is_link(&m) {
        return Err(link(rel));
    }
    if !m.is_file() {
        return Err(format!("{rel} is not a plain file."));
    }
    if m.len() > max {
        return Err(format!(
            "{rel} is over 8 MB, so edit_file does not open it. Use write_file to replace it."
        ));
    }
    let mut v = vec![];
    file.take(max + 1).read_to_end(&mut v).map_err(says)?;
    if v.len() as u64 > max {
        return Err(format!(
            "{rel} is over 8 MB, so edit_file does not open it."
        ));
    }
    Ok(v)
}

/// Writes a new file beside `rel` and renames it over: a link at `rel` is refused, a file's
/// read-only mark kept.
pub fn write(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let plain = |c: Component| matches!(c, Component::Normal(_));
    if !Path::new(rel).components().all(plain) {
        return Err(OUTSIDE.into());
    }
    if first_is_private(Path::new(rel)) {
        return Err(PRIVATE.into());
    }
    let (held, m) = at(root, rel, true)?;
    let read_only = match &m {
        None => false,
        Some(m) if is_link(m) => return Err(link(rel)),
        Some(m) if m.is_dir() => return Err(format!("{rel} is a folder.")),
        Some(m) if !m.is_file() => return Err(format!("{rel} is not a plain file.")),
        Some(m) => m.file_attributes() & FILE_ATTRIBUTE_READONLY.0 != 0,
    };
    let mut r = [0u8; 4];
    let _ = getrandom::fill(&mut r);
    let tmp = held
        .at
        .with_file_name(format!(".wilco-{:08x}.tmp", u32::from_ne_bytes(r)));
    let done = File::create_new(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            let mut p = f.metadata()?.permissions();
            p.set_readonly(read_only);
            f.set_permissions(p)
        })
        .and_then(|_| fs::rename(&tmp, &held.at));
    if let Err(e) = done {
        let _ = fs::remove_file(&tmp);
        return Err(says(e));
    }
    Ok(())
}

/// (path, is a plain file) of `rel` or of everything under it but folders, at most `max` of
/// them; true when there were more.
pub fn files_under(
    root: &Path,
    rel: &str,
    max: usize,
) -> Result<(Vec<(String, bool)>, bool), String> {
    let (_, m) = at(root, rel, false)?;
    match m {
        None => return Err(format!("{rel} is not there.")),
        Some(m) if is_link(&m) || !m.is_dir() => {
            return Ok((vec![(rel.into(), m.is_file() && !is_link(&m))], false))
        }
        Some(_) => {}
    }
    let (mut files, mut todo) = (vec![], vec![rel.to_string()]);
    while let Some(dir) = todo.pop() {
        for (n, is_dir) in list_dir(root, &dir)? {
            let r = format!("{dir}/{}", n.to_string_lossy());
            if is_dir {
                todo.push(r);
                continue;
            }
            if files.len() == max {
                return Ok((files, true));
            }
            let (_, m) = at(root, &r, false)?;
            files.push((r, m.is_some_and(|m| m.is_file() && !is_link(&m))));
        }
    }
    Ok((files, false))
}

/// Deletes `rel`; a folder goes with everything in it, a link (or junction) itself, never what
/// it points to.
pub fn remove(root: &Path, rel: &str) -> Result<(), String> {
    let (held, m) = at(root, rel, false)?;
    match m {
        None => Err(format!("{rel} is not there.")),
        // a link to a folder is removed as a folder, one to a file as a file
        Some(m) if is_link(&m) => fs::remove_file(&held.at)
            .or_else(|_| fs::remove_dir(&held.at))
            .map_err(says),
        // std's remove_dir_all never follows a junction or link inside
        Some(m) if m.is_dir() => fs::remove_dir_all(&held.at).map_err(says),
        Some(_) => fs::remove_file(&held.at).map_err(says),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_windows_reads_as_others_are_refused() {
        for n in [
            "a:b",
            ".git.",
            ".git ",
            "GIT~1",
            "src/PROGRA~1/x",
            "a/b::$DATA",
        ] {
            assert!(names(Path::new(n)).is_none(), "{n}");
        }
        for n in [
            "NUL",
            "nul.txt",
            "src/Con",
            "aux.tar.gz",
            "COM1",
            "lpt9.log",
            "prn ",
        ] {
            assert!(names(Path::new(n)).is_none(), "{n}");
        }
        for n in [
            "src/main.rs",
            "a.b",
            "notes~draft.txt",
            ".gitignore",
            "console.log",
            "com10",
            "com",
            "auxiliary.rs",
            "nullable.ts",
        ] {
            assert!(names(Path::new(n)).is_some(), "{n}");
        }
    }

    #[test]
    fn a_junction_on_the_way_is_never_followed() {
        let t = tempfile::tempdir().unwrap();
        let (root, out) = (t.path().join("p"), t.path().join("out"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("secret"), "no").unwrap();
        use crate::platform::process::HeldStart;
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("j"))
            .arg(&out)
            .status_held();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        assert!(open_read(&root, "j/secret").is_err());
        assert!(read_here(&root, "j/secret", 100).is_err());
        assert!(write(&root, "j/new", b"x").is_err());
        assert!(!out.join("new").exists());
        assert!(list_dir(&root, "j").is_err());
        remove(&root, "j").unwrap();
        assert!(out.join("secret").exists(), "only the junction went");
    }

    #[test]
    fn write_then_read_and_list_and_remove() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        write(root, "src/a.txt", b"hi").unwrap();
        assert_eq!(read_here(root, "src/a.txt", 100).unwrap(), b"hi");
        assert_eq!(
            list_dir(root, "src").unwrap(),
            vec![("a.txt".into(), false)]
        );
        assert_eq!(
            files_under(root, "src", 10).unwrap(),
            (vec![("src/a.txt".to_string(), true)], false)
        );
        assert_eq!(write(root, ".git/x", b"no").unwrap_err(), PRIVATE);
        remove(root, "src").unwrap();
        assert!(!root.join("src").exists());
    }
}
