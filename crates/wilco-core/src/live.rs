//! What the engine has on the card, live: each model's state from llama.cpp's
//! router, a stream of changes with loading progress, and load / unload.
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "progress")]
pub enum State {
    Unloaded,
    /// 0.0 to 1.0
    Loading(f32),
    Loaded,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Model {
    pub id: String,
    pub state: State,
    /// What it takes in besides text: "image", "audio".
    pub inputs: Vec<String>,
    /// What it gives back: "text", "audio".
    pub outputs: Vec<String>,
    pub context: u32,
}

fn state_of(status: &serde_json::Value) -> Option<State> {
    match status["status"].as_str().or(status["value"].as_str())? {
        "loaded" => Some(State::Loaded),
        "unloaded" => Some(State::Unloaded),
        "loading" => Some(State::Loading(crate::status::loading_progress(
            &status["progress"],
        ))),
        _ => None,
    }
}

pub fn parse_list(text: &str) -> Result<Vec<Model>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let data = v["data"]
        .as_array()
        .ok_or("The engine sent no model list.")?;
    Ok(data
        .iter()
        .filter_map(|m| {
            Some(Model {
                id: m["id"].as_str()?.to_string(),
                state: state_of(&m["status"]).unwrap_or(State::Unloaded),
                inputs: m["architecture"]["input_modalities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i.as_str())
                    .filter(|i| *i != "text")
                    .map(String::from)
                    .collect(),
                outputs: m["architecture"]["output_modalities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i.as_str())
                    .map(String::from)
                    .collect(),
                context: m["context_length"].as_u64().unwrap_or(0) as u32,
            })
        })
        .collect())
}

/// One line of `/models/sse`: which model, and its new state.
pub fn parse_event(line: &str) -> Option<(String, State)> {
    let v: serde_json::Value = serde_json::from_str(line.strip_prefix("data:")?.trim()).ok()?;
    Some((v["model"].as_str()?.to_string(), state_of(&v["data"])?))
}

fn url(port: u16, path: &str) -> String {
    format!("http://127.0.0.1:{port}{path}")
}

pub fn list(port: u16, key: &str) -> Result<Vec<Model>, String> {
    parse_list(&list_text(port, key)?)
}

/// The router's `/models`, as it sends it.
pub fn list_text(port: u16, key: &str) -> Result<String, String> {
    ureq::get(&url(port, "/models"))
        .set("Authorization", &format!("Bearer {key}"))
        .timeout(std::time::Duration::from_secs(5))
        .call()
        .map_err(|e| e.to_string())?
        .into_string()
        .map_err(|e| e.to_string())
}

fn post(port: u16, key: &str, path: &str, id: &str) -> Result<(), String> {
    ureq::post(&url(port, path))
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(serde_json::json!({ "model": id }))
        .map(|_| ())
        .map_err(|e| match e {
            ureq::Error::Status(_, r) => {
                let v: serde_json::Value = r.into_json().unwrap_or_default();
                v["error"]["message"]
                    .as_str()
                    .unwrap_or("The engine said no.")
                    .to_string()
            }
            _ => "The engine is not running.".to_string(),
        })
}

/// Puts the model on the card (the router unloads another if it must).
pub fn load(port: u16, key: &str, id: &str) -> Result<(), String> {
    post(port, key, "/models/load", id)
}

pub fn unload(port: u16, key: &str, id: &str) -> Result<(), String> {
    crate::status::board().unloading(id);
    let r = post(port, key, "/models/unload", id);
    if r.is_err() {
        // nothing is leaving: the board must not say it is
        crate::status::board().report(|f| {
            if let Some(m) = f.models.get_mut(id) {
                m.unloading = false;
            }
        });
    }
    r
}

pub struct Watching {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Watching {
    /// Ends at the next event; nothing more is reported after this.
    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Reports every change of every model's state until stopped or the engine goes.
pub fn watch(port: u16, key: &str, mut on: impl FnMut(String, State) + Send + 'static) -> Watching {
    watch_lines(port, key, move |line| {
        if let Some((id, st)) = parse_event(line) {
            on(id, st);
        }
    })
}

/// Every line of the router's `/models/sse` until stopped; a broken stream is opened again.
pub fn watch_lines(port: u16, key: &str, mut on: impl FnMut(&str) + Send + 'static) -> Watching {
    use std::io::BufRead;
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let (url, auth) = (url(port, "/models/sse"), format!("Bearer {key}"));
    std::thread::spawn(move || {
        // a broken stream is opened again, waiting 1 s, then twice as long each time up to 30 s
        let mut wait = std::time::Duration::from_secs(1);
        while !flag.load(Ordering::SeqCst) {
            if let Ok(r) = ureq::get(&url).set("Authorization", &auth).call() {
                for line in std::io::BufReader::new(r.into_reader()).lines() {
                    let Ok(line) = line else { break };
                    if flag.load(Ordering::SeqCst) {
                        return;
                    }
                    wait = std::time::Duration::from_secs(1);
                    on(&line);
                }
            }
            let until = std::time::Instant::now() + wait;
            while std::time::Instant::now() < until && !flag.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            wait = (wait * 2).min(std::time::Duration::from_secs(30));
        }
    });
    Watching { stop }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"data":[
      {"id":"lfm3-1.7b","status":{"value":"loaded"},"architecture":{"input_modalities":["text"]},"context_length":32768},
      {"id":"gemma-4-26b-a4b","status":{"value":"unloaded","args":["x"]},"architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},"context_length":131072},
      {"id":"omni","status":{"value":"unloaded"},"architecture":{"input_modalities":["text","image","audio"],"output_modalities":["text","audio"]}},
      {"id":"odd","status":{"value":"loading"}}]}"#;

    #[test]
    fn reads_the_router_list() {
        let m = parse_list(LIST).unwrap();
        assert_eq!(m.len(), 4);
        assert_eq!(
            m[0],
            Model {
                id: "lfm3-1.7b".into(),
                state: State::Loaded,
                inputs: vec![],
                outputs: vec![],
                context: 32768
            }
        );
        assert_eq!(m[1].inputs, vec!["image".to_string()]);
        assert_eq!(m[1].state, State::Unloaded);
        assert_eq!(
            (m[2].inputs.join(","), m[2].outputs.join(",")),
            ("image,audio".into(), "text,audio".into())
        );
        assert_eq!(m[3].state, State::Loading(0.0));
        assert!(parse_list("not json").is_err());
    }

    #[test]
    fn reads_live_events() {
        let ev = |l: &str| parse_event(l);
        assert_eq!(
            ev(r#"data: {"model":"lfm3-1.7b","event":"model_status","data":{"status":"loading"}}"#),
            Some(("lfm3-1.7b".into(), State::Loading(0.0)))
        );
        assert_eq!(
            ev(
                r#"data: {"model":"lfm3-1.7b","event":"status_change","data":{"status":"loading","progress":{"stages":["text_model"],"current":"text_model","value":0.5}}}"#
            ),
            Some(("lfm3-1.7b".into(), State::Loading(0.5)))
        );
        assert_eq!(
            ev(
                r#"data: {"model":"lfm3-1.7b","event":"status_change","data":{"status":"loaded","info":{"id":"lfm3-1.7b"}}}"#
            ),
            Some(("lfm3-1.7b".into(), State::Loaded))
        );
        assert_eq!(
            ev(
                r#"data: {"model":"lfm3-1.7b","event":"status_change","data":{"status":"unloaded","exit_code":0}}"#
            ),
            Some(("lfm3-1.7b".into(), State::Unloaded))
        );
        assert_eq!(ev(""), None);
        assert_eq!(ev("data: {}"), None);
        assert_eq!(ev(": keepalive"), None);
    }

    /// A fake router: answers one request with `body`, reports what it was asked.
    fn fake(body: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            // headers and body can come in separate packets: read until the client pauses
            s.set_read_timeout(Some(std::time::Duration::from_millis(200)))
                .unwrap();
            let (mut got, mut buf) = (Vec::new(), [0u8; 8192]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                got.extend_from_slice(&buf[..n]);
            }
            let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        (port, rx)
    }

    #[test]
    fn load_sends_the_model_with_the_key() {
        let (port, asked) = fake(r#"{"success":true}"#);
        load(port, "k1", "lfm3-1.7b").unwrap();
        let req = asked.recv().unwrap();
        assert!(req.starts_with("POST /models/load "), "{req}");
        assert!(req.contains("Bearer k1"));
        assert!(req.contains(r#"{"model":"lfm3-1.7b"}"#));
    }

    #[test]
    fn list_and_unload_talk_to_the_router() {
        let (port, asked) = fake(LIST);
        assert_eq!(list(port, "k").unwrap().len(), 4);
        assert!(asked.recv().unwrap().starts_with("GET /models "));
        let (port, asked) = fake(r#"{"success":true}"#);
        unload(port, "k", "x").unwrap();
        assert!(asked.recv().unwrap().starts_with("POST /models/unload "));
        assert!(load(crate::router::free_port(), "k", "x").is_err());
    }

    #[test]
    fn watch_connects_again_when_the_stream_breaks() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for st in ["loading", "loaded"] {
                let (mut s, _) = l.accept().unwrap();
                let _ = s.read(&mut [0u8; 4096]);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {{\"model\":\"m\",\"data\":{{\"status\":\"{st}\"}}}}\n\n");
                // the stream breaks after one event
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let w = watch(port, "k", move |id, st| {
            let _ = tx.send((id, st));
        });
        let t = std::time::Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(t).unwrap().1, State::Loading(0.0));
        assert_eq!(
            rx.recv_timeout(t).unwrap().1,
            State::Loaded,
            "it came back after the break"
        );
        w.stop();
    }

    #[test]
    fn watch_streams_until_stopped() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            );
            for st in ["loading", "loaded"] {
                let _ = write!(s, "data: {{\"model\":\"m\",\"event\":\"status_change\",\"data\":{{\"status\":\"{st}\"}}}}\n\n");
                let _ = s.flush();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            std::thread::sleep(std::time::Duration::from_secs(5));
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let w = watch(port, "k", move |id, st| {
            let _ = tx.send((id, st));
        });
        let t = std::time::Duration::from_secs(3);
        assert_eq!(
            rx.recv_timeout(t).unwrap(),
            ("m".into(), State::Loading(0.0))
        );
        assert_eq!(rx.recv_timeout(t).unwrap(), ("m".into(), State::Loaded));
        w.stop();
    }
}
