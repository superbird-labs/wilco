//! The apps installed on this computer, from their XDG desktop entries, for the person to open
//! on the private desk. Nothing here runs a shell: an entry's Exec line is split by the
//! Desktop Entry rules into a program and its arguments.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// The desktop file id: its path under `applications`, with `/` as `-`.
    pub id: String,
    pub name: String,
    pub argv: Vec<String>,
}

/// An Exec value split into the program and its arguments, field codes left out.
/// None when it is malformed (an open quote, an unknown escape, nothing to run).
pub fn exec_argv(exec: &str) -> Option<Vec<String>> {
    // first the escapes every string value has: \s \n \t \r \\
    let mut value = String::new();
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match it.next() {
            Some('s') => value.push(' '),
            Some('n') => value.push('\n'),
            Some('t') => value.push('\t'),
            Some('r') => value.push('\r'),
            Some('\\') => value.push('\\'),
            // left for the quoting rules below
            Some(o) => value.extend(['\\', o]),
            None => value.push('\\'),
        }
    }
    // then the Exec rules: spaces split, double quotes group, and inside them \" \` \$ \\
    let (mut args, mut cur, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    let mut it = value.chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if quoted => match it.next()? {
                e @ ('"' | '`' | '$' | '\\') => cur.push(e),
                _ => return None,
            },
            ' ' | '\t' | '\n' if !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            _ => cur.push(c),
        }
    }
    if quoted {
        return None;
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    // field codes: the files, links, icon, name and location Wilco never passes
    let args: Vec<String> = args
        .into_iter()
        .filter(|a| {
            !matches!(
                a.as_str(),
                "%f" | "%F"
                    | "%u"
                    | "%U"
                    | "%i"
                    | "%c"
                    | "%k"
                    | "%d"
                    | "%D"
                    | "%n"
                    | "%N"
                    | "%v"
                    | "%m"
            )
        })
        .map(|a| a.replace("%%", "%"))
        .collect();
    (!args.is_empty() && !args[0].is_empty()).then_some(args)
}

/// The name and command of a desktop entry that should be offered: an Application, shown,
/// not run in a terminal. `langs`: the person's languages, most wanted first ("ro_RO", "ro").
pub fn entry(text: &str, langs: &[String]) -> Option<(String, Vec<String>)> {
    let mut keys = std::collections::HashMap::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if let (true, Some((k, v))) = (inside, line.split_once('=')) {
            keys.entry(k.trim().to_string())
                .or_insert(v.trim().to_string());
        }
    }
    let yes = |k: &str| keys.get(k).is_some_and(|v| v == "true");
    if keys.get("Type").map(String::as_str) != Some("Application")
        || yes("NoDisplay")
        || yes("Hidden")
        || yes("Terminal")
    {
        return None;
    }
    let name = langs
        .iter()
        .find_map(|l| keys.get(&format!("Name[{l}]")))
        .or_else(|| keys.get("Name"))
        .filter(|n| !n.is_empty())?;
    Some((name.clone(), exec_argv(keys.get("Exec")?)?))
}

/// The apps in these `applications` folders, sorted by name; an id met first hides later ones.
pub fn installed_in(dirs: &[PathBuf], langs: &[String]) -> Vec<App> {
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in dirs {
        let mut files = vec![];
        walk(dir, dir, &mut files, 0);
        files.sort();
        for (id, path) in files {
            if !seen.insert(id.clone()) {
                continue;
            }
            // a hidden or broken entry still hides the same id further down
            let Some(text) = std::fs::read(&path)
                .ok()
                .filter(|b| b.len() < 256 * 1024)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
            else {
                continue;
            };
            if let Some((name, argv)) = entry(&text, langs) {
                apps.push(App { id, name, argv });
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// `.desktop` files under `root`, by id ("linia/mail.desktop" is "linia-mail.desktop").
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>, depth: u32) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() && depth < 4 {
            walk(root, &p, out, depth + 1);
        } else if p.extension().is_some_and(|x| x == "desktop") {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push((
                    rel.iter()
                        .map(|c| c.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("-"),
                    p.clone(),
                ));
            }
        }
    }
}

/// The apps installed for this person: their own first, then the system's.
pub fn installed() -> Vec<App> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let home = env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let system = env("XDG_DATA_DIRS")
        .map(|d| std::env::split_paths(&d).collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["/usr/local/share".into(), "/usr/share".into()]);
    let dirs: Vec<PathBuf> = home
        .into_iter()
        .chain(system)
        .map(|d| d.join("applications"))
        .collect();
    installed_in(&dirs, &langs())
}

/// The person's languages for names, from LC_ALL, LC_MESSAGES or LANG: "ro_RO.UTF-8" is
/// ro_RO, then ro.
fn langs() -> Vec<String> {
    let v = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    let base = v.split(['.', '@']).next().unwrap_or("");
    if base.is_empty() || base == "C" || base == "POSIX" {
        return vec![];
    }
    let mut out = vec![base.to_string()];
    if let Some((lang, _)) = base.split_once('_') {
        out.push(lang.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Option<Vec<String>> {
        Some(a.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn exec_lines_split_by_the_desktop_entry_rules() {
        assert_eq!(exec_argv("firefox %u"), v(&["firefox"]));
        assert_eq!(
            exec_argv("gimp-2.10 %U --new-instance"),
            v(&["gimp-2.10", "--new-instance"])
        );
        for code in ["%f", "%F", "%u", "%U", "%i", "%c", "%k"] {
            assert_eq!(
                exec_argv(&format!("app {code} -x")),
                v(&["app", "-x"]),
                "{code}"
            );
        }
        assert_eq!(exec_argv("app --rate=100%%"), v(&["app", "--rate=100%"]));
        // quoted arguments keep their spaces; inside quotes \" \` \$ \\ are escapes
        assert_eq!(
            exec_argv(r#""/opt/My App/run" --title "Opened by Wilco""#),
            v(&["/opt/My App/run", "--title", "Opened by Wilco"])
        );
        // the value's own escapes come first, so a literal backslash in quotes is four
        assert_eq!(
            exec_argv(r#"sh -c "echo \"\$HOME\" \\\\ \`x\`""#),
            v(&["sh", "-c", r#"echo "$HOME" \ `x`"#])
        );
        assert_eq!(exec_argv(r#""my\sapp" -v"#), v(&["my app", "-v"]));
        assert_eq!(
            exec_argv(r#"app "a\qb""#),
            None,
            "an unknown escape in quotes"
        );
        assert_eq!(exec_argv("  spaced   out  "), v(&["spaced", "out"]));
        // malformed: never guessed at
        assert_eq!(exec_argv(r#"app "open"#), None);
        assert_eq!(exec_argv(""), None);
        assert_eq!(exec_argv("%U"), None);
    }

    fn langs() -> Vec<String> {
        vec!["ro_RO".into(), "ro".into()]
    }

    #[test]
    fn only_shown_apps_outside_a_terminal_are_offered() {
        let e =
            "[Desktop Entry]\nType=Application\nName=Notes\nName[ro]=Notițe\nExec=linia-notes %F\n";
        assert_eq!(
            entry(e, &langs()),
            Some(("Notițe".into(), vec!["linia-notes".into()]))
        );
        assert_eq!(
            entry(e, &[]).unwrap().0,
            "Notes",
            "no language: the plain name"
        );
        let ro_ro = format!("{e}Name[ro_RO]=Notițe RO\n");
        assert_eq!(entry(&ro_ro, &langs()).unwrap().0, "Notițe RO");
        for skip in ["NoDisplay=true", "Hidden=true", "Terminal=true"] {
            assert_eq!(entry(&format!("{e}{skip}\n"), &langs()), None, "{skip}");
        }
        assert!(entry(&format!("{e}NoDisplay=false\n"), &langs()).is_some());
        assert_eq!(entry(&e.replace("Application", "Link"), &langs()), None);
        assert_eq!(
            entry(&e.replace("Exec=linia-notes %F\n", ""), &langs()),
            None
        );
        // only the [Desktop Entry] group counts, not an action's
        let action = "[Desktop Entry]\nType=Application\nName=Notes\nExec=notes\n[Desktop Action new]\nName=New\nExec=rm -rf /\n";
        assert_eq!(
            entry(action, &[]),
            Some(("Notes".into(), vec!["notes".into()]))
        );
        assert_eq!(entry("Name=x\nExec=y\nType=Application\n", &[]), None);
    }

    #[test]
    fn apps_are_found_once_by_id_and_sorted_by_name() {
        let d = tempfile::tempdir().unwrap();
        let (home, sys) = (d.path().join("home"), d.path().join("sys"));
        std::fs::create_dir_all(home.join("linia")).unwrap();
        std::fs::create_dir_all(&sys).unwrap();
        let app = |name: &str, exec: &str| {
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n")
        };
        std::fs::write(home.join("notes.desktop"), app("Notes (mine)", "my-notes")).unwrap();
        std::fs::write(sys.join("notes.desktop"), app("Notes", "notes")).unwrap();
        std::fs::write(sys.join("atlas.desktop"), app("Atlas", "atlas")).unwrap();
        std::fs::write(home.join("linia/mail.desktop"), app("Mail", "mail")).unwrap();
        std::fs::write(sys.join("readme.txt"), "not an entry").unwrap();
        std::fs::write(
            sys.join("hidden.desktop"),
            app("Hidden", "h") + "NoDisplay=true\n",
        )
        .unwrap();
        let got = installed_in(&[home, sys], &[]);
        let names: Vec<_> = got
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("atlas.desktop", "Atlas"),
                ("linia-mail.desktop", "Mail"),
                ("notes.desktop", "Notes (mine)")
            ]
        );
        assert_eq!(got[2].argv, ["my-notes"]);
    }
}
