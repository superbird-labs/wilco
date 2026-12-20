//! Run by tools/check-tools.sh: the tool check, through a running `wilco serve`, for every
//! installed model that writes answers (as `wilco models` finds them), one at a time.
//! Prints `model | uses tools | seconds`, where uses tools is the mode found or `no`.
//! Stops when the computer's free memory drops under 4 GB.
//! usage: tool-check <gateway port> <key>
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wilco_core::{config, models, roles, toolcheck};

const FLOOR_KB: u64 = 4 << 20;

fn free_kb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines()
                .find_map(|l| l.strip_prefix("MemAvailable:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        })
        .unwrap_or(0)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (port, key) = (a[1].parse::<u16>().expect("port"), &a[2]);
    let cfg = config::load_or_create().expect("the check's config");
    let (list, _) = models::import(cfg.preset.as_deref(), &cfg.models_dir, &|p| p.exists());
    for m in list
        .iter()
        .filter(|m| roles::from_files(&m.path, m.mmproj.as_deref()).talk)
    {
        if free_kb() < FLOOR_KB {
            println!("{} | stopped: free memory under 4 GB | -", m.id);
            std::process::exit(1);
        }
        let cut = AtomicBool::new(false);
        let low = AtomicBool::new(false);
        let started = Instant::now();
        let said = std::thread::scope(|s| {
            s.spawn(|| {
                while !cut.load(Ordering::SeqCst) {
                    if free_kb() < FLOOR_KB {
                        low.store(true, Ordering::SeqCst);
                        cut.store(true, Ordering::SeqCst);
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
            let r = toolcheck::check_deep(port, key, &m.id, &cut);
            cut.store(true, Ordering::SeqCst);
            r
        });
        let secs = started.elapsed().as_secs_f32();
        let word = match said {
            _ if low.load(Ordering::SeqCst) => "stopped: free memory under 4 GB".to_string(),
            Ok(c) => c.fit.map_or("no".into(), |f| {
                let speed = c
                    .per_second
                    .map_or(String::new(), |s| format!(", {s:.1} tokens/s"));
                format!("{}{speed}", json!(f.mode).as_str().unwrap_or("?"))
            }),
            Err(e) => format!("error: {e}"),
        };
        println!("{} | {word} | {secs:.1}", m.id);
        if low.load(Ordering::SeqCst) {
            std::process::exit(1);
        }
    }
}
