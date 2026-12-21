//! What `wilco` was asked to do.

#[derive(Debug, PartialEq, Eq)]
pub enum Cmd {
    App,
    /// Started with the computer: the panel stays closed whatever the shell
    Background,
    Toggle,
    /// Open the full app with every sheet, on the view named.
    Open(Option<String>),
    Quit,
    /// Open the panel and listen: a question asked out loud.
    Talk,
    /// The call going on: mute, unmute or hangup.
    Call(&'static str),
    /// Give back the memory every model holds.
    UnloadAll,
    /// End the private desk and the job working on it.
    DeskStop,
    /// Stop the job that is running: Super+Esc runs it during a job on the person's own screen.
    Stop,
    /// Start with the computer, or not.
    Autostart(bool),
    Machine,
    Models,
    Key,
    /// Setup for other tools, all of them or the one named.
    Connect(Option<String>),
    Serve,
    /// Draw a picture from this description.
    Draw(String),
    /// Download models: `starter`, `talk` or `listen`; `yes` answers the question first.
    Get {
        what: String,
        yes: bool,
    },
    /// Write down the words spoken in this recording.
    Listen(std::path::PathBuf),
    /// Say these words out loud, or write them spoken into `out`.
    Speak {
        text: String,
        out: Option<std::path::PathBuf>,
    },
    /// `wilco browse …`: one call of the running app's Browse route, or `mcp`.
    Browse(Vec<String>),
    /// Wilco's own player off Linux, with pw-play's arguments (hidden).
    Play(Vec<String>),
    /// Wilco's own recorder off Linux, with pw-record's arguments (hidden).
    Record(Vec<String>),
    /// The echo canceller of a spoken conversation on macOS, in this folder (hidden).
    VoiceRoom(std::path::PathBuf),
    Help,
    Version,
}

pub const USAGE: &str = "Usage: wilco [command]

  (none)    start Wilco in the bar
  toggle    open or close the panel
  open      open the full app with every sheet; open settings opens it on Settings
  talk      open the panel and listen to a question asked out loud
  call mute|unmute|hangup  mute, unmute or hang up the call going on
  unload-all  give back the memory every model holds
  desk stop   end the private desk and the job working on it
  stop      stop the job that is running (Super+Esc while Wilco works on your screen)
  autostart on|off  start Wilco with the computer, or not
  quit      stop Wilco and its engine
  machine   what this computer has
  models    the models here and their names
  key       the key other apps need
  connect   how to set up Claude Code style tools, opencode, Zed or any OpenAI app;
            connect T shows just tool T (claude, opencode, zed, openai)
  serve     run the models without the app, until Ctrl-C
  draw ...  draw a picture of what you describe, into Pictures
  get starter|talk|listen  download the models for this computer (asks first; --yes skips the question)
  listen F  write down the words spoken in recording F (sound or video)
  speak ... say the words out loud; speak -o F ... writes them spoken into F instead
  browse ...  drive Wilco's browser from another app, each action approved in the panel:
            browse open URL, snapshot, read @12, click @12, type @12 \"text\", press Enter,
            select @7 \"October\", scroll down, wait text \"Paid\", tabs, look --out F, close,
            each with --as \"Your app\"; browse mcp serves the same over MCP (stdio)
  --version which version this is";

/// Takes the arguments as the OS gives them: file names stay as they are,
/// even when they are not UTF-8; the rest is read as text.
pub fn parse<S: AsRef<std::ffi::OsStr>>(raw: &[S]) -> Result<Cmd, String> {
    let os = |i: usize| std::path::PathBuf::from(raw[i].as_ref());
    let args: Vec<String> = raw
        .iter()
        .map(|a| a.as_ref().to_string_lossy().into_owned())
        .collect();
    match args.get(1).map(String::as_str) {
        None => Ok(Cmd::App),
        Some("--background") if args.len() == 2 => Ok(Cmd::Background),
        Some("toggle") => Ok(Cmd::Toggle),
        Some("open") => match &args[2..] {
            [] => Ok(Cmd::Open(None)),
            [v] => Ok(Cmd::Open(Some(v.clone()))),
            _ => Err("Name one view at a time: wilco open settings".into()),
        },
        Some("quit") => Ok(Cmd::Quit),
        Some("talk") => Ok(Cmd::Talk),
        Some("call") => ["mute", "unmute", "hangup"]
            .into_iter()
            .find(|w| args.len() == 3 && args[2] == *w)
            .map(Cmd::Call)
            .ok_or_else(|| "Say mute, unmute or hangup: wilco call hangup".into()),
        Some("unload-all") => Ok(Cmd::UnloadAll),
        Some("desk") if args.len() == 3 && args[2] == "stop" => Ok(Cmd::DeskStop),
        Some("desk") => Err("Say stop: wilco desk stop".into()),
        Some("stop") if args.len() == 2 => Ok(Cmd::Stop),
        Some("stop") => Err("Say it alone: wilco stop".into()),
        Some("autostart") => match args.get(2).map(String::as_str) {
            Some("on") if args.len() == 3 => Ok(Cmd::Autostart(true)),
            Some("off") if args.len() == 3 => Ok(Cmd::Autostart(false)),
            _ => Err("Say on or off: wilco autostart on".into()),
        },
        Some("machine") => Ok(Cmd::Machine),
        Some("models") => Ok(Cmd::Models),
        Some("key") => Ok(Cmd::Key),
        Some("serve") => Ok(Cmd::Serve),
        Some("connect") => match &args[2..] {
            [] => Ok(Cmd::Connect(None)),
            [t] => Ok(Cmd::Connect(Some(t.clone()))),
            _ => Err("Name one tool at a time: wilco connect zed".into()),
        },
        Some("draw") => match args[2..].join(" ").trim() {
            "" => Err("Say what to draw: wilco draw a red fox asleep in the snow".into()),
            d => Ok(Cmd::Draw(d.to_string())),
        },
        Some("get") => {
            let yes = args[2..].iter().any(|a| a == "--yes");
            let what: Vec<&String> = args[2..].iter().filter(|a| *a != "--yes").collect();
            match what.as_slice() {
                [w] if ["starter", "talk", "listen"].contains(&w.as_str()) => Ok(Cmd::Get {
                    what: w.to_string(),
                    yes,
                }),
                _ => Err("Say what to get: wilco get starter, wilco get talk or wilco get listen (add --yes to skip the question)".into()),
            }
        }
        Some("listen") => match &args[2..] {
            [_] => Ok(Cmd::Listen(os(2))),
            [] => Err("Which recording? wilco listen my-talk.mp3".into()),
            _ => Err("Give one recording at a time: wilco listen my-talk.mp3".into()),
        },
        Some("speak") => {
            let (out, words) = match &args[2..] {
                [o] if o == "-o" => {
                    return Err("Give a file after -o: wilco speak -o hello.wav Hello".into())
                }
                [o, _, words @ ..] if o == "-o" => (Some(os(3)), words),
                words => (None, words),
            };
            // `--` ends the options: what follows is said, even if it looks like one
            let words = match words {
                [dd, rest @ ..] if dd == "--" => rest,
                w => w,
            };
            match words.join(" ").trim() {
                "" => Err("Give the words to say: wilco speak Good morning".into()),
                text => Ok(Cmd::Speak {
                    text: text.to_string(),
                    out,
                }),
            }
        }
        Some("browse") => {
            let rest = args[2..].to_vec();
            #[cfg(target_os = "linux")]
            crate::browse_cli::call_of(&rest)?;
            Ok(Cmd::Browse(rest))
        }
        Some("play") => Ok(Cmd::Play(args[2..].to_vec())),
        Some("record") => Ok(Cmd::Record(args[2..].to_vec())),
        Some("voice-room") if args.len() == 3 => Ok(Cmd::VoiceRoom(os(2))),
        Some("help" | "-h" | "--help") => Ok(Cmd::Help),
        Some("version" | "-V" | "--version") => Ok(Cmd::Version),
        Some(other) => Err(format!("wilco has no command \"{other}\".\n\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        std::iter::once("wilco")
            .chain(a.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn no_command_starts_the_app() {
        assert_eq!(parse(&args(&[])), Ok(Cmd::App));
    }
    #[test]
    fn background_is_only_the_whole_command() {
        assert_eq!(parse(&args(&["--background"])), Ok(Cmd::Background));
        assert!(parse(&args(&["--background", "x"])).is_err());
    }

    #[test]
    fn toggle_and_the_slice_1_commands() {
        assert_eq!(parse(&args(&["toggle"])), Ok(Cmd::Toggle));
        assert_eq!(parse(&args(&["open"])), Ok(Cmd::Open(None)));
        assert_eq!(parse(&args(&["serve"])), Ok(Cmd::Serve));
        assert_eq!(parse(&args(&["quit"])), Ok(Cmd::Quit));
        assert_eq!(parse(&args(&["--help"])), Ok(Cmd::Help));
        assert_eq!(parse(&args(&["--version"])), Ok(Cmd::Version));
        assert_eq!(parse(&args(&["-V"])), Ok(Cmd::Version));
        assert_eq!(
            parse(&args(&["draw", "a", "red fox", "in snow"])),
            Ok(Cmd::Draw("a red fox in snow".into()))
        );
        assert!(parse(&args(&["draw"]))
            .unwrap_err()
            .contains("what to draw"));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn browse_verbs_parse_and_bad_ones_say_how() {
        let line = ["browse", "click", "@12", "--as", "Claude Code"];
        assert_eq!(
            parse(&args(&line)),
            Ok(Cmd::Browse(
                line[1..].iter().map(|s| s.to_string()).collect()
            ))
        );
        assert_eq!(
            parse(&args(&["browse", "mcp"])),
            Ok(Cmd::Browse(vec!["mcp".into()]))
        );
        for (bad, says) in [
            (&["browse"][..], "wilco browse open"),
            (&["browse", "fly"], "wilco browse has no verb \"fly\"."),
            (&["browse", "click"], "wilco browse click @12"),
            (&["browse", "open"], "wilco browse open https://"),
            (&["browse", "type", "@3"], "wilco browse type @12"),
            (
                &["browse", "snapshot", "--max", "lots"],
                "--max takes a number",
            ),
            (&["browse", "read", "@4", "--page"], "--page takes a number"),
            (&["browse", "look"], "wilco browse look --out"),
            (
                &["browse", "scroll", "sideways"],
                "wilco browse scroll down",
            ),
            (&["browse", "tabs", "extra"], "wilco browse tabs"),
            (&["browse", "click", "@1", "--as"], "--as takes a name"),
            (&["browse", "mcp", "x"], "wilco browse mcp"),
        ] {
            let e = parse(&args(bad)).unwrap_err();
            assert!(e.contains(says), "{bad:?}: {e}");
        }
        assert!(USAGE.contains("browse"));
    }
    #[test]
    fn super_esc_runs_wilco_stop() {
        assert_eq!(parse(&args(&["stop"])), Ok(Cmd::Stop));
        assert!(parse(&args(&["stop", "now"]))
            .unwrap_err()
            .contains("wilco stop"));
        assert!(USAGE.contains("\n  stop      stop the job that is running"));
    }
    #[test]
    fn the_private_desk_is_stopped() {
        assert_eq!(parse(&args(&["desk", "stop"])), Ok(Cmd::DeskStop));
        for bad in [&["desk"][..], &["desk", "start"], &["desk", "stop", "x"]] {
            assert!(parse(&args(bad)).unwrap_err().contains("wilco desk stop"));
        }
        assert!(USAGE.contains("desk stop"));
    }
    #[test]
    fn the_wing_menu_commands() {
        assert_eq!(parse(&args(&["talk"])), Ok(Cmd::Talk));
        assert_eq!(parse(&args(&["unload-all"])), Ok(Cmd::UnloadAll));
        assert_eq!(parse(&args(&["autostart", "on"])), Ok(Cmd::Autostart(true)));
        assert_eq!(
            parse(&args(&["autostart", "off"])),
            Ok(Cmd::Autostart(false))
        );
        assert!(parse(&args(&["autostart"]))
            .unwrap_err()
            .contains("on or off"));
        assert!(parse(&args(&["autostart", "yes"])).is_err());
        assert_eq!(parse(&args(&["open"])), Ok(Cmd::Open(None)));
        assert_eq!(
            parse(&args(&["open", "settings"])),
            Ok(Cmd::Open(Some("settings".into())))
        );
        assert!(parse(&args(&["open", "settings", "x"])).is_err());
        for c in [
            "talk",
            "unload-all",
            "autostart on|off",
            "open settings",
            "get starter|talk|listen",
        ] {
            assert!(USAGE.contains(c), "{c}");
        }
    }
    #[test]
    fn the_call_is_muted_unmuted_or_hung_up() {
        for w in ["mute", "unmute", "hangup"] {
            assert_eq!(parse(&args(&["call", w])), Ok(Cmd::Call(w)));
        }
        for bad in [&["call"][..], &["call", "end"], &["call", "mute", "x"]] {
            assert!(parse(&args(bad)).unwrap_err().contains("wilco call hangup"));
        }
        assert!(USAGE.contains("call mute|unmute|hangup"));
    }
    #[test]
    fn listen_takes_one_file() {
        assert_eq!(
            parse(&args(&["listen", "my talk.mp3"])),
            Ok(Cmd::Listen("my talk.mp3".into()))
        );
        assert!(parse(&args(&["listen"]))
            .unwrap_err()
            .contains("Which recording"));
        assert!(parse(&args(&["listen", "a.mp3", "b.mp3"]))
            .unwrap_err()
            .contains("one recording"));
        assert!(USAGE.contains("listen"));
    }
    #[cfg(unix)]
    #[test]
    fn file_names_that_are_not_utf8_are_kept_as_they_are() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let odd = OsString::from_vec(b"caf\xe9.wav".to_vec());
        let a = |rest: &[OsString]| {
            std::iter::once(OsString::from("wilco"))
                .chain(rest.iter().cloned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse(&a(&["listen".into(), odd.clone()])),
            Ok(Cmd::Listen(odd.clone().into()))
        );
        assert_eq!(
            parse(&a(&["speak".into(), "-o".into(), odd.clone(), "Hi".into()])),
            Ok(Cmd::Speak {
                text: "Hi".into(),
                out: Some(odd.into())
            })
        );
    }
    #[test]
    fn get_names_what_to_download() {
        let get = |w: &str, yes| {
            Ok(Cmd::Get {
                what: w.into(),
                yes,
            })
        };
        assert_eq!(parse(&args(&["get", "talk"])), get("talk", false));
        assert_eq!(
            parse(&args(&["get", "starter", "--yes"])),
            get("starter", true)
        );
        assert_eq!(
            parse(&args(&["get", "--yes", "listen"])),
            get("listen", true)
        );
        for bad in [
            &["get"][..],
            &["get", "everything"],
            &["get", "talk", "listen"],
        ] {
            let e = parse(&args(bad)).unwrap_err();
            assert!(e.contains("wilco get talk"), "{e}");
        }
    }

    #[test]
    fn speak_takes_words_and_maybe_a_file() {
        assert_eq!(
            parse(&args(&["speak", "Good", "morning to you"])),
            Ok(Cmd::Speak {
                text: "Good morning to you".into(),
                out: None
            })
        );
        assert_eq!(
            parse(&args(&["speak", "-o", "my hello.wav", "Hello", "there"])),
            Ok(Cmd::Speak {
                text: "Hello there".into(),
                out: Some("my hello.wav".into())
            })
        );
        assert!(parse(&args(&["speak"]))
            .unwrap_err()
            .contains("wilco speak Good morning"));
        assert!(parse(&args(&["speak", "-o", "a.wav"]))
            .unwrap_err()
            .contains("wilco speak Good morning"));
        assert!(parse(&args(&["speak", "-o"]))
            .unwrap_err()
            .contains("file after -o"));
        assert!(USAGE.contains("speak -o F"));
        assert_eq!(
            parse(&args(&["speak", "--", "-o", "is", "a", "flag"])),
            Ok(Cmd::Speak {
                text: "-o is a flag".into(),
                out: None
            })
        );
    }
    #[test]
    fn connect_takes_maybe_a_tool() {
        assert_eq!(parse(&args(&["connect"])), Ok(Cmd::Connect(None)));
        assert_eq!(
            parse(&args(&["connect", "zed"])),
            Ok(Cmd::Connect(Some("zed".into())))
        );
        assert!(parse(&args(&["connect", "zed", "vim"])).is_err());
        assert!(USAGE.contains("connect"));
    }
    #[test]
    fn a_typo_is_an_error_that_lists_the_commands() {
        let e = parse(&args(&["serv"])).unwrap_err();
        assert!(
            e.contains("serv") && e.contains("toggle") && e.contains("machine"),
            "{e}"
        );
    }
}
