//! Drawing pictures with stable-diffusion.cpp's `sd-server`: which files make
//! the drawing model, which card draws, and what a job says while it runs.
use base64::Engine as _;
use std::path::{Path, PathBuf};

/// The three files a drawing model needs, found in `<models>/image/`.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawSet {
    pub diffusion: PathBuf,
    /// The text model that reads the description.
    pub llm: PathBuf,
    pub vae: PathBuf,
}

impl DrawSet {
    /// shortcut: one set per folder, told apart by name (vae, qwen); a catalog in slice 6 replaces this.
    pub fn find(models_dir: &Path) -> Option<DrawSet> {
        let files: Vec<PathBuf> = std::fs::read_dir(models_dir.join("image"))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        let name = |p: &PathBuf| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase()
        };
        let ext = |p: &PathBuf, e: &str| p.extension().is_some_and(|x| x == e);
        // the full FLUX.2 VAE first; the open small decoder only when it is the one there
        let vae = files
            .iter()
            .find(|p| ext(p, "safetensors") && name(p).contains("vae"))
            .or_else(|| {
                files
                    .iter()
                    .find(|p| ext(p, "safetensors") && name(p).contains("decoder"))
            })?
            .clone();
        let llm = files
            .iter()
            .find(|p| ext(p, "gguf") && name(p).contains("qwen"))?
            .clone();
        let diffusion = files
            .iter()
            .find(|p| ext(p, "gguf") && **p != llm && !name(p).contains("vae"))?
            .clone();
        Some(DrawSet {
            diffusion,
            llm,
            vae,
        })
    }

    /// The model's name without its size suffix: `flux3-image-klein`.
    pub fn name(&self) -> String {
        let stem = self
            .diffusion
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        match stem.rsplit_once('-') {
            Some((base, q)) if q.starts_with(['Q', 'q', 'F', 'f', 'B', 'b']) => base.to_string(),
            _ => stem.to_string(),
        }
    }
}

/// From `sd-server --list-devices`: a discrete NVIDIA or AMD card, else any
/// Vulkan device, else the processor.
pub fn pick_backend(list: &str) -> String {
    let devices: Vec<(String, String)> = list
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(n, d)| (n.trim().to_lowercase(), d.to_lowercase()))
        .filter(|(n, _)| n.starts_with("vulkan"))
        .collect();
    let discrete = devices
        .iter()
        .find(|(_, d)| ["nvidia", "radeon", "amd"].iter().any(|v| d.contains(v)));
    discrete
        .or(devices.first())
        .map_or("cpu".into(), |(n, _)| n.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// Not drawing yet: queued, loading, reading the description...
    Waiting(String),
    /// Drawing: steps done of total, and the latest preview (base64 PNG).
    Step {
        done: u32,
        total: u32,
        preview: Option<String>,
    },
    Done(Vec<u8>),
    Failed(String),
    Cancelled,
}

pub fn parse_job(v: &serde_json::Value) -> Job {
    let p = &v["progress"];
    match v["status"].as_str().unwrap_or("") {
        "completed" => v["result"]["images"][0]["b64_json"]
            .as_str()
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
            .map_or(
                Job::Failed("The picture came back empty.".into()),
                Job::Done,
            ),
        "failed" => Job::Failed(format!(
            "The picture could not be drawn: {}",
            v["error"]["message"]
                .as_str()
                .unwrap_or("the engine gave no reason")
        )),
        "cancelled" => Job::Cancelled,
        _ if p["stage"] == "sampling" && p["total"].is_u64() => Job::Step {
            done: p["completed"].as_u64().unwrap_or(0) as u32,
            total: p["total"].as_u64().unwrap_or(0) as u32,
            preview: v["preview"]["b64_json"].as_str().map(String::from),
        },
        _ => Job::Waiting(p["stage"].as_str().unwrap_or("queued").to_string()),
    }
}

/// What the drawing engine is doing, in plain words; None for a stage we do not know.
pub fn stage_words(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "loading" => "Loading the drawing model",
        "preparing" | "conditioning" => "Reading the description",
        "vae_decode" | "encoding" | "upscaling" => "Finishing",
        "queued" | "waiting" => "Waiting for the card",
        // ours, not the engine's: said when a picture is tried again smaller
        "smaller" => "The card is full, drawing it smaller",
        _ => return None,
    })
}

/// Local time as `2026-12-14 15-30-02`, for picture names.
pub fn now_stamp() -> String {
    let t = unsafe { libc::time(std::ptr::null_mut()) };
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    format!(
        "{}-{:02}-{:02} {:02}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// The names a picture can take, first choice first: `<dir>/<now> <first six
/// words>.png`, then numbered. Only letters and digits from the description.
fn names(dir: &Path, prompt: &str, now: &str) -> impl Iterator<Item = PathBuf> {
    let words: Vec<String> = prompt
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_lowercase())
        .collect();
    let words = if words.is_empty() {
        "picture".to_string()
    } else {
        words.join(" ")
    };
    let (dir, base) = (dir.to_path_buf(), format!("{now} {words}"));
    (1..).map(move |n| match n {
        1 => dir.join(format!("{base}.png")),
        n => dir.join(format!("{base} {n}.png")),
    })
}

/// Saves the picture under the first free name; a picture already there,
/// even one saved this same moment by another draw, is never replaced.
pub fn save_picture(dir: &Path, prompt: &str, now: &str, png: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    for p in names(dir, prompt, now).take(1000) {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(mut f) => return f.write_all(png).map(|_| p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many pictures with this name"))
}

/// Talks to a running sd-server.
#[derive(Clone)]
pub struct Client {
    pub port: u16,
    pub key: String,
}

/// Calls that give up instead of hanging when the engine stops answering.
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(5))
        .timeout_read(std::time::Duration::from_secs(30))
        .build()
}

impl Client {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
    fn auth(&self) -> String {
        format!("Bearer {}", self.key)
    }
    fn call(&self, r: Result<ureq::Response, ureq::Error>) -> Result<serde_json::Value, String> {
        match r {
            Ok(r) => r.into_json().map_err(|e| e.to_string()),
            Err(ureq::Error::Status(_, r)) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                Err(format!(
                    "The drawing engine said no: {}",
                    v["error"]["message"].as_str().unwrap_or("no reason given")
                ))
            }
            Err(_) => Err("The drawing engine is not running.".into()),
        }
    }

    /// Starts a picture; the job's id comes back.
    pub fn submit(
        &self,
        prompt: &str,
        width: u32,
        height: u32,
        steps: u32,
    ) -> Result<String, String> {
        let body = serde_json::json!({
            "prompt": prompt,
            "width": width,
            "height": height,
            "seed": -1,
            "sample_params": {"sample_method": "euler", "sample_steps": steps, "guidance": {"txt_cfg": 1.0}},
            "preview": "proj",
            "preview_interval": 1,
            "output_format": "png",
        });
        let v = self.call(
            agent()
                .post(&self.url("/sdcpp/v1/img_gen"))
                .set("Authorization", &self.auth())
                .send_json(body),
        )?;
        v["id"]
            .as_str()
            .map(String::from)
            .ok_or("The drawing engine gave no job.".into())
    }

    pub fn poll(&self, id: &str) -> Result<Job, String> {
        let v = self.call(
            agent()
                .get(&self.url(&format!("/sdcpp/v1/jobs/{id}")))
                .set("Authorization", &self.auth())
                .call(),
        )?;
        Ok(parse_job(&v))
    }

    pub fn cancel(&self, id: &str) {
        let _ = agent()
            .post(&self.url(&format!("/sdcpp/v1/jobs/{id}/cancel")))
            .set("Authorization", &self.auth())
            .call();
    }
}

/// Draws one picture: `(width, height, steps)`. Tells `on` each change of
/// state (never the same one twice), polling every `every`; cancels the job
/// when `stop` is set. The PNG comes back.
/// The card ran out of room mid-picture (it shares the card with other programs);
/// a smaller picture usually fits.
pub fn card_too_full(err: &str) -> bool {
    let e = err.to_lowercase();
    [
        "compute failed",
        "out of memory",
        "outofdevicememory",
        "failed to allocate",
    ]
    .iter()
    .any(|w| e.contains(w))
}

pub fn picture(
    c: &Client,
    prompt: &str,
    (width, height, steps): (u32, u32, u32),
    on: &mut dyn FnMut(Job),
    stop: &std::sync::atomic::AtomicBool,
    every: std::time::Duration,
) -> Result<Vec<u8>, String> {
    use std::sync::atomic::Ordering;
    let id = c.submit(prompt, width, height, steps)?;
    let mut last = None;
    loop {
        if stop.load(Ordering::SeqCst) {
            c.cancel(&id);
            return Err("Stopped.".into());
        }
        match c.poll(&id)? {
            Job::Done(png) => return Ok(png),
            Job::Failed(e) => return Err(e),
            Job::Cancelled => return Err("Stopped.".into()),
            j if last.as_ref() != Some(&j) => {
                on(j.clone());
                last = Some(j);
            }
            _ => {}
        }
        std::thread::sleep(every);
    }
}

/// sd-server as a child process, with the drawing model and its own secret.
pub struct Server {
    child: std::process::Child,
    pub client: Client,
    log: PathBuf,
    /// This engine's own folder (key, log); removed when it stops.
    dir: PathBuf,
}

impl Server {
    /// Starts sd-server for `set` on the best card, its key in `dir/key`
    /// (readable only by us) and its output in `dir/draw.log`.
    pub fn start(bin: &Path, set: &DrawSet, run: &Path) -> Result<Server, String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        use std::process::{Command, Stdio};
        tidy(run);
        // one folder per process: `wilco draw` beside the app never touches the app's key
        let dir = &run.join(format!("draw-{}", std::process::id()));
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let devices = Command::new(bin)
            .arg("--list-devices")
            .output()
            .map_err(|e| e.to_string())?;
        let backend = pick_backend(&String::from_utf8_lossy(&devices.stdout));
        let key = crate::gateway::new_key();
        let key_file = dir.join("draw.key");
        let _ = std::fs::remove_file(&key_file);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&key_file)
            .and_then(|mut f| f.write_all(key.as_bytes()))
            .map_err(|e| format!("Could not write the drawing key: {e}"))?;
        let log = dir.join("draw.log");
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let port = crate::router::free_port();
        let mut cmd = Command::new(bin);
        cmd.arg("--listen-ip")
            .arg("127.0.0.1")
            .arg("--listen-port")
            .arg(port.to_string())
            .arg("--api-key-file")
            .arg(&key_file)
            .arg("--output-dir")
            .arg(dir.join("output"))
            .arg("--model-dir")
            .arg(dir.join("none"))
            .arg("--no-media-view")
            .arg("--diffusion-model")
            .arg(&set.diffusion)
            .arg("--llm")
            .arg(&set.llm)
            .arg("--vae")
            .arg(&set.vae)
            .args([
                "--cfg-scale",
                "1.0",
                "--offload-to-cpu",
                "--diffusion-fa",
                "--backend",
                &backend,
            ])
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        let child = crate::router::spawn_tied(&mut cmd)
            .map_err(|e| format!("Could not start the drawing engine: {e}"))?;
        Ok(Server {
            child,
            client: Client { port, key },
            log,
            dir: dir.clone(),
        })
    }

    fn last_log_lines(&self) -> String {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines[lines.len().saturating_sub(8)..].join("\n")
    }

    /// Ok while it runs; once it has stopped, says so with its log.
    pub fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            _ => Err(format!(
                "The drawing engine stopped. Last lines of its log:\n{}",
                self.last_log_lines()
            )),
        }
    }

    /// Waits until it answers with its key.
    /// Waits until it answers with its key; gives up at once when `stop` is set.
    pub fn wait_ready(
        &mut self,
        timeout: std::time::Duration,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        let start = std::time::Instant::now();
        let url = self.client.url("/sdcpp/v1/capabilities");
        loop {
            if stop.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("Stopped.".into());
            }
            self.check()?;
            let ok = ureq::get(&url)
                .set("Authorization", &self.client.auth())
                .timeout(std::time::Duration::from_secs(1))
                .call()
                .is_ok();
            if ok {
                return Ok(());
            }
            if start.elapsed() >= timeout {
                return Err(format!(
                    "The drawing engine did not start in time. Last lines of its log:\n{}",
                    self.last_log_lines()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
}

/// Removes the engine folders of processes that are gone (an app that quit
/// does not tidy up), and the shared key and log older builds left.
fn tidy(run: &Path) {
    for f in ["draw.key", "draw.log"] {
        let _ = std::fs::remove_file(run.join(f));
    }
    for e in std::fs::read_dir(run).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let gone = name
            .strip_prefix("draw-")
            .and_then(|pid| pid.parse::<u32>().ok())
            .is_some_and(|pid| !Path::new(&format!("/proc/{pid}")).exists());
        if gone {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    fn touch(p: &Path, bytes: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![0u8; bytes]).unwrap();
    }

    /// A fake sd-server: answers each request in turn and records (method, path, auth, body).
    fn fake(
        replies: Vec<(u16, &'static str)>,
    ) -> (
        u16,
        std::sync::mpsc::Receiver<(String, String, String, String)>,
    ) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (code, body) in replies {
                let mut req = server.recv().unwrap();
                let auth = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.to_string())
                    .unwrap_or_default();
                let mut b = String::new();
                req.as_reader().read_to_string(&mut b).unwrap();
                tx.send((req.method().to_string(), req.url().to_string(), auth, b))
                    .unwrap();
                req.respond(tiny_http::Response::from_string(body).with_status_code(code))
                    .unwrap();
            }
        });
        (port, rx)
    }

    #[test]
    fn submits_polls_and_cancels_with_its_key() {
        let (port, seen) = fake(vec![
            (202, r#"{"id":"job_1","status":"queued"}"#),
            (
                200,
                r#"{"status":"generating","progress":{"stage":"sampling","completed":2,"total":8}}"#,
            ),
            (200, r#"{"cancel_requested":true}"#),
        ]);
        let c = Client {
            port,
            key: "k".into(),
        };
        let id = c.submit("a fox", 768, 768, 8).unwrap();
        assert_eq!(id, "job_1");
        let (m, path, auth, body) = seen.recv().unwrap();
        assert_eq!(
            (m.as_str(), path.as_str(), auth.as_str()),
            ("POST", "/sdcpp/v1/img_gen", "Bearer k")
        );
        let b: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(b["prompt"], "a fox");
        assert_eq!(b["width"], 768);
        assert_eq!(b["sample_params"]["sample_steps"], 8);
        assert_eq!(b["preview"], "proj");
        assert_eq!(
            c.poll(&id).unwrap(),
            Job::Step {
                done: 2,
                total: 8,
                preview: None
            }
        );
        assert_eq!(seen.recv().unwrap().1, "/sdcpp/v1/jobs/job_1");
        c.cancel(&id);
        let (m, path, _, _) = seen.recv().unwrap();
        assert_eq!(
            (m.as_str(), path.as_str()),
            ("POST", "/sdcpp/v1/jobs/job_1/cancel")
        );
    }

    #[test]
    fn draws_a_picture_reporting_each_change_until_done() {
        let (port, _seen) = fake(vec![
            (202, r#"{"id":"j","status":"queued"}"#),
            (
                200,
                r#"{"status":"generating","progress":{"stage":"loading"}}"#,
            ),
            (
                200,
                r#"{"status":"generating","progress":{"stage":"loading"}}"#,
            ),
            (
                200,
                r#"{"status":"generating","progress":{"stage":"sampling","completed":1,"total":2},"preview":{"b64_json":"QQ=="}}"#,
            ),
            (
                200,
                r#"{"status":"completed","result":{"images":[{"b64_json":"UE5H"}]}}"#,
            ),
        ]);
        let c = Client {
            port,
            key: "k".into(),
        };
        let mut seen = vec![];
        let png = picture(
            &c,
            "a fox",
            (64, 64, 2),
            &mut |j| seen.push(j),
            &AtomicBool::new(false),
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(png, b"PNG");
        // the same state twice is told once
        assert_eq!(
            seen,
            [
                Job::Waiting("loading".into()),
                Job::Step {
                    done: 1,
                    total: 2,
                    preview: Some("QQ==".into())
                }
            ]
        );
    }

    #[test]
    fn stopping_cancels_the_job() {
        let (port, seen) = fake(vec![
            (202, r#"{"id":"j","status":"queued"}"#),
            (200, r#"{}"#),
        ]);
        let c = Client {
            port,
            key: "k".into(),
        };
        let err = picture(
            &c,
            "a fox",
            (64, 64, 2),
            &mut |_| {},
            &AtomicBool::new(true),
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(err, "Stopped.");
        seen.recv().unwrap();
        assert_eq!(seen.recv().unwrap().1, "/sdcpp/v1/jobs/j/cancel");
    }

    #[test]
    fn each_stage_in_plain_words() {
        assert_eq!(stage_words("loading"), Some("Loading the drawing model"));
        assert_eq!(stage_words("conditioning"), Some("Reading the description"));
        assert_eq!(stage_words("vae_decode"), Some("Finishing"));
        assert_eq!(stage_words("waiting"), Some("Waiting for the card"));
        // a stage we do not know keeps what was said before
        assert_eq!(stage_words("something_new"), None);
    }

    #[test]
    fn a_refused_picture_says_why() {
        let (port, _seen) = fake(vec![(400, r#"{"error":{"message":"prompt is required"}}"#)]);
        let c = Client {
            port,
            key: "k".into(),
        };
        assert_eq!(
            c.submit("", 768, 768, 8).unwrap_err(),
            "The drawing engine said no: prompt is required"
        );
        let dead = Client {
            port: 9,
            key: "k".into(),
        };
        assert_eq!(
            dead.poll("x").unwrap_err(),
            "The drawing engine is not running."
        );
    }

    #[test]
    fn finds_the_drawing_model_in_the_image_folder() {
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("image");
        touch(&img.join("flux3-image-klein-Q4_K.gguf"), 10);
        touch(&img.join("Qwen3VL-4B-Instruct-Q4_K_M.gguf"), 10);
        touch(&img.join("flux2-vae.safetensors"), 10);
        let s = DrawSet::find(d.path()).unwrap();
        assert_eq!(s.diffusion, img.join("flux3-image-klein-Q4_K.gguf"));
        assert_eq!(s.llm, img.join("Qwen3VL-4B-Instruct-Q4_K_M.gguf"));
        assert_eq!(s.vae, img.join("flux2-vae.safetensors"));
        assert_eq!(s.name(), "flux3-image-klein");
    }

    #[test]
    fn the_open_small_decoder_is_found_too_and_the_full_one_wins_beside_it() {
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("image");
        touch(&img.join("flux3-image-klein-Q4_K.gguf"), 10);
        touch(&img.join("Qwen3VL-4B-Instruct-Q4_K_M.gguf"), 10);
        touch(&img.join("full_encoder_small_decoder.safetensors"), 10);
        let s = DrawSet::find(d.path()).unwrap();
        assert_eq!(s.vae, img.join("full_encoder_small_decoder.safetensors"));
        assert_eq!(s.diffusion, img.join("flux3-image-klein-Q4_K.gguf"));
        // shortcut: the small decoder is untried with the pinned engine, so the tried one stays first
        touch(&img.join("flux2-vae.safetensors"), 10);
        assert_eq!(
            DrawSet::find(d.path()).unwrap().vae,
            img.join("flux2-vae.safetensors")
        );
    }

    #[test]
    fn a_half_downloaded_decoder_is_no_decoder() {
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("image");
        touch(&img.join("flux3-image-klein-Q4_K.gguf"), 10);
        touch(&img.join("Qwen3VL-4B-Instruct-Q4_K_M.gguf"), 10);
        touch(&img.join("full_encoder_small_decoder.safetensors.part"), 10);
        touch(&img.join("flux2-vae.safetensors.part"), 10);
        assert!(DrawSet::find(d.path()).is_none());
    }

    #[test]
    fn no_drawing_model_without_all_three_files() {
        let d = tempfile::tempdir().unwrap();
        touch(&d.path().join("image/flux3-image-klein-Q4_K.gguf"), 10);
        assert!(DrawSet::find(d.path()).is_none());
        assert!(DrawSet::find(&d.path().join("nowhere")).is_none());
    }

    #[test]
    fn draws_on_the_real_graphics_card() {
        let out = "load_backend: loaded Vulkan backend\nVulkan0\tIntel(R) Iris(R) Xe Graphics (ADL GT2)\nVulkan1\tNVIDIA RTX A1000 Laptop GPU\nCPU\t12th Gen Intel(R) Core(TM) i7-12700H\n";
        assert_eq!(pick_backend(out), "vulkan1");
        assert_eq!(
            pick_backend("Vulkan0\tAMD Radeon RX 7600 (RADV NAVI33)\nCPU\tx\n"),
            "vulkan0"
        );
        assert_eq!(
            pick_backend("Vulkan0\tIntel(R) Arc(tm) Graphics\nCPU\tx\n"),
            "vulkan0"
        );
        assert_eq!(pick_backend("CPU\tx\n"), "cpu");
    }

    #[test]
    fn reads_a_job_as_it_runs() {
        let j = |s: &str| parse_job(&serde_json::from_str(s).unwrap());
        assert_eq!(
            j(r#"{"status":"queued","progress":{"stage":"queued"}}"#),
            Job::Waiting("queued".into())
        );
        assert_eq!(
            j(
                r#"{"status":"generating","progress":{"stage":"conditioning","completed":null,"total":null}}"#
            ),
            Job::Waiting("conditioning".into())
        );
        assert_eq!(
            j(
                r#"{"status":"generating","progress":{"stage":"sampling","completed":3,"total":8},"preview":{"step":3,"total_steps":8,"b64_json":"QUJD"}}"#
            ),
            Job::Step {
                done: 3,
                total: 8,
                preview: Some("QUJD".into())
            }
        );
        assert_eq!(
            j(
                r#"{"status":"generating","progress":{"stage":"sampling","completed":1,"total":8},"preview":null}"#
            ),
            Job::Step {
                done: 1,
                total: 8,
                preview: None
            }
        );
        assert_eq!(
            j(r#"{"status":"completed","result":{"images":[{"index":0,"b64_json":"UE5H"}]}}"#),
            Job::Done(b"PNG".to_vec())
        );
        assert_eq!(
            j(
                r#"{"status":"failed","error":{"code":"generation_failed","message":"out of memory"}}"#
            ),
            Job::Failed("The picture could not be drawn: out of memory".into())
        );
        assert_eq!(j(r#"{"status":"cancelled"}"#), Job::Cancelled);
        assert_eq!(
            j(r#"{"status":"completed","result":{"images":[]}}"#),
            Job::Failed("The picture came back empty.".into())
        );
    }

    #[test]
    fn saving_a_picture_never_replaces_one_even_at_the_same_moment() {
        let d = tempfile::tempdir().unwrap();
        let now = "2026-12-14 15-30-02";
        let a = save_picture(d.path(), "a fox", now, b"one").unwrap();
        let b = save_picture(d.path(), "a fox", now, b"two").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        assert_eq!(std::fs::read(&b).unwrap(), b"two");
    }

    fn fake_sd(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("sd-server");
        std::fs::write(
            &p,
            format!("#!/bin/sh\n[ \"$1\" = --list-devices ] && exit 0\n{script}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn set(d: &Path) -> DrawSet {
        DrawSet {
            diffusion: d.join("a.gguf"),
            llm: d.join("q.gguf"),
            vae: d.join("vae.safetensors"),
        }
    }

    #[test]
    fn a_new_engine_clears_what_gone_processes_left_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        let run = d.path().join("run");
        let gone = run.join("draw-999999999");
        let alive = run.join(format!("draw-{}", std::os::unix::process::parent_id()));
        for p in [&gone, &alive] {
            std::fs::create_dir_all(p).unwrap();
            std::fs::write(p.join("draw.key"), "k").unwrap();
        }
        std::fs::write(run.join("draw.key"), "old").unwrap();
        std::fs::write(run.join("models.ini"), "keep").unwrap();
        let _s = Server::start(&fake_sd(d.path(), "sleep 30"), &set(d.path()), &run).unwrap();
        assert!(!gone.exists());
        assert!(!run.join("draw.key").exists());
        assert!(alive.exists());
        assert!(run.join("models.ini").exists());
    }

    #[test]
    fn a_full_card_is_told_apart_from_other_failures() {
        for e in [
            "The picture could not be drawn: line 59, column 14: diffusion compute failed",
            "The picture could not be drawn: out of memory",
            "The picture could not be drawn: ErrorOutOfDeviceMemory",
        ] {
            assert!(card_too_full(e), "{e}");
        }
        assert!(!card_too_full("The picture came back empty."));
        assert!(!card_too_full("Stopped."));
    }

    #[test]
    fn stop_while_the_engine_starts_stops_at_once_and_leaves_no_key() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Server::start(
            &fake_sd(d.path(), "sleep 30"),
            &set(d.path()),
            &d.path().join("run"),
        )
        .unwrap();
        let key = std::fs::read_dir(d.path().join("run"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.is_dir())
            .unwrap()
            .join("draw.key");
        assert!(key.exists(), "{}", key.display());
        let t = std::time::Instant::now();
        let err = s
            .wait_ready(Duration::from_secs(20), &AtomicBool::new(true))
            .unwrap_err();
        assert_eq!(err, "Stopped.");
        assert!(t.elapsed() < Duration::from_secs(2));
        drop(s);
        assert!(!key.exists(), "the key goes with the engine");
    }

    #[test]
    fn a_picture_is_named_by_its_time_and_first_words() {
        let d = tempfile::tempdir().unwrap();
        let now = "2026-12-14 15-30-02";
        let save = |p: &str| save_picture(d.path(), p, now, b"x").unwrap();
        assert_eq!(
            save("A fox galloping across a beach at sunset, ink drawing"),
            d.path()
                .join("2026-12-14 15-30-02 a fox galloping across a beach.png")
        );
        assert_eq!(
            save("A fox galloping across a beach at sunset, ink drawing"),
            d.path()
                .join("2026-12-14 15-30-02 a fox galloping across a beach 2.png")
        );
        assert_eq!(
            save("../../etc/passwd!!"),
            d.path().join("2026-12-14 15-30-02 etc passwd.png")
        );
        assert_eq!(
            save("   "),
            d.path().join("2026-12-14 15-30-02 picture.png")
        );
    }
}
