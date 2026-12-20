//! The project: path guard, id, memory, new projects.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) const OUTSIDE: &str = "That path is outside the project.";
pub(crate) const PRIVATE: &str = "Wilco keeps .git and .wilco to itself. Use the git tool for git.";
const SYSTEM: &str = "Wilco does not work in system folders.";
#[cfg_attr(windows, allow(dead_code))]
const NOT_YOURS: &str = "That folder belongs to another user. Pick a folder of your own.";
pub(crate) const HOLDS: &str =
    "Pick a project folder, not a folder that holds your home, your tools or Wilco's data.";
pub(crate) const UNDER: &str = "Pick a project folder outside your tools and Wilco's data.";

/// Why `root` (canonical) may not be a sandbox's read-write folder: it is or
/// holds `/`, `/home`, `/Users`, `/tmp`, the home, Wilco's data or a toolchain folder
/// the sandbox binds, or it sits inside Wilco's data or a toolchain folder.
pub(crate) fn unsafe_root(root: &Path, home: &Path, data_root: &Path) -> Option<&'static str> {
    let real = |p: &Path| crate::platform::fs::canonical(p).unwrap_or_else(|_| p.to_path_buf());
    let (home, data) = (real(home), real(data_root));
    let tools = [".cargo", ".rustup", ".local/share/mise"].map(|t| home.join(t));
    // as they really are: a Mac's /home is an autofs mount and its /tmp is /private/tmp
    let held = ["/", "/home", "/Users", "/tmp"].map(|p| real(Path::new(p)));
    if held
        .iter()
        .chain([&home, &data])
        .map(|p| p.as_path())
        .chain(tools.iter().map(|t| t.as_path()))
        .any(|x| x.starts_with(root))
    {
        return Some(HOLDS);
    }
    if tools.iter().chain([&data]).any(|x| root.starts_with(x)) {
        return Some(UNDER);
    }
    None
}

#[derive(Clone)]
pub struct Project {
    /// Canonical.
    pub root: PathBuf,
    pub id: String,
    /// `<data_root>/workshop/<id>`
    pub data: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Want {
    Read,
    Write,
    Delete,
}

pub use super::event::Mode;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Memory {
    pub path: String,
    pub name: String,
    pub mode: Mode,
    pub last_used: u64,
    pub last_job: Option<String>,
    pub language: Option<String>,
}

/// Canonical folder, refused when it is home itself or private or system,
/// or belongs to another user.
pub fn open(path: &Path, data_root: &Path, home: &Path) -> Result<Project, String> {
    #[cfg(unix)]
    let me = unsafe { libc::getuid() };
    // shortcut: Windows checks no owner: a folder the person can open counts as theirs; read
    // its owner SID when shared computers matter
    #[cfg(windows)]
    let me = 0;
    open_as(path, data_root, home, me)
}

fn open_as(path: &Path, data_root: &Path, home: &Path, me: u32) -> Result<Project, String> {
    let root = crate::platform::fs::canonical(path)
        .ok()
        .filter(|p| p.is_dir())
        .ok_or("That folder does not exist.")?;
    let home = crate::platform::fs::canonical(home).unwrap_or_else(|_| home.to_path_buf());
    if root == home {
        return Err("Pick a project folder, not your whole home.".into());
    }
    let private = [".ssh", ".gnupg", ".config", ".local", "AppData"]
        .iter()
        .any(|d| {
            let d = home.join(d);
            root.starts_with(&d)
                || crate::platform::fs::canonical(&d).is_ok_and(|real| root.starts_with(real))
        });
    let system = [
        "usr", "etc", "boot", "proc", "sys", "dev", "run", "var", "opt",
    ]
    .iter()
    .any(|d| root.starts_with(Path::new("/").join(d)))
        || [
            "SystemRoot",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
        ]
        .iter()
        .filter(|_| cfg!(windows))
        .filter_map(std::env::var_os)
        .filter_map(|d| crate::platform::fs::canonical(Path::new(&d)).ok())
        .any(|d| root.starts_with(d));
    if root == Path::new("/") || private || system {
        return Err(SYSTEM.into());
    }
    if let Some(e) = unsafe_root(&root, &home, data_root) {
        return Err(e.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::metadata(&root).map(|m| m.uid()).ok() != Some(me) {
            return Err(NOT_YOURS.into());
        }
    }
    #[cfg(windows)]
    let _ = me;
    let name = folder_name(&root);
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(32)
        .collect();
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    let id = format!("{clean}-{hex}");
    let data = data_root.join("workshop").join(&id);
    Ok(Project { root, id, data })
}

fn folder_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `.git` or `.wilco` first, in any case (`.GIT` is `.git` on a case-blind disk).
pub(crate) fn first_is_private(rel: &Path) -> bool {
    matches!(rel.components().next(), Some(Component::Normal(c))
        if c.eq_ignore_ascii_case(".git") || c.eq_ignore_ascii_case(".wilco"))
}

impl Project {
    /// Absolute path and clean relative path (`/` separated) for a file tool's argument.
    pub fn inside(&self, path: &str, want: Want) -> Result<(PathBuf, String), String> {
        // Lexical pass: absolute paths are made relative, `..` may not climb out.
        let p = Path::new(path);
        let mut parts: Vec<&std::ffi::OsStr> = vec![];
        let mut abs = PathBuf::new();
        for c in p.components() {
            match c {
                Component::Normal(n) if p.is_relative() => parts.push(n),
                Component::ParentDir if p.is_relative() => {
                    parts.pop().ok_or(OUTSIDE)?;
                }
                Component::CurDir => {}
                _ if p.is_absolute() => match c {
                    Component::ParentDir => {
                        abs.pop();
                    }
                    c => abs.push(c),
                },
                _ => return Err(OUTSIDE.into()),
            }
        }
        if p.is_absolute() {
            let rel = abs.strip_prefix(&self.root).map_err(|_| OUTSIDE)?;
            parts = rel.iter().collect();
        }
        let rel: PathBuf = parts.iter().collect();
        if first_is_private(&rel) {
            return Err(PRIVATE.into());
        }
        let rels = parts
            .iter()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if want == Want::Delete && parts.is_empty() {
            return Err("The project folder itself can't be deleted.".into());
        }
        if want == Want::Write && parts.is_empty() {
            return Err("Give a file path.".into());
        }
        // Disk pass: every existing ancestor must resolve inside the root.
        let mut cur = self.root.clone();
        for (i, part) in parts.iter().enumerate() {
            cur.push(part);
            let Ok(meta) = std::fs::symlink_metadata(&cur) else {
                break;
            };
            let last = i + 1 == parts.len();
            if meta.file_type().is_symlink() && last && want != Want::Read {
                return Err(format!(
                    "{rels} is a link. Wilco does not write through links."
                ));
            }
            let real = crate::platform::fs::canonical(&cur).map_err(|_| OUTSIDE)?;
            let tail = real.strip_prefix(&self.root).map_err(|_| OUTSIDE)?;
            if first_is_private(tail) {
                return Err(PRIVATE.into());
            }
        }
        Ok((self.root.join(rel), rels))
    }

    pub fn recall(&self) -> Memory {
        let name = folder_name(&self.root);
        let mut m: Memory = std::fs::read(self.data.join("project.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        m.path = self.root.to_string_lossy().into_owned();
        m.name = name;
        m
    }

    pub fn remember(&self, m: &Memory) -> io::Result<()> {
        std::fs::create_dir_all(&self.data)?;
        let tmp = self.data.join("project.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(m)?)?;
        std::fs::rename(tmp, self.data.join("project.json"))
    }
}

/// Remembered projects whose folder still exists, newest first.
pub fn projects(data_root: &Path) -> Vec<Memory> {
    let Ok(rd) = std::fs::read_dir(data_root.join("workshop")) else {
        return vec![];
    };
    let mut all: Vec<Memory> = rd
        .flatten()
        .filter_map(|e| std::fs::read(e.path().join("project.json")).ok())
        .filter_map(|b| serde_json::from_slice::<Memory>(&b).ok())
        .filter(|m| Path::new(&m.path).exists())
        .collect();
    all.sort_by_key(|m| std::cmp::Reverse(m.last_used));
    all
}

pub fn language(root: &Path) -> Option<&'static str> {
    let has = |f: &str| root.join(f).exists();
    if has("Cargo.toml") {
        Some("Rust")
    } else if has("go.mod") {
        Some("Go")
    } else if has("package.json") {
        Some(if has("tsconfig.json") {
            "TypeScript"
        } else {
            "JavaScript"
        })
    } else if has("pyproject.toml") || has("requirements.txt") || has("setup.py") {
        Some("Python")
    } else {
        None
    }
}

pub fn new_project(name: &str, home: &Path) -> Result<PathBuf, String> {
    let ok = (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if !ok {
        return Err("Use letters, digits, - and _ for the name.".into());
    }
    let parent = home.join("Wilco/projects");
    let dir = parent.join(name);
    let fail = |e: io::Error| {
        format!(
            "Could not create the project: {e}. Check that {} is a folder you can write to.",
            parent.display()
        )
    };
    std::fs::create_dir_all(&parent).map_err(fail)?;
    match std::fs::create_dir(&dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(format!("There is already a project called {name}."))
        }
        r => r.map(|_| dir).map_err(fail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn proj(base: &Path) -> Project {
        let root = base.join("barn-planner");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), "x").unwrap();
        open(&root, &base.join("data"), &base.join("home")).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_another_user_is_refused() {
        let t = tmp();
        let root = t.path().join("barn-planner");
        fs::create_dir_all(&root).unwrap();
        let (data, home) = (t.path().join("data"), t.path().join("home"));
        let me = unsafe { libc::getuid() };
        assert!(open_as(&root, &data, &home, me).is_ok());
        assert_eq!(
            open_as(&root, &data, &home, me + 1).err().unwrap(),
            "That folder belongs to another user. Pick a folder of your own."
        );
    }

    #[test]
    fn inside_accepts_relative_and_absolute_inside() {
        let t = tmp();
        let p = proj(t.path());
        let (abs, rel) = p.inside("src/a.rs", Want::Write).unwrap();
        assert_eq!(rel, "src/a.rs");
        assert_eq!(abs, p.root.join("src/a.rs"));
        let a = p.root.join("src/b.rs");
        assert_eq!(
            p.inside(a.to_str().unwrap(), Want::Read).unwrap().1,
            "src/b.rs"
        );
        assert_eq!(p.inside("", Want::Read).unwrap().1, "");
    }

    #[test]
    fn dotdot_cannot_leave() {
        let t = tmp();
        let p = proj(t.path());
        assert_eq!(
            p.inside("src/../../x", Want::Read).unwrap_err(),
            "That path is outside the project."
        );
        assert_eq!(
            p.inside("src/../Cargo.toml", Want::Read).unwrap().1,
            "Cargo.toml"
        );
    }

    #[test]
    fn absolute_outside_is_refused() {
        let t = tmp();
        let p = proj(t.path());
        assert_eq!(
            p.inside("/etc/passwd", Want::Read).unwrap_err(),
            "That path is outside the project."
        );
    }

    #[test]
    fn git_and_wilco_are_refused() {
        let t = tmp();
        let p = proj(t.path());
        let m = PRIVATE;
        for s in [".git/config", ".wilco/home", "src/../.git/x", ".git"] {
            assert_eq!(p.inside(s, Want::Read).unwrap_err(), m, "{s}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn writes_never_follow_links() {
        let t = tmp();
        let p = proj(t.path());
        fs::write(t.path().join("secret"), "s").unwrap();
        fs::write(p.root.join("real.txt"), "r").unwrap();
        symlink(t.path().join("secret"), p.root.join("notes.txt")).unwrap();
        symlink("real.txt", p.root.join("alias.txt")).unwrap();
        symlink("..", p.root.join("up")).unwrap();
        for want in [Want::Write, Want::Delete] {
            assert_eq!(
                p.inside("notes.txt", want).unwrap_err(),
                "notes.txt is a link. Wilco does not write through links."
            );
            assert_eq!(
                p.inside("alias.txt", want).unwrap_err(),
                "alias.txt is a link. Wilco does not write through links."
            );
            assert_eq!(
                p.inside("up/x", want).unwrap_err(),
                "That path is outside the project."
            );
        }
    }

    #[test]
    fn git_is_refused_in_any_case() {
        let t = tmp();
        let p = proj(t.path());
        for s in [".GIT/config", ".Git", ".WILCO/home", "src/../.gIt/x"] {
            assert_eq!(p.inside(s, Want::Write).unwrap_err(), PRIVATE, "{s}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_into_git_or_the_root_are_caught() {
        let t = tmp();
        let p = proj(t.path());
        fs::create_dir_all(p.root.join(".git")).unwrap();
        fs::write(p.root.join(".git/config"), "c").unwrap();
        symlink(".git", p.root.join("lnk")).unwrap();
        symlink(".", p.root.join("here")).unwrap();
        symlink("src", p.root.join("code")).unwrap();
        symlink("missing", p.root.join("dangling")).unwrap();
        for want in [Want::Read, Want::Write, Want::Delete] {
            assert_eq!(p.inside("lnk/config", want).unwrap_err(), PRIVATE);
            assert_eq!(p.inside("here/.git/config", want).unwrap_err(), PRIVATE);
        }
        // a link in the middle that stays inside passes the guard; the file
        // tools refuse it when they open (no link is followed on a write)
        assert_eq!(p.inside("code/a.rs", Want::Write).unwrap().1, "code/a.rs");
        assert_eq!(
            p.inside("dangling", Want::Write).unwrap_err(),
            "dangling is a link. Wilco does not write through links."
        );
        assert_eq!(p.inside("dangling", Want::Read).unwrap_err(), OUTSIDE);
        assert_eq!(
            p.inside("dangling/", Want::Write).unwrap_err(),
            "dangling is a link. Wilco does not write through links."
        );
        assert_eq!(p.inside("src/", Want::Write).unwrap().1, "src");
    }

    #[test]
    fn an_empty_path_is_no_file_to_write() {
        let t = tmp();
        let p = proj(t.path());
        for s in ["", ".", "src/.."] {
            assert_eq!(p.inside(s, Want::Write).unwrap_err(), "Give a file path.");
        }
    }

    #[cfg(unix)]
    #[test]
    fn open_sees_through_linked_private_folders() {
        let t = tmp();
        let home = t.path().join("home");
        let real = t.path().join("dotfiles/config");
        fs::create_dir_all(real.join("x")).unwrap();
        fs::create_dir_all(&home).unwrap();
        symlink(&real, home.join(".config")).unwrap();
        assert_eq!(
            open(&real.join("x"), &t.path().join("data"), &home)
                .err()
                .unwrap(),
            SYSTEM
        );
    }

    #[cfg(unix)]
    #[test]
    fn reads_follow_links_only_inside() {
        let t = tmp();
        let p = proj(t.path());
        fs::write(t.path().join("secret"), "s").unwrap();
        fs::write(p.root.join("real.txt"), "r").unwrap();
        symlink(t.path().join("secret"), p.root.join("out")).unwrap();
        symlink("real.txt", p.root.join("in")).unwrap();
        assert!(p.inside("in", Want::Read).is_ok());
        assert_eq!(
            p.inside("out", Want::Read).unwrap_err(),
            "That path is outside the project."
        );
    }

    #[test]
    fn root_cannot_be_deleted() {
        let t = tmp();
        let p = proj(t.path());
        for s in ["", "."] {
            assert_eq!(
                p.inside(s, Want::Delete).unwrap_err(),
                "The project folder itself can't be deleted."
            );
        }
    }

    #[test]
    fn open_refuses_home_and_system_folders() {
        let t = tmp();
        let home = t.path().join("home");
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::create_dir_all(home.join(".config/x")).unwrap();
        let d = t.path().join("data");
        let e = |p: &Path| open(p, &d, &home).err().unwrap();
        assert_eq!(e(&home), "Pick a project folder, not your whole home.");
        assert_eq!(
            e(&home.join(".ssh")),
            "Wilco does not work in system folders."
        );
        assert_eq!(
            e(&home.join(".config/x")),
            "Wilco does not work in system folders."
        );
        // Windows' own: the drive holds the home, and its system folders come from its environment
        #[cfg(windows)]
        {
            assert_eq!(e(Path::new(r"C:\")), HOLDS);
            for v in ["SystemRoot", "ProgramFiles"] {
                let d = std::env::var(v).unwrap();
                assert_eq!(e(Path::new(&d)), SYSTEM, "{v}");
            }
        }
        // Unix's own system folders
        if cfg!(unix) {
            assert_eq!(e(Path::new("/")), "Wilco does not work in system folders.");
            assert_eq!(
                e(Path::new("/usr")),
                "Wilco does not work in system folders."
            );
        }
        assert!(open(&t.path().join("missing"), &d, &home).is_err());
        let ok = home.join("code");
        fs::create_dir_all(&ok).unwrap();
        assert!(open(&ok, &d, &home).is_ok());
    }

    #[test]
    fn open_refuses_roots_that_hold_home_tools_or_data() {
        let t = tmp();
        let home = t.path().join("home");
        let d = t.path().join("data");
        for p in [".rustup", ".cargo/registry", ".cargo/bin", "code"] {
            fs::create_dir_all(home.join(p)).unwrap();
        }
        fs::create_dir_all(d.join("workshop/x")).unwrap();
        let e = |p: &Path| open(p, &d, &home).err().unwrap_or_default();
        let users = cfg!(target_os = "macos").then_some(Path::new("/Users"));
        // /home and /tmp are Unix's
        let unix = [Path::new("/home"), Path::new("/tmp")]
            .into_iter()
            .filter(|_| cfg!(unix));
        for p in [t.path(), &d].into_iter().chain(unix).chain(users) {
            assert_eq!(e(p), HOLDS, "{p:?}");
        }
        assert_eq!(e(&home.join(".rustup")), HOLDS);
        assert_eq!(e(&home.join(".cargo")), HOLDS);
        assert_eq!(e(&home.join(".cargo/registry")), UNDER);
        assert_eq!(e(&home.join(".cargo/bin")), UNDER);
        assert_eq!(e(&d.join("workshop/x")), UNDER);
        assert!(open(&home.join("code"), &d, &home).is_ok());
    }

    #[test]
    fn id_is_stable_and_differs_by_path() {
        let t = tmp();
        let (h, d) = (t.path().join("home"), t.path().join("data"));
        let a = t.path().join("a/my app!");
        let b = t.path().join("b/my app!");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let (pa, pa2, pb) = (
            open(&a, &d, &h).unwrap(),
            open(&a, &d, &h).unwrap(),
            open(&b, &d, &h).unwrap(),
        );
        assert_eq!(pa.id, pa2.id);
        assert_ne!(pa.id, pb.id);
        assert!(pa.id.starts_with("my-app--"));
        assert_eq!(pa.id.len(), "my-app-".len() + 1 + 12);
        assert_eq!(pa.data, d.join("workshop").join(&pa.id));
        let long = t.path().join("x".repeat(50));
        fs::create_dir_all(&long).unwrap();
        assert_eq!(open(&long, &d, &h).unwrap().id.len(), 32 + 1 + 12);
    }

    #[test]
    fn memory_round_trips_and_defaults_to_risky() {
        let t = tmp();
        let p = proj(t.path());
        let m = p.recall();
        assert_eq!(m.mode, Mode::Risky);
        assert_eq!(m.name, "barn-planner");
        assert_eq!(m.path, p.root.to_str().unwrap());
        let m2 = Memory {
            mode: Mode::Free,
            last_used: 7,
            last_job: Some("j1".into()),
            language: Some("Rust".into()),
            ..m
        };
        p.remember(&m2).unwrap();
        let r = p.recall();
        assert_eq!(
            (
                r.mode,
                r.last_used,
                r.last_job.as_deref(),
                r.language.as_deref()
            ),
            (Mode::Free, 7, Some("j1"), Some("Rust"))
        );
        assert!(!p.data.join("project.json.tmp").exists());
        assert_eq!(
            serde_json::to_string(&Mode::Everything).unwrap(),
            "\"everything\""
        );
        assert_eq!(Mode::Risky.label(), "Ask for risky");
        assert_eq!(
            Mode::Everything.line(),
            "Asks before every edit and every command."
        );
        assert_eq!(Mode::Free.label(), "Free in the sandbox");
        assert!(Mode::Risky
            .line()
            .starts_with("Edits and tests run on their own."));
        assert_eq!(
            Mode::Free.line(),
            "Runs everything in the sandbox on its own. Asks only for the internet."
        );
    }

    #[test]
    fn projects_newest_first_skip_missing() {
        let t = tmp();
        let (h, d) = (t.path().join("home"), t.path().join("data"));
        let mut made = vec![];
        for (n, used) in [("one", 1), ("two", 3), ("gone", 9), ("three", 2)] {
            let r = t.path().join(n);
            fs::create_dir_all(&r).unwrap();
            let p = open(&r, &d, &h).unwrap();
            let mut m = p.recall();
            m.last_used = used;
            p.remember(&m).unwrap();
            made.push(r);
        }
        fs::remove_dir_all(&made[2]).unwrap();
        let names: Vec<_> = projects(&d).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["two", "three", "one"]);
        assert!(projects(&t.path().join("nothing")).is_empty());
    }

    #[test]
    fn language_by_marker_files() {
        let t = tmp();
        let r = t.path();
        assert_eq!(language(r), None);
        fs::write(r.join("package.json"), "{}").unwrap();
        assert_eq!(language(r), Some("JavaScript"));
        fs::write(r.join("tsconfig.json"), "{}").unwrap();
        assert_eq!(language(r), Some("TypeScript"));
        fs::write(r.join("Cargo.toml"), "").unwrap();
        assert_eq!(language(r), Some("Rust"));
        for (f, l) in [
            ("go.mod", "Go"),
            ("pyproject.toml", "Python"),
            ("requirements.txt", "Python"),
            ("setup.py", "Python"),
        ] {
            let d = tempfile::tempdir().unwrap();
            fs::write(d.path().join(f), "").unwrap();
            assert_eq!(language(d.path()), Some(l));
        }
    }

    #[test]
    fn new_project_names() {
        let t = tmp();
        let h = t.path();
        let p = new_project("linia-invoices", h).unwrap();
        assert_eq!(p, h.join("Wilco/projects/linia-invoices"));
        assert!(p.is_dir());
        let bad = "Use letters, digits, - and _ for the name.";
        for n in ["", ".hidden", "a b", "a/b", "..", &"x".repeat(65), "é"] {
            assert_eq!(new_project(n, h).unwrap_err(), bad, "{n:?}");
        }
        assert_eq!(
            new_project("linia-invoices", h).unwrap_err(),
            "There is already a project called linia-invoices."
        );
        assert!(new_project(&"x".repeat(64), h).is_ok());
    }

    #[test]
    fn new_project_says_what_to_check() {
        let t = tmp();
        fs::write(t.path().join("Wilco"), "a file").unwrap();
        let e = new_project("barn-planner", t.path()).unwrap_err();
        let folder = t.path().join("Wilco/projects");
        assert!(e.starts_with("Could not create the project: "), "{e}");
        assert!(
            e.ends_with(&format!(
                "Check that {} is a folder you can write to.",
                folder.display()
            )),
            "{e}"
        );
    }
}
