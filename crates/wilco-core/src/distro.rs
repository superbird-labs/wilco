//! Which Linux this is, and the command that installs a program on it.
use std::ffi::OsStr;
use std::path::Path;

/// `sudo <manager> <package>` for `program` on the Linux that `os_release` (the text of
/// /etc/os-release) describes; None for a family we do not know.
pub fn install_cmd(os_release: &str, program: &str) -> Option<String> {
    let value = |key: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or_default()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_string()
    };
    let (id, like) = (value("ID"), value("ID_LIKE"));
    let family = std::iter::once(id.as_str())
        .chain(like.split_whitespace())
        .find(|w| {
            matches!(
                *w,
                "ubuntu" | "debian" | "raspbian" | "fedora" | "rhel" | "arch" | "archarm"
            )
        })?;
    Some(match family {
        // Ubuntu's chromium package is only a snap shim
        // (derivatives such as Mint block snapd, so only Ubuntu itself gets snap)
        "ubuntu" if program == "chromium" && id == "ubuntu" => {
            format!("sudo snap install {program}")
        }
        "ubuntu" | "debian" | "raspbian" => format!("sudo apt install {program}"),
        "fedora" | "rhel" if program == "ffmpeg" => "sudo dnf install ffmpeg-free".into(),
        "fedora" | "rhel" => format!("sudo dnf install {program}"),
        _ => format!("sudo pacman -S {program}"),
    })
}

/// The install command for this computer: Homebrew's on a Mac, else from /etc/os-release or
/// /usr/lib/os-release.
pub fn install(program: &str) -> Option<String> {
    // a Mac has no package manager of its own: Homebrew is the usual one
    if cfg!(target_os = "macos") {
        return Some(format!("brew install {program}"));
    }
    let text = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .ok()?;
    install_cmd(&text, program)
}

/// An executable file of that name in some `PATH` directory (on Windows, with one of
/// `PATHEXT`'s endings).
pub fn on_path(program: &str) -> bool {
    on_path_in(program, &std::env::var_os("PATH").unwrap_or_default())
}

pub(crate) fn on_path_in(program: &str, path: &OsStr) -> bool {
    let pathext = cfg!(windows)
        .then(|| std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()));
    let names = names_of(program, pathext.as_deref());
    std::env::split_paths(path).any(|d| names.iter().any(|n| runs(&d.join(n))))
}

/// The file names `program` may have: itself, or on Windows (`pathext` given) itself with each
/// ending, unless it already has one.
fn names_of(program: &str, pathext: Option<&str>) -> Vec<String> {
    let Some(exts) = pathext else {
        return vec![program.into()];
    };
    let exts: Vec<&str> = exts.split(';').filter(|e| !e.is_empty()).collect();
    let lower = program.to_ascii_lowercase();
    if exts
        .iter()
        .any(|e| lower.ends_with(&e.to_ascii_lowercase()))
    {
        return vec![program.into()];
    }
    exts.iter().map(|e| format!("{program}{e}")).collect()
}

fn runs(p: &Path) -> bool {
    let Ok(m) = p.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    // no run bit on Windows: the ending says it
    #[cfg(windows)]
    {
        m.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_family_gets_its_own_command() {
        let pi =
            "PRETTY_NAME=\"Debian GNU/Linux 13 (trixie)\"\nID=debian\nVERSION_CODENAME=trixie\n";
        let ubuntu = "ID=ubuntu\nID_LIKE=debian\n";
        let asahi = "ID=fedora-asahi-remix\nID_LIKE=\"fedora\"\n";
        let rhel = "ID=\"almalinux\"\nID_LIKE=\"rhel centos fedora\"\n";
        let alarm = "ID=archarm\nID_LIKE=arch\n";
        assert_eq!(
            install_cmd(pi, "chromium").as_deref(),
            Some("sudo apt install chromium")
        );
        assert_eq!(
            install_cmd(ubuntu, "chromium").as_deref(),
            Some("sudo snap install chromium")
        );
        assert_eq!(
            install_cmd(asahi, "chromium").as_deref(),
            Some("sudo dnf install chromium")
        );
        assert_eq!(
            install_cmd(rhel, "ffmpeg").as_deref(),
            Some("sudo dnf install ffmpeg-free")
        );
        assert_eq!(
            install_cmd(alarm, "ffmpeg").as_deref(),
            Some("sudo pacman -S ffmpeg")
        );
        assert_eq!(
            install_cmd(ubuntu, "ffmpeg").as_deref(),
            Some("sudo apt install ffmpeg")
        );
        // Mint is Ubuntu's child but blocks snapd: apt, not snap
        let mint = "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        assert_eq!(
            install_cmd(mint, "chromium").as_deref(),
            Some("sudo apt install chromium")
        );
        assert_eq!(install_cmd("ID=gentoo\n", "chromium"), None);
    }

    #[test]
    fn on_windows_a_program_is_looked_for_with_each_pathext_ending() {
        assert_eq!(names_of("pdftotext", None), ["pdftotext"]);
        assert_eq!(
            names_of("pdftotext", Some(".COM;.EXE;;.CMD")),
            ["pdftotext.COM", "pdftotext.EXE", "pdftotext.CMD"]
        );
        assert_eq!(names_of("git.exe", Some(".COM;.EXE")), ["git.exe"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_on_the_path_only_when_it_is_an_executable_file() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let run = d.path().join("tool");
        std::fs::write(&run, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(d.path().join("plain"), "x").unwrap();
        std::fs::create_dir(d.path().join("dir")).unwrap();
        let path = std::env::join_paths([d.path()]).unwrap();
        assert!(on_path_in("tool", &path));
        assert!(!on_path_in("plain", &path));
        assert!(!on_path_in("dir", &path));
        assert!(!on_path_in("nothing", &path));
    }
}
