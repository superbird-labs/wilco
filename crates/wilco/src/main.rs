//! `wilco`: every kind of AI on this computer, from the bar or the command line.

/// println! that a reader who went away early (`wilco models | head -1`) does not turn into a
/// panic: on Windows, or anywhere SIGPIPE is ignored, the write just fails.
macro_rules! say {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}

/// print! the same way.
macro_rules! say_part {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stdout(), $($t)*);
    }};
}
mod app;
mod browse;
#[cfg(target_os = "linux")]
mod browse_cli;
mod cmd;
mod connect;
#[cfg(target_os = "linux")]
mod desktop;
mod library;
mod listening;
mod now;
#[cfg(target_os = "linux")]
mod outside;
#[cfg_attr(not(target_os = "linux"), path = "panel_window.rs")]
mod panel;
mod pictures;
mod placement;
#[cfg(target_os = "macos")]
mod room_mac;
mod settings;
mod sheets;
mod shelf;
#[cfg(not(target_os = "linux"))]
mod sound_io;
mod speaking;
mod start;
mod working;
mod workshop;

use cmd::Cmd;
use std::io::Write;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;
use wilco_core::{config, engines, listen, machine, models, speak};

const GIB: f64 = (1u64 << 30) as f64;

fn gb(bytes: u64) -> String {
    let g = bytes as f64 / GIB;
    if g >= 10.0 || g.fract() < 0.05 {
        format!("{g:.0} GB")
    } else {
        format!("{g:.1} GB")
    }
}

fn show_machine() {
    let m = machine::detect();
    for c in &m.cards {
        if c.vram > 0 {
            say!("Graphics card: {}, {}", c.name, gb(c.vram));
        } else {
            say!("Graphics card: {}, shares the computer's memory", c.name);
        }
    }
    if m.cards.is_empty() {
        say!("Graphics card: none found, models run on the processor");
    }
    say!("Memory: {}", gb(m.ram));
    if let Some(b) = &m.board {
        say!("Board: {b}");
    }
    say!("Class: {}", m.class.as_str());
    let used = machine::foreign_vram(&[]);
    if used > 0 {
        say!("Used by other apps on the card: {}", gb(used));
    }
}

fn show_models(cfg: &config::Config) {
    let (list, notes) = models::import(cfg.preset.as_deref(), &cfg.models_dir, &|p| p.exists());
    let aliases =
        config::merged_aliases(cfg, models::default_aliases(machine::detect().class, &list));
    for (alias, id) in &aliases {
        say!("{alias:<13} {id}");
    }
    let others: Vec<&str> = list
        .iter()
        .map(|m| m.id.as_str())
        .filter(|id| !aliases.values().any(|a| a == id))
        .collect();
    if !others.is_empty() {
        say!("\nAlso here: {}", others.join(", "));
    }
    for n in notes {
        say!("Skipped {n}");
    }
}

fn serve(cfg: config::Config) -> Result<(), String> {
    let mut downloading = false;
    let mut progress = |done: u64, total: u64| {
        downloading = true;
        say_part!(
            "\rDownloading the engine: {} of {} MB",
            done >> 20,
            total >> 20
        );
        let _ = std::io::stdout().flush();
    };
    let mut note = |n: &str| say!("{n}");
    let start::Running {
        mut engine,
        gateway,
        server,
        ..
    } = start::start(
        &cfg,
        &wilco_core::engines::data_root().join("run"),
        &mut progress,
        &mut note,
    )?;
    let port = gateway.port;
    std::thread::spawn(move || gateway.serve_on(server));
    let (tx, rx) = mpsc::channel::<()>();
    ctrlc::set_handler(move || {
        let _ = tx.send(());
    })
    .map_err(|e| e.to_string())?;
    say!("Ready at http://127.0.0.1:{port}/v1 (key: wilco key)");
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Err(mpsc::RecvTimeoutError::Timeout) => engine.check()?,
            _ => {
                say!("\nStopping the engine.");
                return Ok(()); // the engine is dropped here, which stops it
            }
        }
    }
}

/// `wilco get starter|talk|listen`: the panel's own download (checked, resumable, never over a
/// file of yours), after saying what it is and asking, or with `yes`. Without a terminal and
/// without `yes` it refuses.
fn get(what: &str, yes: bool) -> Result<(), String> {
    use std::io::{BufRead, IsTerminal};
    let cfg = config::load_or_create()?;
    let can = wilco_core::platform::can();
    let entries = wilco_core::catalog::target(what, machine::detect().class, can.draw)?;
    if entries.is_empty() {
        return Err("This computer has nothing to get for that.".into());
    }
    let lines = wilco_core::catalog::describe(&entries, &cfg.models_dir);
    for l in &lines {
        println!("{l}");
    }
    if lines.last().is_some_and(|l| l.starts_with("Everything")) {
        return Ok(());
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(format!(
                "Nothing was downloaded. Without a terminal to ask, say yes up front: wilco get {what} --yes"
            ));
        }
        print!("Download? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut a = String::new();
        let _ = std::io::stdin().lock().read_line(&mut a);
        if !a.trim().eq_ignore_ascii_case("y") {
            return Err("Nothing was downloaded.".into());
        }
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    let _ = ctrlc::set_handler(move || s2.store(true, std::sync::atomic::Ordering::SeqCst));
    let mut shown = u64::MAX;
    wilco_core::catalog::download(
        &entries,
        &cfg.models_dir,
        &mut |done, total| {
            if done >> 20 != shown {
                shown = done >> 20;
                eprint!("\rDownloading: {shown} of {} MB", total >> 20);
            }
        },
        &stop,
    )?;
    eprintln!();
    println!("Done. They are in {}.", cfg.models_dir.display());
    Ok(())
}

/// Whether a model for listening is here (or the running app has one).
fn has_listen_model(cfg: &config::Config) -> bool {
    let (list, _) = models::import(cfg.preset.as_deref(), &cfg.models_dir, &|p| p.exists());
    let aliases =
        config::merged_aliases(cfg, models::default_aliases(machine::detect().class, &list));
    aliases.contains_key("listen")
}

/// `wilco listen <file>`: through the running app's address when it can
/// listen, else through an engine of our own that stops when we are done.
fn listen(file: &std::path::Path) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let cfg = config::load_or_create()?;
    if !listen::can_listen(cfg.gateway_port, &cfg.key) && !has_listen_model(&cfg) {
        // like the voice for speak: fetched after a yes at a terminal, else told plainly
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err(wilco_core::catalog::no_listen_line());
        }
        println!("{}", wilco_core::catalog::no_listen_line());
        get("listen", false)?;
    }
    // our own engine's files, apart from a running app's
    let run = listen::Scratch::new()?;
    let mut own = None;
    let port = if listen::can_listen(cfg.gateway_port, &cfg.key) {
        cfg.gateway_port
    } else {
        // any free port: the usual one may belong to an older app that cannot listen
        let cfg = config::Config {
            gateway_port: 0,
            ..cfg.clone()
        };
        let mut shown = u64::MAX;
        let mut progress = |done: u64, total: u64| {
            if done >> 20 != shown {
                shown = done >> 20;
                eprint!("\rDownloading the engine: {shown} of {} MB", total >> 20);
            }
        };
        let start::Running {
            engine,
            gateway,
            server,
        } = start::start(&cfg, run.path(), &mut progress, &mut |n| eprintln!("{n}"))?;
        let port = server.server_addr().to_ip().map_or(0, |a| a.port());
        std::thread::spawn(move || gateway.serve_on(server));
        own = Some(engine); // dropped at the end, which stops it
        port
    };
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let _ = ctrlc::set_handler(move || s2.store(true, Ordering::SeqCst));
    let words = listen::listen(
        file,
        port,
        &cfg.key,
        "listen",
        &mut |i, n| eprintln!("Listening, piece {i} of {n}..."),
        &stop,
    )?;
    say!("{words}");
    drop(own);
    Ok(())
}

/// `wilco speak`: the engine and the voice run here on the processor, no app needed.
fn speak(text: &str, out: Option<&std::path::Path>) -> Result<(), String> {
    let cfg = config::load_or_create()?;
    let mut shown = u64::MAX;
    let mut progress = |done: u64, total: u64| {
        if done >> 20 != shown {
            shown = done >> 20;
            eprint!("\rGetting the voice ready, {shown} of {} MB", total >> 20);
        }
    };
    let server = engines::ensure_llama(&machine::detect(), &mut progress)?;
    let voice = wilco_core::voices::to_use(
        &cfg.models_dir,
        cfg.voice.as_deref(),
        cfg.speaker.as_deref(),
        &mut progress,
    )?;
    if shown != u64::MAX {
        eprintln!();
    }
    let tts = server.with_file_name(wilco_core::engines::bin("llama-tts"));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s2 = stop.clone();
    // Ctrl-C ends the engine or the player too, and no half-made file is left
    let _ = ctrlc::set_handler(move || s2.store(true, std::sync::atomic::Ordering::SeqCst));
    match out {
        Some(file) => speak::synthesize_until(&tts, &voice, text, file, &stop),
        None => {
            let resident = wilco_core::voices::resident(&server, &voice).ok();
            let at = resident.as_ref().map(|r| (r.port, r.key.clone()));
            speak::speak(&tts, &voice, at, text, &speak::player(), &stop)
        }
    }
}

/// `wilco draw` where the platform has no Draw: its line, and exit 1.
fn draw_here(c: &wilco_core::platform::Can) -> Result<(), String> {
    c.draw.map_or(Ok(()), |line| Err(line.to_string()))
}

fn main() -> ExitCode {
    // hidden: the PDF reader child, started by docs (the file arrives on stdin)
    if std::env::args_os().nth(1).is_some_and(|a| a == "read-pdf") {
        wilco_core::docs::pdf_child();
    }
    let args: Vec<_> = std::env::args_os().collect();
    // `wilco play` and `wilco record` stand in for PipeWire's tools where there is none
    if let Ok(me) = std::env::current_exe() {
        wilco_core::platform::set_helper(me);
    }
    #[cfg(not(target_os = "linux"))]
    wilco_core::echo::set_output_name(sound_io::default_output_name);
    let result = cmd::parse(&args).and_then(|c| {
        if matches!(
            c,
            Cmd::Help
                | Cmd::Version
                | Cmd::Machine
                | Cmd::Models
                | Cmd::Key
                | Cmd::Connect(_)
                | Cmd::Browse(_)
        ) {
            // print-only commands end quietly when the reader goes (`wilco models | head`);
            // serve and the app keep ignoring it, so a client hanging up never kills them
            #[cfg(unix)]
            unsafe {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL)
            };
        }
        // only commands that read the settings or the data settle the folders
        if !matches!(
            c,
            Cmd::Help
                | Cmd::Version
                | Cmd::Machine
                | Cmd::Quit
                | Cmd::Autostart(_)
                | Cmd::Play(_)
                | Cmd::Record(_)
                | Cmd::VoiceRoom(_)
        ) {
            for note in wilco_core::folders::start(app::running().is_some()) {
                eprintln!("{note}");
            }
        }
        match c {
            Cmd::App => app::launch(),
            Cmd::Background => app::run(false),
            Cmd::Toggle => app::run(true),
            Cmd::Open(view) => app::open(sheets::checked_view(view.as_deref())?),
            Cmd::Talk => app::run_talk(),
            // the running app does it; the state file says whether there is a call to do it to
            Cmd::Call(_) => match app::running() {
                None => say!("Wilco is not running."),
                Some(_) if !app::on_call() => say!("There is no call."),
                Some(_) => app::run(false),
            },
            Cmd::UnloadAll => match app::running() {
                // the running app does it; nothing is started for it
                Some(_) => app::run(false),
                None => say!("Wilco is not running."),
            },
            // the running app does it; the bar's desk file says whether there is one to stop
            #[cfg(target_os = "linux")]
            Cmd::DeskStop => match app::running() {
                None => say!("Wilco is not running."),
                Some(_) if !working::desk_said_up() => say!("There is no private desk."),
                Some(_) => app::run(false),
            },
            // the running app stops its job; nothing is started for it
            Cmd::Stop => match app::running() {
                None => say!("Wilco is not running."),
                Some(_) => app::run(false),
            },
            #[cfg(not(target_os = "linux"))]
            Cmd::DeskStop => say!("There is no private desk."),
            #[cfg(not(target_os = "linux"))]
            Cmd::Autostart(_) => {
                let c = wilco_core::platform::can();
                return Err(c.start_with_computer.unwrap_or_default().into());
            }
            #[cfg(target_os = "linux")]
            Cmd::Autostart(on) => {
                desktop::set_autostart(
                    &desktop::config_root(),
                    on,
                    &desktop::lua_command(""),
                    desktop::hypr_check,
                )?;
                say!(
                    "{}",
                    if on {
                        "Wilco starts with the computer."
                    } else {
                        "Wilco no longer starts with the computer."
                    }
                );
            }
            Cmd::Quit => app::quit_running(),
            #[cfg(not(target_os = "linux"))]
            Cmd::Play(a) => sound_io::play(&a)?,
            #[cfg(not(target_os = "linux"))]
            Cmd::Record(a) => sound_io::record(&a)?,
            #[cfg(target_os = "linux")]
            Cmd::Play(_) | Cmd::Record(_) => {
                return Err(
                    "Wilco plays and records through PipeWire here: pw-play, pw-record.".into(),
                )
            }
            #[cfg(target_os = "macos")]
            Cmd::VoiceRoom(dir) => room_mac::run(&dir)?,
            #[cfg(not(target_os = "macos"))]
            Cmd::VoiceRoom(_) => return Err("The voice room is for macOS.".into()),
            Cmd::Help => say!("{}", cmd::USAGE),
            Cmd::Version => say!("wilco {}", env!("CARGO_PKG_VERSION")),
            Cmd::Machine => show_machine(),
            Cmd::Models => show_models(&config::load_or_create()?),
            Cmd::Key => say!("{}", config::load_or_create()?.key),
            Cmd::Connect(tool) => {
                let cfg = config::load_or_create()?;
                say_part!(
                    "{}",
                    connect::setup(tool.as_deref(), cfg.gateway_port, &cfg.key)?
                );
            }
            Cmd::Serve => serve(config::load_or_create()?)?,
            #[cfg(target_os = "linux")]
            Cmd::Browse(a) => browse_cli::run(&a)?,
            Cmd::Get { what, yes } => get(&what, yes)?,
            #[cfg(not(target_os = "linux"))]
            Cmd::Browse(_) => {
                return Err(wilco_core::platform::can()
                    .browse
                    .unwrap_or_default()
                    .into())
            }
            Cmd::Listen(file) => listen(&file)?,
            Cmd::Speak { text, out } => speak(&text, out.as_deref())?,
            Cmd::Draw(prompt) => {
                draw_here(&wilco_core::platform::can())?;
                if pictures::draw_from_command_line(&prompt) != 0 {
                    return Err(String::new());
                }
            }
        }
        Ok(())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}"); // empty: the command already said why
            }
            ExitCode::FAILURE
        }
    }
}

/// Answers `wilco_core::docs` when it starts this test binary as its PDF reader.
#[cfg(test)]
#[test]
fn pdf_child() {
    wilco_core::docs::pdf_child_if_asked();
}

#[cfg(test)]
mod draw_tests {
    use wilco_core::platform::{can_on, Arch, Os, Target};

    #[test]
    fn wilco_draw_says_why_where_the_platform_cannot() {
        let arm = can_on(Target {
            os: Os::Linux,
            arch: Arch::Aarch64,
        });
        let x86 = can_on(Target {
            os: Os::Linux,
            arch: Arch::X86_64,
        });
        assert_eq!(
            super::draw_here(&arm),
            Err("Draw is not on Linux ARM yet.".to_string())
        );
        assert_eq!(super::draw_here(&x86), Ok(()));
    }
}
